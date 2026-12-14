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
    /// UDP ports from [`Ports::SEARCH`] that other programs hold on the gateway.
    busy: Vec<u16>,
    /// The installed gateway helper accepts ports other than the default.
    movable: bool,
    /// Set up gateway would replace an older private helper with the
    /// current one.
    update: bool,
    enable: bool,
}

const UNEXPECTED: &str = "Unexpected gateway reply. Check the server and run Set up gateway again.";
const RUNNING: &str = "Gateway already running. HopTerm cannot confirm that its session belongs to this computer. Choose Stop gateway, then Connect.";
const SUDO: &str = "This server needs a sudo password for gateway actions. Select Use a server sudo password, enter it, then choose Prepare keys or Connect again.";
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
const UPDATE_GATEWAY: &str =
    "To keep it and let HopTerm pick free ports, update the gateway tools with Set up gateway.";
const UPDATE_LOCAL: &str = "To keep it and let HopTerm pick free ports, update this computer's VPN tools. See Setup & recovery.";
const FULL: &str = "No free pair of UDP ports from 51820 to 51899 on the gateway. Enter a WireGuard port outside that range, then try again.";
fn active(bytes: &[u8]) -> bool {
    matches!(bytes, b"error active\n" | b"error ACTIVE\n")
}
pub(super) fn failure(bytes: &[u8]) -> &'static str {
    match bytes {
        b"error platform\n" | b"error PLATFORM\n" => {
            "Automatic setup needs x86-64 Ubuntu 24.04+ or Debian 13+ with APT. See Setup & recovery for manual installation."
        }
        b"error systemd\n" => "This Linux gateway needs a running systemd service manager.",
        b"error active\n" | b"error ACTIVE\n" => {
            "A VPN session is still active on the gateway. Choose Stop gateway, then Prepare keys again."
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
    fn parse(server: Gateway, resume: Option<Plan>, bytes: &[u8]) -> Result<Self, String> {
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
        Ok(Self {
            server,
            resume,
            os: platform(os).ok_or(UNEXPECTED)?,
            missing,
            forwarding: *forward == "1",
            admin: *admin == "1",
            status: *status == "1",
            busy,
            movable: *movable == "1",
            update: *update == "1",
            enable: false,
        })
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        admin: &mut Option<(Gateway, Secret)>,
        consent: &mut bool,
    ) -> bool {
        ui.strong(format!(
            "Set up {}   ·   {} x64",
            self.server.account, self.os
        ));
        ui.monospace(format!("SSH  {}", self.server.key));
        rule(ui);
        if self.update {
            ui.label("Update the HopTerm gateway helper so HopTerm can pick free VPN ports. A running VPN must be stopped first.");
        }
        if self.missing.is_empty() {
            ui.label("Verify the installed HopTerm helper and network tools.");
        } else {
            ui.label(format!(
                "Install missing tools on the server — {}",
                self.missing.join(", ")
            ));
        }
        ui.label("HopTerm installs its helper and Rosenpass in /usr/lib/hopterm/gateway. It leaves /usr/local and existing global tools alone. Setup uses sudo, signed package checksums, and APT for missing dependencies.");
        if !self.forwarding {
            if ui
                .checkbox(
                    &mut self.enable,
                    "Enable server-wide IPv4 forwarding until reboot",
                )
                .changed()
            {
                *consent = false;
            }
            ui.weak("Required to route traffic. This affects all interfaces and stays on after disconnect. Only enable it on a server with appropriate firewall rules.");
        }
        ui.weak("Firewall rules are unchanged. Allow inbound UDP 51820 and 51821 from your PC and forwarding for the VPN subnet.");
        if let Some(busy) = busy_message(&self.busy, Ports::DEFAULT) {
            ui.colored_label(ui.visuals().warn_fg_color, busy);
            ui.weak("Installing updates the gateway tools so Prepare keys can pick free ports and leave that program alone.");
        }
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
        self.port_note.clear();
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
        if active(&bytes) {
            // The 1.6.2 helper's status never names the paired client, and its
            // session record is root-only, so a running session can't be
            // matched to this computer. Offer an explicit stop instead.
            self.offer_stop = Some(g);
            return Err(if self.quick.is_some() {
                RUNNING
            } else {
                failure(&bytes)
            }
            .into());
        }
        // Keep manually provisioned servers on other distributions usable.
        if bytes == b"error platform\n"
            && let Some(plan) = plan
        {
            self.begin(Waiting::LocalKeys(g, plan), local(VpnAction::Identity));
            return Ok(());
        }
        let mut check = Check::parse(g, plan, &bytes)?;
        // Starting would fail at a WireGuard or Rosenpass listen port and could
        // leave a half-configured session. Setup alone stays available.
        if let Some(plan) = check.resume.take() {
            check.resume = Some(self.choose_ports(&check, plan)?);
        }
        let busy = busy_message(&check.busy, Ports::DEFAULT);
        let authenticated = self
            .admin
            .as_ref()
            .is_some_and(|(bound, pw)| bound == &check.server && !pw.is_empty());
        // Set up gateway offers a helper update. Prepare keys and Connect
        // only need it when the default ports are taken.
        if check.missing.is_empty()
            && check.forwarding
            && (check.status || authenticated || check.resume.is_some() && check.admin)
            && (check.resume.is_some() || !check.update)
        {
            if let Some(plan) = check.resume {
                self.begin(
                    Waiting::LocalKeys(check.server, plan),
                    local(VpnAction::Identity),
                );
            } else {
                self.note = match busy {
                    Some(busy) if check.movable => format!(
                        "Gateway tools and forwarding are available. {busy} Prepare keys will pick free ports and leave it alone."
                    ),
                    Some(busy) => format!(
                        "Gateway tools and forwarding are available. {busy} {UPDATE_GATEWAY}"
                    ),
                    None => "Gateway tools and forwarding are available. Choose Prepare keys to continue.".into(),
                };
            }
        } else if check.missing.is_empty()
            && check.forwarding
            && check.resume.is_some()
            && !check.admin
            && !check.status
            && !authenticated
        {
            // Everything is installed. Only passwordless sudo is unavailable,
            // so reinstalling would not help.
            return Err(SUDO.into());
        } else {
            self.review = Some(Review::Gateway(check));
        }
        Ok(())
    }

    /// Keep the requested ports when they are free. Otherwise pick the first
    /// free pair, but only if both helpers can listen somewhere else.
    fn choose_ports(&mut self, check: &Check, plan: Plan) -> Result<Plan, String> {
        let movable = check.movable && self.local_ports;
        let update = if check.movable {
            UPDATE_LOCAL
        } else {
            UPDATE_GATEWAY
        };
        if plan.ports.is_some() && !movable {
            return Err(format!(
                "HopTerm can only use UDP 51820 and 51821 until both VPN helpers are updated. Clear the WireGuard port or update them. {update}"
            ));
        }
        let Some(busy) = busy_message(&check.busy, plan.ports()) else {
            return Ok(plan);
        };
        if !movable {
            return Err(format!(
                "{busy} Stop it or move it to another port, then try again. {update}"
            ));
        }
        let ports = Ports::first_free(&check.busy).ok_or_else(|| format!("{busy} {FULL}"))?;
        self.port_note = format!(
            "{busy} HopTerm chose WireGuard {} and Rosenpass {} instead and leaves the other program alone. Allow inbound UDP {} and {} in the server and cloud firewall.",
            ports.wg, ports.rp, ports.wg, ports.rp
        );
        Ok(plan.with_ports(ports))
    }

    pub(super) fn install(&mut self, app: &App, check: Check) -> Result<(), String> {
        check.server.current(app)?;
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let result = if cfg!(test) {
                Err("Gateway downloads are disabled in UI tests.")
            } else {
                crate::updates::gateway_package_hash()
            };
            let _=tx.send(result.map(String::into_bytes).map_err(|_| "Could not verify the signed Linux package on GitHub. No setup command was sent. Check your connection and try again.".to_owned()));
        });
        self.begin(Waiting::VerifyGateway(check), rx);
        Ok(())
    }

    pub(super) fn send_install(
        &mut self,
        app: &App,
        check: Check,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let package_sha256 = String::from_utf8(bytes).map_err(|_| UNEXPECTED)?;
        let rx = self.remote(
            app,
            &check.server,
            VpnAction::InstallGateway {
                package_sha256,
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
        // A check reply arrives only after the previous wait ended. Drop any
        // pending local request so its timing cannot hide the next review.
        self.waiting = None;
        let g = Gateway::for_tab(&app.tabs[0], app).unwrap();
        self.checked(app, g, None, bytes.to_vec()).unwrap();
    }
    /// Run a Prepare (or Connect, if one is pending) preflight reply.
    pub(crate) fn simulate_prepare_check(&mut self, app: &App, bytes: &[u8]) -> Result<(), String> {
        let plan = Plan::client("203.0.113.7", None, "1.1.1.1").unwrap();
        self.simulate_plan_check(app, plan, bytes)
    }
    pub(crate) fn simulate_plan_check(
        &mut self,
        app: &App,
        plan: Plan,
        bytes: &[u8],
    ) -> Result<(), String> {
        let g = Gateway::for_tab(&app.tabs[0], app).unwrap();
        self.waiting = None;
        self.port_note.clear();
        let result = self.checked(app, g, Some(plan), bytes.to_vec());
        if let Err(e) = &result {
            self.error = e.clone();
        }
        result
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
        let check = Check::parse(
            server(),
            None,
            b"ready ubuntu-24.04 0 0 0 1 1 0 1 0 - 0 0\n",
        )
        .unwrap();
        assert!(!check.enable && !check.forwarding && check.admin);
        assert_eq!(
            check.missing,
            ["HopTerm helper", "WireGuard tools", "Rosenpass"]
        );
        let debian =
            Check::parse(server(), None, b"ready debian-13 1 1 1 1 1 1 0 1 - 1 0\n").unwrap();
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
            let check = Check::parse(server(), None, line.as_bytes()).unwrap();
            assert_eq!(check.busy, busy);
            assert_eq!(check.movable, field.ends_with('1'));
        }
        let all = Ports::SEARCH
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let line = format!("ready ubuntu-24.04 1 1 1 1 1 1 1 1 {all} 1 0\n");
        assert_eq!(
            Check::parse(server(), None, line.as_bytes())
                .unwrap()
                .busy
                .len(),
            80
        );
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
        let old = Check::parse(
            server(),
            None,
            b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 0 1\n",
        )
        .unwrap();
        assert!(old.update && !old.movable && old.missing.is_empty());
        let new = Check::parse(
            server(),
            None,
            b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 1 0\n",
        )
        .unwrap();
        assert!(!new.update && new.movable);
    }

    #[test]
    fn an_active_gateway_session_points_to_stop_gateway() {
        for bytes in [&b"error active\n"[..], b"error ACTIVE\n"] {
            assert!(active(bytes));
            assert!(failure(bytes).contains("Choose Stop gateway"));
        }
        assert!(!active(b"error active"));
        assert!(RUNNING.contains("Stop gateway, then Connect"));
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
