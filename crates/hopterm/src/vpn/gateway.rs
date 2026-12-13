//! A gateway check can suggest changes. Only a separate review can apply them.
use super::*;
use crate::model::Secret;

pub(super) struct Check {
    pub server: Gateway,
    pub resume: Option<Plan>,
    os: String,
    missing: Vec<&'static str>,
    forwarding: bool,
    admin: bool,
    status: bool,
    enable: bool,
}

const UNEXPECTED: &str = "Unexpected gateway reply. Check the server and run Set up gateway again.";
pub(super) fn failure(bytes: &[u8]) -> &'static str {
    match bytes {
        b"error platform\n" | b"error PLATFORM\n" => {
            "Automatic setup needs x86-64 Ubuntu 24.04+ or Debian 13+ with APT. See Setup & recovery for manual installation."
        }
        b"error systemd\n" => "This Linux gateway needs a running systemd service manager.",
        b"error active\n" | b"error ACTIVE\n" => {
            "A VPN session or ht-vpn0 interface exists. Check Gateway status before changing tools."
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
        b"error CONFLICT\n" => {
            "An existing tool or system path failed verification. Setup will not replace it. See Setup & recovery."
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
    fn parse(server: Gateway, resume: Option<Plan>, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 100 {
            return Err(UNEXPECTED.into());
        }
        let line = std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.strip_suffix('\n'))
            .ok_or(UNEXPECTED)?;
        let fields = line.split(' ').collect::<Vec<_>>();
        let ["ready", os, helper, wg, rp, nft, ip, forward, admin, status] = fields.as_slice()
        else {
            return Err(failure(bytes).into());
        };
        if !fields[2..].iter().all(|s| matches!(*s, "0" | "1")) || *helper == "0" && *status == "1"
        {
            return Err(UNEXPECTED.into());
        }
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
        Ok(Self {
            server,
            resume,
            os: platform(os).ok_or(UNEXPECTED)?,
            missing,
            forwarding: *forward == "1",
            admin: *admin == "1",
            status: *status == "1",
            enable: false,
        })
    }
    pub fn show(&mut self, ui: &mut Ui, admin: &mut Option<(Gateway, Secret)>) -> bool {
        ui.strong(format!(
            "Set up {}   ·   {} x64",
            self.server.account, self.os
        ));
        ui.monospace(format!("SSH  {}", self.server.key));
        rule(ui);
        if self.missing.is_empty() {
            ui.label("Verify the installed HopTerm helper and network tools.");
        } else {
            ui.label(format!(
                "Install missing tools on the server — {}",
                self.missing.join(", ")
            ));
        }
        ui.label("Setup uses sudo, APT and checksum-verified downloads from GitHub. It may also install curl and CA certificates. Existing tools with different hashes are left untouched.");
        if !self.forwarding {
            ui.checkbox(
                &mut self.enable,
                "Enable server-wide IPv4 forwarding until reboot",
            );
            ui.weak("Required to route traffic. This affects all interfaces and stays on after disconnect. Only enable it on a server with appropriate firewall rules.");
        }
        ui.weak("Firewall rules are unchanged. Allow inbound UDP 51820 and 51821 from your PC and forwarding for the VPN subnet.");
        if !self.admin && admin.is_none() {
            *admin = Some((self.server.clone(), Secret::default()));
        }
        if let Some((_, pw)) = admin {
            password_field(ui, pw);
            if pw.is_empty() {
                return false;
            }
        }
        true
    }
}

fn password_field(ui: &mut Ui, pw: &mut Secret) {
    ui.weak("Linux sudo password for this SSH account. Used only for gateway actions until you close this panel or change servers.");
    crate::backup::secret_field(ui, pw, "Server sudo password", false);
}

impl Panel {
    pub(super) fn auth_field(&mut self, ui: &mut Ui, g: &Gateway) {
        let mut enabled = self.admin.is_some();
        if ui
            .checkbox(&mut enabled, "Use a server sudo password")
            .changed()
        {
            self.admin = enabled.then(|| (g.clone(), Secret::default()));
        }
        if let Some((_, pw)) = &mut self.admin {
            password_field(ui, pw);
        }
    }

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
            Some(_) => {
                return Err(
                    "Enter the sudo password for this server or uncheck the password option."
                        .into(),
                );
            }
            None => None,
        };
        let (reply, rx) = mpsc::sync_channel(1);
        tab.send(Command::Vpn(Box::new(VpnRequest {
            action,
            reply,
            sudo,
        })));
        Ok(rx)
    }

    pub(super) fn check_gateway(&mut self, app: &App, g: &Gateway, plan: Option<Plan>) {
        match self.remote(app, g, VpnAction::CheckGateway) {
            Ok(rx) => self.begin(Waiting::Check(g.clone(), plan), rx),
            Err(e) => self.error = e,
        }
    }
    pub(super) fn checked(
        &mut self,
        app: &App,
        g: Gateway,
        plan: Option<Plan>,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        g.current(app)?;
        // Keep manually provisioned servers on other distributions usable.
        if bytes == b"error platform\n"
            && let Some(plan) = plan
        {
            self.begin(Waiting::LocalKeys(g, plan), local(VpnAction::Identity));
            return Ok(());
        }
        let check = Check::parse(g, plan, &bytes)?;
        let authenticated = self
            .admin
            .as_ref()
            .is_some_and(|(bound, pw)| bound == &check.server && !pw.is_empty());
        if check.missing.is_empty()
            && check.forwarding
            && (check.status || authenticated || check.resume.is_some() && check.admin)
        {
            if let Some(plan) = check.resume {
                self.begin(
                    Waiting::LocalKeys(check.server, plan),
                    local(VpnAction::Identity),
                );
            } else {
                self.note =
                    "Gateway tools and forwarding are available. Choose Prepare keys to continue."
                        .into();
            }
        } else {
            self.review = Some(Review::Gateway(check));
        }
        Ok(())
    }

    pub(super) fn install(&mut self, app: &App, check: Check) -> Result<(), String> {
        let rx = self.remote(
            app,
            &check.server,
            VpnAction::InstallGateway {
                forward: check.enable,
            },
        )?;
        self.begin(Waiting::Provision(check), rx);
        Ok(())
    }

    pub(super) fn installed(
        &mut self,
        app: &App,
        check: Check,
        bytes: &[u8],
    ) -> Result<(), String> {
        check.server.current(app)?;
        if bytes != b"installed\n" {
            return Err(failure(bytes).into());
        }
        if !check.enable && !check.forwarding {
            self.note = "Gateway tools installed. Forwarding is off. Run Set up gateway to enable it before connecting.".into();
        } else if let Some(plan) = check.resume {
            self.begin(
                Waiting::LocalKeys(check.server, plan),
                local(VpnAction::Identity),
            );
        } else {
            self.note = "Gateway verified. Choose Prepare keys, then review both fingerprints to start the VPN.".into();
        }
        Ok(())
    }
}

#[cfg(test)]
impl Panel {
    pub(crate) fn simulate_gateway_check(&mut self, app: &App, bytes: &[u8]) {
        let g = Gateway::for_tab(&app.tabs[0], app).unwrap();
        self.checked(app, g, None, bytes.to_vec()).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server() -> Gateway {
        Gateway {
            tab: 42,
            account: "u@example.test".into(),
            key: "example".into(),
            host: "example.test".into(),
        }
    }
    #[test]
    fn gateway_review_keeps_forwarding_off_until_selected() {
        let check = Check::parse(server(), None, b"ready ubuntu-24.04 0 0 0 1 1 0 1 0\n").unwrap();
        assert!(!check.enable && !check.forwarding && check.admin);
        assert_eq!(
            check.missing,
            ["HopTerm helper", "WireGuard tools", "Rosenpass"]
        );
        let debian = Check::parse(server(), None, b"ready debian-13 1 1 1 1 1 1 0 1\n").unwrap();
        assert!(debian.missing.is_empty() && debian.forwarding && debian.status && !debian.admin);
    }

    #[test]
    fn gateway_never_displays_untrusted_ssh_output() {
        for value in [
            "ready ubuntu-24.04 0 0 0 0 0 0 0 1\n",
            "ready ubuntu-22.04 1 1 1 1 1 1 1 1\n",
            "ready ubuntu-24.04 1 2 1 1 1 1 1 1\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1\nignored\n",
            "ready ubuntu-24.04 1 1 1 1 1 1 1 1",
            "error PASSWORD secret\u{1b}\n",
            "arbitrary server error\n",
        ] {
            assert_eq!(
                Check::parse(server(), None, value.as_bytes())
                    .err()
                    .as_deref(),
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
            "CONFLICT",
            "PACKAGES",
            "VERIFY",
            "DOWNLOAD",
            "FORWARD",
        ] {
            assert_ne!(failure(format!("error {code}\n").as_bytes()), UNEXPECTED);
        }
    }
}
