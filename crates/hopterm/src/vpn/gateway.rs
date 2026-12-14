//! Reading the gateway check, choosing free ports and sending gateway
//! requests over the pinned SSH session.
use super::*;

pub(super) struct Check {
    pub missing: Vec<&'static str>,
    pub forwarding: bool,
    /// Passwordless sudo for the setup scripts.
    pub admin: bool,
    /// Passwordless sudo for the helper's own commands.
    pub status: bool,
    /// UDP ports from [`Ports::SEARCH`] that other programs hold on the gateway.
    pub busy: Vec<u16>,
    /// The installed gateway helper accepts ports other than the default.
    pub movable: bool,
    /// The private helper is older than the pinned one.
    pub update: bool,
}

const UNEXPECTED: &str = "Unexpected gateway reply. Check the server and run Set up gateway again.";
/// Which of the chosen ports another program already holds on the gateway.
pub(super) fn busy_message(busy: &[u16], ports: Ports) -> Option<String> {
    let Ports { wg, rp } = ports;
    Some(match (busy.contains(&wg), busy.contains(&rp)) {
        (false, false) => return None,
        (true, false) => format!(
            "UDP port {wg} on the gateway is already used by another program, such as an existing WireGuard interface."
        ),
        (false, true) => format!(
            "UDP port {rp} on the gateway is already used by another program, such as a Rosenpass service."
        ),
        (true, true) => format!(
            "UDP ports {wg} and {rp} on the gateway are already used by other programs, such as an existing WireGuard interface."
        ),
    })
}
const UPDATE_GATEWAY: &str = "To keep it and let HopTerm pick free ports, update the gateway tools with Set up gateway in Advanced.";
const UPDATE_LOCAL: &str =
    "To keep it and let HopTerm pick free ports, choose Refresh Windows tools in Advanced.";
const FULL: &str = "No free pair of UDP ports from 51820 to 51899 on the gateway. Enter a WireGuard port outside that range in Advanced, then try again.";
pub(super) fn active(bytes: &[u8]) -> bool {
    matches!(bytes, b"error active\n" | b"error ACTIVE\n")
}
pub(super) fn failure(bytes: &[u8]) -> &'static str {
    match bytes {
        b"error platform\n" | b"error PLATFORM\n" => {
            "Automatic setup needs x86-64 Ubuntu 24.04+ or Debian 13+ with APT. See Setup & recovery for manual installation."
        }
        b"error systemd\n" => "This Linux gateway needs a running systemd service manager.",
        b"error active\n" | b"error ACTIVE\n" => {
            "A VPN session is still active on the gateway. Choose Connect to replace it, or Stop gateway only in Advanced."
        }
        b"error forwarding\n" | b"error FORWARD\n" => {
            "Could not check or enable IPv4 forwarding. Verify that this server allows packet forwarding."
        }
        b"error sudo\n" | b"error ADMIN\n" => {
            "Setup requires sudo with administrator access on this Linux server."
        }
        b"error BUSY\n" => {
            "Another gateway operation is in progress. Check the gateway again when it finishes."
        }
        b"error USR\n" => {
            "Unsafe /usr. Setup requires a root-owned directory without links or group or public writes."
        }
        b"error BIN\n" => {
            "Unsafe /usr/bin. Have the server administrator check its owner, permissions and links."
        }
        b"error SBIN\n" => {
            "Unsafe /usr/sbin. Have the server administrator check its owner, permissions and links."
        }
        b"error LIB\n" => {
            "Unsafe /usr/lib. Have the server administrator check its owner, permissions and links."
        }
        b"error HOPDIR\n" => {
            "Setup cannot use /usr/lib/hopterm. Check its owner, permissions and links."
        }
        b"error GATEDIR\n" => {
            "Setup cannot use /usr/lib/hopterm/gateway. Check its owner, permissions and links."
        }
        b"error HELPER_TYPE\n" => {
            "Expected a regular executable at /usr/lib/hopterm/gateway/hopterm-vpn. Setup refused a link or unsafe file type."
        }
        b"error HELPER_PERMS\n" => {
            "The private hopterm-vpn executable must be owned by root with mode 0755. Check /usr/lib/hopterm/gateway."
        }
        b"error HELPER_HASH\n" => {
            "Could not verify /usr/lib/hopterm/gateway/hopterm-vpn against its recorded checksum. Inspect the private installation before retrying."
        }
        b"error STAMP_TYPE\n" | b"error STAMP_PERMS\n" | b"error STAMP_HASH\n" => {
            "Invalid /usr/lib/hopterm/gateway/helper.sha256. Check its contents, root ownership and mode 0644."
        }
        b"error ROSE_TYPE\n" => {
            "Unsafe file type or link at /usr/lib/hopterm/gateway/rosenpass. Setup left it untouched."
        }
        b"error ROSE_PERMS\n" => {
            "The private Rosenpass executable must be owned by root with mode 0755. Check /usr/lib/hopterm/gateway."
        }
        b"error ROSE_HASH\n" => {
            "Checksum mismatch for /usr/lib/hopterm/gateway/rosenpass. Inspect the private installation before retrying."
        }
        b"error TOOL_WG\n" => {
            "The system WireGuard tool (wg) failed the ownership or permissions check."
        }
        b"error TOOL_IP\n" => "The system ip tool failed the ownership or permissions check.",
        b"error TOOL_NFT\n" => "The system nft tool failed the ownership or permissions check.",
        b"error TOOL_SYSTEMCTL\n" => {
            "The systemctl executable failed the ownership or permissions check."
        }
        b"error TOOL_SYSTEMD-RUN\n" => {
            "The systemd-run executable failed the ownership or permissions check."
        }
        b"error PACKAGES\n" => {
            "APT could not prepare the network tools. Check the Linux package sources, locks and available space."
        }
        b"error DOWNLOAD\n" => {
            "The gateway could not download its tools. Check HTTPS access to GitHub from the server."
        }
        b"error HASH\n" => {
            "A gateway download failed its pinned SHA-256 check. Do not use the unverified file."
        }
        b"error INSTALL\n" | b"error VERIFY\n" => {
            "Gateway installation or verification failed. Check system permissions, then run Set up gateway again."
        }
        _ => UNEXPECTED,
    }
}

fn platform(name: &str) -> Option<String> {
    let (os, version) = name.split_once('-')?;
    let decimal = |v: &str| v.len() == 2 && v.bytes().all(|c| c.is_ascii_digit());
    match os {
        "ubuntu" => {
            let (major, minor) = version.split_once('.')?;
            (decimal(major) && decimal(minor) && version >= "24.04")
                .then(|| format!("Ubuntu {version}"))
        }
        "debian" if decimal(version) && version >= "13" => Some(format!("Debian {version}")),
        _ => None,
    }
}

impl Check {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        // 80 five-digit ports, their commas and the fixed fields.
        if bytes.len() > 600 {
            return Err(UNEXPECTED.into());
        }
        let line = std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.strip_suffix('\n'))
            .ok_or(UNEXPECTED)?;
        let fields = line.split(' ').collect::<Vec<_>>();
        let [
            "ready",
            os,
            helper,
            wg,
            rp,
            nft,
            ip,
            forward,
            admin,
            status,
            busy,
            movable,
            update,
        ] = fields.as_slice()
        else {
            return Err(failure(bytes).into());
        };
        if !fields[2..10].iter().all(|s| matches!(*s, "0" | "1"))
            || !matches!(*movable, "0" | "1")
            || !matches!(*update, "0" | "1")
            || *helper == "0" && (*status == "1" || *movable == "1" || *update == "1")
        {
            return Err(UNEXPECTED.into());
        }
        let busy = if *busy == "-" {
            Vec::new()
        } else {
            let ports = busy
                .split(',')
                .map(|p| {
                    p.parse::<u16>()
                        .ok()
                        .filter(|n| p.len() == 5 && Ports::SEARCH.contains(n))
                })
                .collect::<Option<Vec<_>>>()
                .ok_or(UNEXPECTED)?;
            let mut unique = ports.clone();
            unique.sort_unstable();
            unique.dedup();
            if unique.len() != ports.len() {
                return Err(UNEXPECTED.into());
            }
            ports
        };
        let mut missing = Vec::new();
        for (flag, tool) in [
            (helper, "HopTerm helper"),
            (wg, "WireGuard tools"),
            (rp, "Rosenpass"),
            (nft, "nftables"),
            (ip, "iproute2"),
        ] {
            if *flag == "0" {
                missing.push(tool)
            }
        }
        platform(os).ok_or(UNEXPECTED)?;
        Ok(Self {
            missing,
            forwarding: *forward == "1",
            admin: *admin == "1",
            status: *status == "1",
            busy,
            movable: *movable == "1",
            update: *update == "1",
        })
    }
    /// Install or update the gateway tools before connecting.
    pub fn needs_install(&self) -> bool {
        !self.missing.is_empty() || self.update
    }
}

/// Keep the requested ports when they are free. Otherwise pick the first free
/// pair, but only if both helpers can listen somewhere else. The note
/// explains a move.
pub(super) fn choose_ports(
    check: &Check,
    plan: Plan,
    local_ports: bool,
) -> Result<(Plan, Option<String>), String> {
    let movable = check.movable && local_ports;
    let update = if check.movable {
        UPDATE_LOCAL
    } else {
        UPDATE_GATEWAY
    };
    if plan.ports.is_some() && !movable {
        return Err(format!(
            "HopTerm can only use UDP 51820 and 51821 until both VPN helpers are updated. Clear the WireGuard port in Advanced or update them. {update}"
        ));
    }
    let Some(busy) = busy_message(&check.busy, plan.ports()) else {
        return Ok((plan, None));
    };
    if !movable {
        return Err(format!(
            "{busy} Stop it or move it to another port, then try again. {update}"
        ));
    }
    let ports = Ports::first_free(&check.busy).ok_or_else(|| format!("{busy} {FULL}"))?;
    let note = format!(
        "{busy} HopTerm uses WireGuard {} and Rosenpass {} instead and leaves the other program alone.",
        ports.wg, ports.rp
    );
    Ok((plan.with_ports(ports), Some(note)))
}

pub(super) fn password_field(ui: &mut Ui, pw: &mut crate::model::Secret) {
    crate::backup::secret_field(ui, pw, "Server sudo password", false);
    ui.weak("Used only for VPN setup on this server until you close this panel.");
}

impl Panel {
    pub(super) fn remote(
        &self,
        app: &App,
        g: &Gateway,
        action: VpnAction,
    ) -> Result<Receiver<Reply>, String> {
        let tab = g.current(app)?;
        let sudo = match &self.admin {
            _ if matches!(action, VpnAction::CheckGateway) => None,
            Some((bound, password)) if bound == g && !password.is_empty() => Some(password.clone()),
            _ => None,
        };
        let (reply, rx) = mpsc::sync_channel(1);
        tab.send(Command::Vpn(Box::new(VpnRequest {
            action,
            reply,
            sudo,
        })));
        Ok(rx)
    }
    /// A non-empty sudo password is set for this gateway.
    pub(super) fn has_password(&self, g: &Gateway) -> bool {
        self.admin
            .as_ref()
            .is_some_and(|(bound, pw)| bound == g && !pw.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gateway_review_keeps_forwarding_off_until_selected() {
        let check = Check::parse(b"ready ubuntu-24.04 0 0 0 1 1 0 1 0 - 0 0\n").unwrap();
        assert!(!check.forwarding && check.admin && check.needs_install());
        assert_eq!(
            check.missing,
            ["HopTerm helper", "WireGuard tools", "Rosenpass"]
        );
        let debian = Check::parse(b"ready debian-13 1 1 1 1 1 1 0 1 - 1 0\n").unwrap();
        assert!(debian.missing.is_empty() && debian.forwarding && debian.status && !debian.admin);
    }

    #[test]
    fn busy_gateway_ports_are_parsed_and_named() {
        for (field, busy) in [
            ("- 0", vec![]),
            ("51820 1", vec![51820]),
            ("51821,51820,51899 1", vec![51821, 51820, 51899]),
        ] {
            let line = format!("ready ubuntu-24.04 1 1 1 1 1 1 1 1 {field} 0\n");
            let check = Check::parse(line.as_bytes()).unwrap();
            assert_eq!(check.busy, busy);
            assert_eq!(check.movable, field.ends_with('1'));
        }
        let all = Ports::SEARCH
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let line = format!("ready ubuntu-24.04 1 1 1 1 1 1 1 1 {all} 1 0\n");
        assert_eq!(Check::parse(line.as_bytes()).unwrap().busy.len(), 80);
        let d = Ports::DEFAULT;
        assert_eq!(busy_message(&[], d), None);
        assert_eq!(busy_message(&[51830], d), None);
        assert!(
            busy_message(&[51820], d)
                .unwrap()
                .starts_with("UDP port 51820 ")
        );
        assert!(
            busy_message(&[51821], d)
                .unwrap()
                .starts_with("UDP port 51821 ")
        );
        assert!(
            busy_message(&[51821, 51820], d)
                .unwrap()
                .starts_with("UDP ports 51820 and 51821 ")
        );
        let moved = Ports::new(51830).unwrap();
        assert!(
            busy_message(&[51831], moved)
                .unwrap()
                .starts_with("UDP port 51831 ")
        );
    }

    #[test]
    fn an_older_private_helper_is_offered_as_an_update() {
        let old = Check::parse(b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 0 1\n").unwrap();
        assert!(old.update && !old.movable && old.missing.is_empty());
        let new = Check::parse(b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 1 0\n").unwrap();
        assert!(!new.update && new.movable);
    }

    #[test]
    fn busy_ports_move_only_when_both_helpers_can_listen_elsewhere() {
        let plan = Plan::client("203.0.113.7", None, "1.1.1.1").unwrap();
        let check = |line: &str| Check::parse(line.as_bytes()).unwrap();
        // Free default ports stay, without a note.
        let free = check("ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 1 0\n");
        assert_eq!(
            choose_ports(&free, plan.clone(), true).unwrap(),
            (plan.clone(), None)
        );
        // Both helpers updated: the next free pair, with a note.
        let busy = check("ready ubuntu-24.04 1 1 1 1 1 1 1 1 51820,51822 1 0\n");
        let (moved, note) = choose_ports(&busy, plan.clone(), true).unwrap();
        assert_eq!(moved.ports(), Ports::new(51823).unwrap());
        assert!(
            note.unwrap()
                .contains("WireGuard 51823 and Rosenpass 51824")
        );
        // An old helper on either side refuses instead of moving.
        let e = choose_ports(&busy, plan.clone(), false).unwrap_err();
        assert!(e.contains("Refresh Windows tools"));
        let old = check("ready ubuntu-24.04 1 1 1 1 1 1 1 1 51820 0 0\n");
        assert!(
            choose_ports(&old, plan.clone(), true)
                .unwrap_err()
                .contains("Set up gateway")
        );
        let custom = plan.clone().with_ports(Ports::new(40000).unwrap());
        assert!(
            choose_ports(&old, custom.clone(), true)
                .unwrap_err()
                .starts_with("HopTerm can only use")
        );
        assert_eq!(choose_ports(&busy, custom.clone(), true).unwrap().0, custom);
        let all = Ports::SEARCH
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let full = check(&format!("ready ubuntu-24.04 1 1 1 1 1 1 1 1 {all} 1 0\n"));
        assert!(
            choose_ports(&full, plan, true)
                .unwrap_err()
                .contains("No free pair")
        );
    }

    #[test]
    fn an_active_gateway_session_points_to_stop_gateway() {
        for bytes in [&b"error active\n"[..], b"error ACTIVE\n"] {
            assert!(active(bytes));
            assert!(failure(bytes).contains("Stop gateway only"));
        }
        assert!(!active(b"error active"));
    }

    #[test]
    fn gateway_never_displays_untrusted_ssh_output() {
        for value in [
            "ready ubuntu-24.04 0 0 0 0 0 0 0 1 - 0 0\n",
            "ready ubuntu-24.04 0 0 0 0 0 0 0 0 - 1 0\n",
            "ready ubuntu-22.04 1 1 1 1 1 1 1 1 - 0 0\n",
            "ready ubuntu-24.04 1 2 1 1 1 1 1 1 - 0 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 0 0\nignored\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 0 0",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 2 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 1 2\n",
            "ready ubuntu-24.04 0 1 1 1 1 1 1 0 - 0 1\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 51819 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 51900 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 051820 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 51820,51820 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 51820, 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 ,51820 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 +1820 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 eth0:51820 1 0\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 0 0 0\n",
            "error PASSWORD secret\u{1b}\n",
            "arbitrary server error\n",
        ] {
            assert_eq!(
                Check::parse(value.as_bytes()).err().as_deref(),
                Some(UNEXPECTED)
            );
        }
        for code in [
            "platform",
            "active",
            "systemd",
            "sudo",
            "forwarding",
            "INSTALL",
            "ADMIN",
            "HASH",
            "PLATFORM",
            "ACTIVE",
            "BUSY",
            "USR",
            "LIB",
            "BIN",
            "SBIN",
            "HOPDIR",
            "GATEDIR",
            "HELPER_TYPE",
            "HELPER_PERMS",
            "HELPER_HASH",
            "STAMP_TYPE",
            "STAMP_PERMS",
            "STAMP_HASH",
            "ROSE_TYPE",
            "ROSE_PERMS",
            "ROSE_HASH",
            "TOOL_WG",
            "TOOL_IP",
            "TOOL_NFT",
            "TOOL_SYSTEMCTL",
            "TOOL_SYSTEMD-RUN",
            "PACKAGES",
            "VERIFY",
            "DOWNLOAD",
            "FORWARD",
        ] {
            assert_ne!(failure(format!("error {code}\n").as_bytes()), UNEXPECTED);
        }
    }
}
