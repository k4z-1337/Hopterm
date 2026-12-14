//! Pure parts of the one-button Connect pipeline: reading the gateway's
//! fixed replies and turning helper errors into one plain sentence. Nothing
//! here performs I/O, so every branch is unit tested.
use hopterm_vpn::Ports;
use std::net::Ipv4Addr;

const UNEXPECTED: &str = "Unexpected reply from the gateway preparation step.";

/// What the gateway preparation step found and changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Prepared {
    pub ufw: Ufw,
    pub apparmor: AppArmor,
    pub other: Other,
    /// IPv4 forwarding was off and has been switched on until reboot.
    pub forwarding_enabled: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ufw {
    Absent,
    Inactive,
    /// The HopTerm rules were already there.
    Present,
    Added,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AppArmor {
    None,
    Present,
    Added,
    /// A wg profile exists but does not read local/wg.
    NoInclude,
    /// The profile did not reload with the HopTerm line, which was removed.
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Other {
    None,
    Firewalld,
    ForwardDrop,
}

fn field<'a>(token: Option<&'a str>, key: &str) -> Option<&'a str> {
    token?.strip_prefix(key)?.strip_prefix('=')
}

impl Prepared {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let line = std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.strip_suffix('\n'))
            .filter(|s| s.len() < 120 && !s.contains('\n'))
            .ok_or(UNEXPECTED)?;
        if let Some(code) = line.strip_prefix("error ") {
            return Err(prepare_failure(code).into());
        }
        let mut words = line.split(' ');
        if words.next() != Some("prepared") {
            return Err(UNEXPECTED.into());
        }
        let ufw = match field(words.next(), "ufw") {
            Some("absent") => Ufw::Absent,
            Some("inactive") => Ufw::Inactive,
            Some("present") => Ufw::Present,
            Some("added") => Ufw::Added,
            _ => return Err(UNEXPECTED.into()),
        };
        let apparmor = match field(words.next(), "apparmor") {
            Some("none") => AppArmor::None,
            Some("present") => AppArmor::Present,
            Some("added") => AppArmor::Added,
            Some("noinclude") => AppArmor::NoInclude,
            Some("failed") => AppArmor::Failed,
            _ => return Err(UNEXPECTED.into()),
        };
        let other = match field(words.next(), "other") {
            Some("none") => Other::None,
            Some("firewalld") => Other::Firewalld,
            Some("forward-drop") => Other::ForwardDrop,
            _ => return Err(UNEXPECTED.into()),
        };
        let forwarding_enabled = match field(words.next(), "forwarding") {
            Some("on") => false,
            Some("enabled") => true,
            _ => return Err(UNEXPECTED.into()),
        };
        if words.next().is_some() {
            return Err(UNEXPECTED.into());
        }
        Ok(Self {
            ufw,
            apparmor,
            other,
            forwarding_enabled,
        })
    }

    /// Things the user may have to fix outside HopTerm, one sentence each.
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        match self.other {
            Other::None => (),
            Other::Firewalld => out.push(
                "firewalld is running on the server. HopTerm leaves it alone: if pages don't load, allow forwarding from ht-vpn0 there.",
            ),
            Other::ForwardDrop => out.push(
                "The server's firewall drops forwarded traffic by default. HopTerm leaves it alone: if pages don't load, allow forwarding from ht-vpn0 (10.203.74.2).",
            ),
        }
        match self.apparmor {
            AppArmor::NoInclude => out.push(
                "The server's AppArmor profile for wg has no local include, so HopTerm could not allow its key file.",
            ),
            AppArmor::Failed => out.push(
                "AppArmor refused HopTerm's rule for wg. HopTerm put the profile back as it was.",
            ),
            _ => (),
        }
        out
    }

    /// One line for Advanced: what changed on the server.
    pub fn summary(&self, ports: Ports) -> String {
        let mut done = Vec::new();
        match self.ufw {
            Ufw::Added => done.push(format!(
                "opened UDP {}-{} and allowed forwarding from the tunnel in ufw",
                ports.wg, ports.rp
            )),
            Ufw::Present => done.push("ufw rules already in place".to_owned()),
            Ufw::Inactive | Ufw::Absent => done.push("ufw not active".to_owned()),
        }
        match self.apparmor {
            AppArmor::Added => done.push("allowed wg to read the gateway key in AppArmor".into()),
            AppArmor::Present => done.push("AppArmor rule already in place".into()),
            _ => (),
        }
        if self.forwarding_enabled {
            done.push("turned on IPv4 forwarding until reboot".into());
        }
        let mut text = done.join(", ");
        if let Some(first) = text.get(..1) {
            text = first.to_uppercase() + &text[1..];
        }
        format!("Gateway prepared: {text}.")
    }
}

fn prepare_failure(code: &str) -> &'static str {
    match code {
        "ADMIN" => "Preparing the gateway needs sudo with administrator access on the server.",
        "BUSY" => "Another gateway setup is running on the server. Try again when it finishes.",
        "UFW" => {
            "ufw on the server did not accept HopTerm's rules. Check `sudo ufw status` on the server, then Connect again."
        }
        "APPARMOR" => {
            "HopTerm could not update /etc/apparmor.d/local/wg on the server. Check its owner and permissions."
        }
        "FORWARD" => {
            "Could not turn on IPv4 forwarding on the server. Check that it allows packet forwarding."
        }
        _ => UNEXPECTED,
    }
}

/// The reply of "Remove HopTerm firewall rules": how many ufw rules went
/// away and whether the AppArmor line was removed.
pub(super) fn removed(bytes: &[u8]) -> Result<String, String> {
    let line = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or(UNEXPECTED)?;
    if let Some(code) = line.strip_prefix("error ") {
        return Err(prepare_failure(code).into());
    }
    let mut words = line.split(' ');
    let (Some("removed"), Some(ufw), Some(aa), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return Err(UNEXPECTED.into());
    };
    let rules = field(Some(ufw), "ufw")
        .filter(|n| n.len() <= 3)
        .and_then(|n| n.parse::<u16>().ok())
        .ok_or(UNEXPECTED)?;
    let aa = match field(Some(aa), "apparmor") {
        Some("removed") => " and its AppArmor line",
        Some("none") => "",
        _ => return Err(UNEXPECTED.into()),
    };
    Ok(match rules {
        0 if aa.is_empty() => "No HopTerm firewall rules were found on the gateway.".into(),
        1 => format!("Removed 1 HopTerm ufw rule{aa} from the gateway."),
        n => format!("Removed {n} HopTerm ufw rules{aa} from the gateway."),
    })
}

/// A local helper refused because an earlier session is still recorded.
pub(super) fn stale_local(error: &str) -> bool {
    error.contains("Disconnect the existing VPN first")
}

/// Turn a start failure into the one sentence that matters.
pub(super) fn plain(error: &str) -> String {
    if error.contains("higher priority than the HopTerm kill switch") {
        return "Another VPN or firewall (such as Mullvad) has Windows filter rules that outrank HopTerm's kill switch. Quit it or turn off its always-on and kill switch settings, then choose Connect again.".into();
    }
    if error.contains("cancelled") || error.contains("approval failed") {
        return "Administrator approval was cancelled. Choose Connect and approve the prompts to continue.".into();
    }
    error.to_owned()
}

/// The handshake never arrived: the UDP ports are blocked somewhere.
pub(super) fn no_reply(ports: Ports) -> String {
    format!(
        "No reply on UDP {}-{} from the gateway. A provider firewall (such as OVH Network Firewall) or the server's firewall may block it: allow inbound UDP {}-{} there, then Connect again.",
        ports.wg, ports.rp, ports.wg, ports.rp
    )
}

/// The handshake works but nothing passes the gateway.
pub(super) const NO_TRAFFIC: &str = "The tunnel is up, but traffic does not pass the gateway. Its firewall may drop forwarded traffic: allow forwarding from ht-vpn0 (10.203.74.2), then Connect again.";

/// The gateway address for WireGuard: the SSH host itself when it is an
/// IPv4 address. A host name is resolved separately.
pub(super) fn literal_endpoint(host: &str) -> Option<Ipv4Addr> {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .ok()
}

/// TCP destinations that prove traffic flows through a full tunnel. While
/// the kill switch is on, nothing else can reach them.
pub(super) fn probes(dns: Ipv4Addr) -> Vec<std::net::SocketAddr> {
    let mut list = vec![(dns, 53).into()];
    for ip in [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(9, 9, 9, 9)] {
        list.push((ip, 443).into());
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_replies_are_parsed_strictly() {
        let p =
            Prepared::parse(b"prepared ufw=added apparmor=added other=none forwarding=enabled\n")
                .unwrap();
        assert_eq!(p.ufw, Ufw::Added);
        assert_eq!(p.apparmor, AppArmor::Added);
        assert!(p.forwarding_enabled && p.warnings().is_empty());
        let summary = p.summary(Ports::DEFAULT);
        assert!(summary.starts_with("Gateway prepared: Opened UDP 51820-51821"));
        assert!(summary.contains("AppArmor") && summary.contains("forwarding"));
        let quiet = Prepared::parse(
            b"prepared ufw=inactive apparmor=none other=forward-drop forwarding=on\n",
        )
        .unwrap();
        assert_eq!(quiet.warnings().len(), 1);
        assert!(quiet.warnings()[0].contains("drops forwarded traffic"));
        for bad in [
            &b"prepared ufw=added apparmor=added other=none forwarding=enabled"[..],
            b"prepared ufw=open apparmor=none other=none forwarding=on\n",
            b"prepared ufw=added apparmor=none other=none\n",
            b"prepared ufw=added apparmor=none other=none forwarding=on extra\n",
            b"prepared apparmor=none ufw=added other=none forwarding=on\n",
            b"ready ubuntu-24.04\n",
            b"\x1b[2Jprepared\n",
        ] {
            assert_eq!(Prepared::parse(bad).unwrap_err(), UNEXPECTED, "{bad:?}");
        }
        for code in ["ADMIN", "BUSY", "UFW", "APPARMOR", "FORWARD"] {
            let e = Prepared::parse(format!("error {code}\n").as_bytes()).unwrap_err();
            assert_ne!(e, UNEXPECTED);
        }
        // Server text is never shown, only fixed sentences.
        assert_eq!(Prepared::parse(b"error rm -rf\n").unwrap_err(), UNEXPECTED);
    }

    #[test]
    fn removal_replies_name_what_went_away() {
        assert_eq!(
            removed(b"removed ufw=0 apparmor=none\n").unwrap(),
            "No HopTerm firewall rules were found on the gateway."
        );
        assert_eq!(
            removed(b"removed ufw=3 apparmor=removed\n").unwrap(),
            "Removed 3 HopTerm ufw rules and its AppArmor line from the gateway."
        );
        assert!(
            removed(b"removed ufw=1 apparmor=none\n")
                .unwrap()
                .contains("1 HopTerm ufw rule ")
        );
        for bad in [
            &b"removed ufw=x apparmor=none\n"[..],
            b"removed ufw=1\n",
            b"removed ufw=99999 apparmor=none\n",
            b"prepared ufw=added apparmor=none other=none forwarding=on\n",
        ] {
            assert!(removed(bad).is_err());
        }
    }

    #[test]
    fn errors_become_one_plain_sentence() {
        let mullvad = plain(
            "VPN setup stopped. The kill switch may still be active. Choose Disconnect before retrying. Reason: Another VPN or firewall has 2 rule(s) with a higher priority than the HopTerm kill switch that could let traffic bypass it. Disconnect or quit the other product, then retry.",
        );
        assert!(mullvad.starts_with("Another VPN or firewall (such as Mullvad)"));
        assert!(stale_local(
            "Use the Windows account that set up the VPN and disconnect any active session first. Reason: Disconnect the existing VPN first."
        ));
        assert!(!stale_local("The Windows VPN helper failed."));
        let udp = no_reply(Ports::new(51830).unwrap());
        assert!(udp.contains("UDP 51830-51831") && udp.contains("OVH Network Firewall"));
        assert_eq!(plain("Something else"), "Something else");
    }

    #[test]
    fn endpoints_and_tunnel_probes() {
        assert_eq!(
            literal_endpoint(" 203.0.113.7 "),
            Some(Ipv4Addr::new(203, 0, 113, 7))
        );
        assert_eq!(literal_endpoint("gw.example.test"), None);
        assert_eq!(literal_endpoint("2001:db8::1"), None);
        let probes = probes(Ipv4Addr::new(9, 9, 9, 9));
        assert_eq!(probes[0].to_string(), "9.9.9.9:53");
        assert!(probes.iter().all(|p| p.is_ipv4()));
    }
}
