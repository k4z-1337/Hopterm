//! SSH pairs the public identities. Local helpers keep the private keys,
//! firewall rules and routing changes outside the desktop process.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod client;
mod gateway;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
mod macos;
mod pairing;
#[cfg(target_os = "macos")]
use macos::Installation;
#[cfg(windows)]
mod windows;
use super::{App, Tab, style::*};
use egui::{ComboBox, Key, TextEdit, Ui};
use hopterm_ssh::{Command, VpnAction, VpnRequest};
use hopterm_vpn::{Identity, Plan, Ports, Setup};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};
#[cfg(windows)]
use windows::Installation;

const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));
const SETUP: &str = "https://github.com/mclol0/Hopterm/blob/main/docs/vpn.md";
type Reply = Result<Vec<u8>, String>;
const LOST: &str = "Result unknown. Check the client and gateway before trying again.";

/// Ask the installed local helper, without privileges, whether it accepts
/// ports other than 51820/51821. Helpers up to 1.6.5 fail the probe.
fn local_ports() -> bool {
    #[cfg(any(target_os = "macos", windows))]
    if cfg!(test) || Installation::check() != Installation::Ready {
        return cfg!(test);
    }
    #[cfg(windows)]
    let helper = r"C:\Program Files\HopTerm VPN\hopterm-vpn.exe";
    #[cfg(target_os = "macos")]
    let helper = "/Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn";
    #[cfg(target_os = "linux")]
    let helper = "/usr/bin/hopterm-vpn";
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        if cfg!(test) {
            return true;
        }
        let mut cmd = std::process::Command::new(helper);
        cmd.arg("capabilities")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
        cmd.output().is_ok_and(|out| {
            out.status.success()
                && out.stdout == format!("{}\n", hopterm_vpn::CAPABILITIES).as_bytes()
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    false
}

fn local(action: VpnAction) -> Receiver<Reply> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let result = if cfg!(test) {
            Err("Administrator actions are disabled in tests.".into())
        } else {
            client::run(action)
        };
        #[cfg(windows)]
        let result = if cfg!(test) {
            Err("Administrator actions are disabled in tests.".into())
        } else {
            windows::run(action)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let result = {
            drop(action);
            Err("The VPN client requires Linux, macOS or Windows x64.".into())
        };
        let _ = tx.send(result);
    });
    rx
}

#[derive(Clone, PartialEq, Eq)]
struct Gateway {
    tab: u64,
    account: String,
    key: String,
    host: String,
}
impl Gateway {
    fn for_tab(t: &Tab, app: &App) -> Option<Self> {
        let addr = &t.profile.as_ref()?.address;
        if t.files_only
            || t.windows_server()
            || addr.via.is_some()
            || !t.pinned_at_connect
            || !t.trusted(&app.work)
        {
            return None;
        }
        Some(Self {
            tab: t.id,
            account: addr.target(),
            key: t.key.clone()?,
            host: addr.host.clone(),
        })
    }
    fn current<'a>(&self, app: &'a App) -> Result<&'a Tab, String> {
        app.tabs
            .iter()
            .find(|t| t.id == self.tab && Self::for_tab(t, app).as_ref() == Some(self))
            .ok_or_else(|| "SSH session changed. Choose the gateway and review again.".into())
    }
}
struct Pair {
    server: Gateway,
    client: Setup,
}
impl Pair {
    fn gateway(&self) -> Setup {
        Setup {
            plan: self.client.plan.gateway(),
            own: self.client.peer.clone(),
            peer: self.client.own.clone(),
        }
    }
}

enum Waiting {
    Check(Gateway, Option<Plan>),
    VerifyGateway(gateway::Check),
    Provision(gateway::Check),
    #[cfg(windows)]
    Install,
    LocalKeys(Gateway, Plan),
    RemoteKeys(Gateway, Plan, Identity),
    GatewayStart(Pair),
    ClientStart(Pair),
    GatewayStop,
    ClientStop,
    Status(&'static str),
}
impl Waiting {
    fn message(&self) -> &'static str {
        match self {
            #[cfg(windows)]
            Self::Install => {
                "Verifying the signed release and WireGuard driver. Approve the Windows prompt to install."
            }
            Self::Check(..) => "Checking the Linux gateway over SSH…",
            Self::VerifyGateway(_) => "Checking the signed Linux package checksum on GitHub…",
            Self::Provision(_) => {
                "Installing and verifying tools on the Linux gateway. Keep this SSH tab connected. This may take several minutes."
            }
            Self::RemoteKeys(..) => "Reading the gateway’s public keys over SSH…",
            Self::GatewayStart(_) => "Starting the Linux gateway…",
            Self::GatewayStop => "Stopping the Linux gateway…",
            Self::Status("Gateway") => "Checking the Linux gateway…",
            _ if cfg!(windows) => "Waiting for Windows. Approve the administrator prompt if asked.",
            _ if cfg!(target_os = "macos") => {
                "Waiting for the Mac helper. Approve the macOS administrator prompt if asked."
            }
            _ => "Waiting for the local VPN helper. Check for administrator approval.",
        }
    }
}
enum Review {
    Gateway(gateway::Check),
    #[cfg(windows)]
    Install,
    Pair(Pair),
    Stop(Gateway),
    Disconnect,
}

pub struct Panel {
    admin: Option<(Gateway, crate::model::Secret)>,
    #[cfg(any(target_os = "macos", windows))]
    installation: Installation,
    tab: u64,
    endpoint: String,
    /// WireGuard UDP port on the gateway. Empty picks one automatically.
    port: String,
    /// The local helper accepts ports other than 51820/51821.
    local_ports: bool,
    /// Why the review uses different ports than requested.
    port_note: String,
    full: bool,
    routes: String,
    dns: String,
    review: Option<Review>,
    waiting: Option<(Waiting, Receiver<Reply>)>,
    note: String,
    error: String,
    consent: bool,
    /// Reviewed pairings: public fingerprints and routing choices only.
    pairings: Vec<pairing::Saved>,
    /// Set by Connect. Skips the repeat review only if nothing changed.
    quick: Option<pairing::Saved>,
    /// A gateway that may still hold a session after a failed start.
    offer_stop: Option<Gateway>,
}
impl Panel {
    pub fn open(app: &App) -> Self {
        let best = app
            .tabs
            .get(app.active)
            .and_then(|t| Gateway::for_tab(t, app));
        let mut panel = Self {
            admin: None,
            #[cfg(any(target_os = "macos", windows))]
            installation: if cfg!(test) {
                Installation::Ready
            } else {
                Installation::check()
            },
            tab: 0,
            endpoint: String::new(),
            port: String::new(),
            local_ports: local_ports(),
            port_note: String::new(),
            full: false,
            routes: String::new(),
            dns: String::new(),
            review: None,
            waiting: None,
            note: String::new(),
            error: String::new(),
            consent: false,
            pairings: Vec::new(),
            quick: None,
            offer_stop: None,
        };
        let loaded = app.recovery.dir().map(pairing::load).transpose();
        panel.pairings = loaded.clone().ok().flatten().unwrap_or_default();
        if let Some(g) = best {
            panel.select(&g)
        }
        if let Err(e) = loaded {
            panel.note = e.into();
        }
        panel
    }
    fn saved(&self, g: &Gateway) -> Option<&pairing::Saved> {
        self.pairings.iter().find(|s| s.matches(g))
    }
    fn select(&mut self, g: &Gateway) {
        self.admin = None;
        self.tab = g.tab;
        self.endpoint = g
            .host
            .parse::<std::net::Ipv4Addr>()
            .map_or_else(|_| String::new(), |ip| ip.to_string());
        self.consent = false;
        self.quick = None;
        self.offer_stop = None;
        self.note.clear();
        self.error.clear();
        // Restore the reviewed settings so Connect is one click away.
        if let Some(plan) = self.saved(g).map(|s| s.plan.clone()) {
            self.endpoint = plan.endpoint.to_string();
            self.port = plan.ports.map(|p| p.wg.to_string()).unwrap_or_default();
            self.full = plan.dns.is_some();
            self.dns = plan.dns.map(|ip| ip.to_string()).unwrap_or_default();
            self.routes = plan
                .routes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
        }
    }
    fn begin(&mut self, step: Waiting, rx: Receiver<Reply>) {
        self.note.clear();
        self.error.clear();
        self.offer_stop = None;
        self.waiting = Some((step, rx));
        self.consent = false;
    }
    /// Send the reviewed public keys to the gateway, then start this computer.
    fn start(&mut self, app: &App, pair: Pair) -> Result<(), String> {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(issue) = if cfg!(test) {
            None
        } else {
            Installation::check().issue()
        } {
            return Err(format!("{issue} See Setup & recovery."));
        }
        pair.server.current(app)?;
        let data = serde_json::to_vec(&pair.gateway()).map_err(|_| "Cannot prepare public keys")?;
        let rx = self.remote(app, &pair.server, VpnAction::Start(data))?;
        self.begin(Waiting::GatewayStart(pair), rx);
        Ok(())
    }
    fn receive(&mut self, app: &App, step: Waiting, bytes: Vec<u8>) -> Result<(), String> {
        let exact = |ok: &str| {
            if bytes == format!("{ok}\n").as_bytes() {
                Ok(())
            } else {
                Err(LOST)
            }
        };
        match step {
            Waiting::Check(g, plan) => self.checked(app, g, plan, bytes)?,
            Waiting::VerifyGateway(check) => self.send_install(app, check, bytes)?,
            Waiting::Provision(check) => self.installed(app, check, &bytes)?,
            #[cfg(windows)]
            Waiting::Install => {
                exact("installed")?;
                self.installation = Installation::check();
                self.local_ports = local_ports();
                self.note =
                    "Windows VPN tools installed. Select a trusted Linux gateway to prepare keys."
                        .into();
            }
            Waiting::LocalKeys(g, plan) => {
                let own = Identity::decode(&bytes)?;
                let rx = self.remote(app, &g, VpnAction::Identity)?;
                self.begin(Waiting::RemoteKeys(g, plan, own), rx);
            }
            Waiting::RemoteKeys(server, plan, own) => {
                server.current(app)?;
                let client = Setup {
                    plan,
                    own,
                    peer: Identity::decode(&bytes)?,
                };
                client.validate()?;
                let pair = Pair { server, client };
                if let Some(saved) = self.quick.take() {
                    let changes = saved.changes(&pair);
                    if changes.is_empty() {
                        return self.start(app, pair);
                    }
                    self.note = format!(
                        "Changed since the saved pairing: {}. Review both fingerprints before starting.",
                        changes.join(", ")
                    );
                }
                self.review = Some(Review::Pair(pair));
            }
            Waiting::GatewayStart(pair) => {
                exact("started")?;
                self.note =
                    "The gateway started. Reconnect to it over SSH to check status or stop it."
                        .into();
                pair.server.current(app)?;
                let data = serde_json::to_vec(&pair.client).map_err(|_| LOST)?;
                self.begin(Waiting::ClientStart(pair), local(VpnAction::Start(data)));
            }
            Waiting::ClientStart(pair) => {
                exact("started")?;
                self.note="VPN started. Check local status for a recent handshake. Closing HopTerm leaves protection active.".into();
                let saved = pairing::Saved::from(&pair);
                if self.saved(&pair.server) != Some(&saved) {
                    match app.recovery.dir() {
                        Some(dir) => match pairing::remember(dir, &mut self.pairings, saved) {
                            Ok(()) => self
                                .note
                                .push_str(" Pairing saved. Next time choose Connect."),
                            Err(e) => {
                                self.note.push(' ');
                                self.note.push_str(e);
                            }
                        },
                        None => self.note.push_str(
                            " Local storage is unavailable, so the pairing was not saved.",
                        ),
                    }
                }
            }
            Waiting::ClientStop => {
                exact("stopped")?;
                self.note="Disconnected locally. Normal routing restored. Stop the gateway separately over SSH.".into()
            }
            Waiting::GatewayStop => {
                exact("stopped")?;
                self.note =
                    "Gateway stopped. Local protection stays active until you disconnect.".into()
            }
            Waiting::Status(label) => {
                let gateway = label == "Gateway";
                let status = match bytes.as_slice() {
                    b"Stopped\n" => "Stopped",
                    b"Connected\n" => "Recent WireGuard handshake and Rosenpass running",
                    b"Waiting for handshake\n" => "Waiting for handshake",
                    b"WireGuard handshake is stale\n" => "WireGuard handshake is stale",
                    b"VPN protection incomplete. Disconnect and retry\n" if gateway => {
                        "Protection incomplete. Choose Stop gateway, then Connect or Prepare keys again."
                    }
                    b"Rosenpass is not running. Disconnect and retry\n" if gateway => {
                        "Rosenpass stopped. Choose Stop gateway, then Connect or Prepare keys again."
                    }
                    b"VPN protection incomplete. Disconnect and retry\n" => {
                        "Protection incomplete. Disconnect and retry."
                    }
                    b"Rosenpass is not running. Disconnect and retry\n" => {
                        "Rosenpass stopped. Disconnect and retry."
                    }
                    _ => "Check the VPN helper on this machine. Status could not be verified.",
                };
                self.note = format!("{label} · {status}");
            }
        }
        Ok(())
    }
    fn form(&mut self, ui: &mut Ui, app: &App) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(issue) = self.installation.issue() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, issue);
                #[cfg(windows)]
                if ui.add(ActionButton::primary("Set up VPN…")).clicked() {
                    self.review = Some(Review::Install);
                }
                if ui.add(ActionButton::new("Check again")).clicked() {
                    self.installation = Installation::check();
                    self.local_ports = local_ports();
                }
            });
            ui.weak("See Setup & recovery below for installation and permissions.");
            rule(ui);
        }
        #[cfg(any(target_os = "macos", windows))]
        let (can_prepare, can_manage) = (
            self.installation == Installation::Ready,
            self.installation != Installation::MissingHelper,
        );
        #[cfg(not(any(target_os = "macos", windows)))]
        let (can_prepare, can_manage) = (true, true);
        let choices = app
            .tabs
            .iter()
            .filter_map(|t| Gateway::for_tab(t, app))
            .collect::<Vec<_>>();
        let mut current = choices.iter().find(|g| g.tab == self.tab);
        ui.horizontal(|ui| {
            ui.strong("SSH gateway");
            ComboBox::from_id_salt("vpn-tab")
                .selected_text(
                    current.map_or("Select a trusted Linux session", |g| g.account.as_str()),
                )
                .width(ui.available_width() - 2.)
                .truncate()
                .show_ui(ui, |ui| {
                    for g in &choices {
                        if ui
                            .selectable_label(
                                g.tab == self.tab,
                                format!("#{}   {}", g.tab, g.account),
                            )
                            .clicked()
                        {
                            self.select(g);
                            current = Some(g);
                        }
                    }
                });
        });
        if let Some(g) = current {
            ui.horizontal(|ui| {
                ui.label("Public IPv4");
                ui.add(
                    TextEdit::singleline(&mut self.endpoint)
                        .desired_width(158.)
                        .hint_text("Gateway address")
                        .char_limit(15),
                );
            });
            ui.horizontal(|ui| {
                ui.label("WireGuard port");
                ui.add(
                    TextEdit::singleline(&mut self.port)
                        .desired_width(70.)
                        .hint_text("Auto")
                        .char_limit(5),
                );
                match self.port.trim().parse::<u16>().map(Ports::new) {
                    Ok(Ok(p)) => ui.weak(format!("Rosenpass {}   ·   UDP on the gateway", p.rp)),
                    _ if self.port.trim().is_empty() => ui.weak(
                        "Rosenpass uses the next port. Auto prefers 51820 and picks a free pair if another program uses it.",
                    ),
                    _ => ui.weak("Rosenpass uses the next port."),
                };
            });
            ui.horizontal_wrapped(|ui| {
                if ui.add(ActionButton::new("Set up gateway…")).clicked() {
                    self.check_gateway(app, g, None);
                }
                if ui.add(ActionButton::new("Gateway status")).clicked() {
                    match self.remote(app, g, VpnAction::Status) {
                        Ok(rx) => self.begin(Waiting::Status("Gateway"), rx),
                        Err(e) => self.error = e,
                    }
                }
                if ui.add(ActionButton::new("Stop gateway…")).clicked() {
                    self.consent = false;
                    self.review = Some(Review::Stop(g.clone()));
                }
            });
            self.auth_field(ui, g);
            rule(ui);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.full, false, "Selected networks");
                ui.selectable_value(&mut self.full, true, "Full tunnel");
            });
            if self.full {
                ui.label("Route all IPv4 through this gateway. Block IPv6 until you disconnect.");
                ui.add(
                    TextEdit::singleline(&mut self.dns)
                        .desired_width(290.)
                        .hint_text("DNS server IPv4 via the VPN")
                        .char_limit(15),
                );
            } else {
                ui.label("Protect these IPv4 networks only. Other traffic and DNS stay local.");
                ui.add(
                    TextEdit::singleline(&mut self.routes)
                        .desired_width(540.)
                        .hint_text("10.40.0.0/16, 172.16.1.0/24")
                        .char_limit(512),
                );
            }
            ui.colored_label(accent(ui), "Kill switch enabled before the tunnel starts");
            ui.label(
                "Prepare checks the gateway first. Review any missing tools before pairing keys.",
            );
            #[cfg(target_os = "macos")]
            ui.weak("macOS handles administrator approval for local VPN actions.");
            #[cfg(windows)]
            ui.weak("Windows requests approval for local VPN actions. Use the same administrator each time.");
            let plan = Plan::client(
                &self.endpoint,
                (!self.full).then_some(self.routes.as_str()),
                &self.dns,
            )
            .and_then(|plan| match self.port.trim() {
                "" => Ok(plan),
                port => {
                    let wg = port.parse().map_err(|_| Ports::new(0).unwrap_err())?;
                    Ok(plan.with_ports(Ports::new(wg)?))
                }
            });
            let saved = self.saved(g).cloned();
            let connect = saved
                .as_ref()
                .filter(|s| plan.as_ref().is_ok_and(|p| *p == s.plan));
            ui.horizontal_wrapped(|ui| {
                if let Some(saved) = connect
                    && ui
                        .add_enabled(can_prepare, ActionButton::primary("Connect"))
                        .clicked()
                    && let Ok(plan) = &plan
                {
                    self.quick = Some(saved.clone());
                    self.check_gateway(app, g, Some(plan.clone()));
                    if self.waiting.is_none() {
                        self.quick = None;
                    }
                }
                let prepare = if connect.is_some() {
                    ActionButton::new("Prepare keys…")
                } else {
                    ActionButton::primary("Prepare keys…")
                };
                if ui
                    .add_enabled(can_prepare && plan.is_ok(), prepare)
                    .clicked()
                    && let Ok(plan) = &plan
                {
                    self.check_gateway(app, g, Some(plan.clone()));
                    self.quick = None;
                }
                if saved.is_some() && ui.add(ActionButton::new("Forget pairing")).clicked() {
                    let result = app
                        .recovery
                        .dir()
                        .ok_or("Local storage is unavailable.")
                        .and_then(|dir| pairing::forget(dir, &mut self.pairings, g));
                    match result {
                        Ok(()) => {
                            self.note = "Saved pairing removed. Prepare keys to pair again.".into()
                        }
                        Err(e) => self.error = e.into(),
                    }
                }
            });
            if connect.is_some() {
                ui.weak("Connect checks the gateway and both fingerprints. It starts without another review only if nothing changed since you paired.");
            } else if saved.is_some() {
                ui.weak("These settings differ from the saved pairing. Prepare keys to review and pair again.");
            } else {
                ui.weak("Next, review fingerprints and choose Start VPN. HopTerm then saves the pairing for Connect.");
            }
            if let Err(e) = plan {
                ui.weak(e);
            }
        } else {
            ui.label("Open a direct Linux SSH shell with a previously verified host key. After verifying a new host, reconnect once.");
        }
        rule(ui);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_manage, ActionButton::new("Local status"))
                .clicked()
            {
                self.begin(Waiting::Status("This computer"), local(VpnAction::Status));
            }
            if ui
                .add_enabled(can_manage, ActionButton::new("Disconnect…"))
                .clicked()
            {
                self.review = Some(Review::Disconnect);
            }
            if can_manage {
                ui.weak("Available even without SSH");
            }
        });
    }
    fn review(&mut self, ui: &mut Ui, app: &App, mut review: Review) -> Result<(), String> {
        let mut can_accept = true;
        let label = match &mut review {
            Review::Gateway(check) => {
                can_accept = check.show(ui, &mut self.admin, &mut self.consent);
                "Install on gateway"
            }
            #[cfg(windows)]
            Review::Install => {
                ui.strong("Install Windows VPN tools for this PC");
                ui.label("HopTerm will verify the signed release from GitHub and the WireGuardNT driver from wireguard.com. No build tools or WSL are needed.");
                ui.label(r"Windows will ask for administrator approval to put the helper, Rosenpass and WireGuard in C:\Program Files\HopTerm VPN.");
                ui.label(
                    "This does not start a tunnel. Disconnect first if you are updating the tools.",
                );
                "Install tools"
            }
            Review::Pair(p) => {
                let plan = &p.client.plan;
                ui.strong(format!(
                    "#{}  {}   ·   {}",
                    p.server.tab, p.server.account, plan.endpoint
                ));
                ui.monospace(format!("SSH     {}", p.server.key));
                ui.monospace(format!("Client  {}", p.client.own.fingerprint()));
                ui.monospace(format!("Gateway {}", p.client.peer.fingerprint()));
                rule(ui);
                ui.strong(format!("{}   ·   UDP on the gateway", plan.ports()));
                if !self.port_note.is_empty() {
                    ui.colored_label(ui.visuals().warn_fg_color, &self.port_note);
                } else if plan.ports.is_some() {
                    let Ports { wg, rp } = plan.ports();
                    ui.weak(format!(
                        "Allow inbound UDP {wg} and {rp} in the server and cloud firewall."
                    ));
                }
                if let Some(dns) = plan.dns {
                    ui.strong(format!("All IPv4   ·   DNS {dns}   ·   IPv6 blocked"));
                } else {
                    ui.strong(
                        plan.routes
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
                ui.label("This will enable forwarding for this computer on the gateway and start Rosenpass on both machines. Your SSH session may disconnect.");
                ui.label("The kill switch blocks protected traffic if the tunnel fails. It stays on when HopTerm closes. Disconnect locally to restore ordinary routing.");
                #[cfg(target_os="macos")]
                ui.weak("macOS setup stops if existing firewall rules or connections could bypass protection.");
                "Start VPN"
            }
            Review::Stop(g) => {
                ui.label(format!(
                    "Stop forwarding and key exchange on {}?",
                    g.account
                ));
                ui.monospace(&g.key);
                ui.label("This does not disable the kill switch on the client.");
                "Stop gateway"
            }
            Review::Disconnect => {
                ui.label("Disconnect this computer and remove the VPN kill switch? Protected traffic may use your normal internet connection again.");
                ui.label("The gateway stays active until you stop it separately.");
                "Disconnect"
            }
        };
        let gateway = match &review {
            Review::Gateway(check) => Some(&check.server),
            Review::Pair(p) => Some(&p.server),
            Review::Stop(g) => Some(g),
            _ => None,
        };
        if let Some(g) = gateway
            && let Err(e) = g.current(app)
        {
            ui.colored_label(ui.visuals().warn_fg_color, e);
            can_accept = false;
        }
        ui.checkbox(&mut self.consent, "I reviewed and approve this change");
        let (go, back) = ui
            .horizontal(|ui| {
                (
                    ui.add_enabled(can_accept && self.consent, ActionButton::primary(label))
                        .clicked(),
                    ui.add(ActionButton::new("Back")).clicked(),
                )
            })
            .inner;
        if !go && !back {
            self.review = Some(review);
            return Ok(());
        }
        self.consent = false;
        if back && matches!(review, Review::Gateway(_)) {
            self.admin = None;
        }
        if go {
            match review {
                Review::Gateway(check) => self.install(app, check)?,
                #[cfg(windows)]
                Review::Install => {
                    let (tx, rx) = mpsc::sync_channel(1);
                    std::thread::spawn(move || {
                        let result = if cfg!(test) {
                            Err("Installation disabled during tests.".into())
                        } else {
                            windows::setup()
                        };
                        let _ = tx.send(result);
                    });
                    self.begin(Waiting::Install, rx);
                }
                Review::Pair(pair) => self.start(app, pair)?,
                Review::Stop(g) => {
                    self.begin(Waiting::GatewayStop, self.remote(app, &g, VpnAction::Stop)?)
                }
                Review::Disconnect => self.begin(Waiting::ClientStop, local(VpnAction::Stop)),
            }
        }
        Ok(())
    }
    pub fn show(&mut self, ui: &mut Ui, app: &App) -> bool {
        ui.horizontal(|ui| {
            ui.heading("WireGuard VPN");
            ui.weak(if cfg!(target_os = "macos") {
                "Rosenpass   ·   macOS preview"
            } else if cfg!(target_os = "linux") {
                "Rosenpass   ·   Linux preview"
            } else if cfg!(windows) {
                "Rosenpass   ·   Windows preview"
            } else {
                "Rosenpass   ·   Preview"
            });
        });
        rule(ui);
        if self
            .admin
            .as_ref()
            .is_some_and(|(g, _)| g.current(app).is_err())
        {
            self.admin = None;
        }
        if let Some((step, rx)) = self.waiting.take() {
            // After a start request the gateway may keep a session, even if
            // this computer could not finish.
            let started = match &step {
                Waiting::GatewayStart(p) => Some((p.server.clone(), false)),
                Waiting::ClientStart(p) => Some((p.server.clone(), true)),
                _ => None,
            };
            let result = match rx.try_recv() {
                Ok(Ok(bytes)) => self.receive(app, step, bytes),
                Ok(Err(e)) => Err(e),
                Err(TryRecvError::Disconnected) => Err(LOST.into()),
                Err(TryRecvError::Empty) => {
                    self.waiting = Some((step, rx));
                    Ok(())
                }
            };
            if let Err(error) = result {
                self.admin = None;
                self.quick = None;
                self.error = error;
                match started {
                    Some((g, true)) => {
                        self.note = "The gateway is still running. Choose Stop gateway to end it, and Local status to check this computer.".into();
                        self.offer_stop = Some(g);
                    }
                    Some((g, false)) => {
                        self.note = "The gateway may have kept its VPN session. Choose Stop gateway first, then Connect or Prepare keys again.".into();
                        self.offer_stop = Some(g);
                    }
                    None => (),
                }
            }
        }
        if let Some((step, _)) = &self.waiting {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(step.message());
            });
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            if matches!(step, Waiting::Provision(_)) {
                ui.weak("Closing this panel stops monitoring. Setup may continue on the server. Check again before retrying.");
                return ui.add(ActionButton::new("Close panel")).clicked();
            }
            return false;
        }
        if !SUPPORTED && !cfg!(test) {
            ui.strong("The VPN client is available on Windows x64, Linux and macOS.");
            ui.label("These clients connect to a Linux gateway. This build cannot install a VPN or enforce a system kill switch.");
            ui.label("For individual apps, use Tools → SSH tunnels → SOCKS5. That option leaves system routes unchanged and has no kill switch.");
        } else if let Some(review) = self.review.take() {
            if let Err(e) = ui
                .push_id("vpn-review", |ui| self.review(ui, app, review))
                .inner
            {
                self.error = e
            }
        } else {
            ui.push_id("vpn-connect", |ui| self.form(ui, app));
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, &self.error);
        }
        if !self.note.is_empty() {
            ui.label(&self.note);
        }
        if self.review.is_none()
            && let Some(g) = self.offer_stop.clone()
            && ui
                .add(ActionButton::primary("Stop this gateway…"))
                .clicked()
        {
            self.consent = false;
            self.offer_stop = None;
            self.review = Some(Review::Stop(g));
        }
        rule(ui);
        ui.horizontal(|ui| {
            let done = ui.add(ActionButton::new("Done")).clicked();
            ui.hyperlink_to("Setup & recovery", SETUP);
            #[cfg(windows)]
            if self.review.is_none()
                && self.waiting.is_none()
                && self.installation == Installation::Ready
                && ui.add(ActionButton::new("Refresh tools…")).clicked()
            {
                self.consent = false;
                self.review = Some(Review::Install);
            }
            done || ui.input(|i| i.key_pressed(Key::Escape))
        })
        .inner
    }
}

#[cfg(test)]
impl Panel {
    fn test_gateway(app: &App) -> Gateway {
        Gateway::for_tab(&app.tabs[0], app).unwrap()
    }
    /// Save a reviewed pairing for the first tab and reselect it.
    pub(crate) fn simulate_saved_pairing(&mut self, app: &App) {
        let g = Self::test_gateway(app);
        let plan = Plan::client("203.0.113.7", None, "1.1.1.1").unwrap();
        let saved = pairing::Saved::from(&pairing::tests::pair(g.clone(), plan, 1, 2));
        pairing::remember(app.recovery.dir().unwrap(), &mut self.pairings, saved).unwrap();
        self.select(&g);
    }
    pub(crate) fn pairings_on_disk(app: &App) -> usize {
        pairing::load(app.recovery.dir().unwrap()).unwrap().len()
    }
    pub(crate) fn simulate_connect_pending(&mut self, app: &App) {
        self.quick = self.saved(&Self::test_gateway(app)).cloned();
        assert!(self.quick.is_some());
    }
    /// Deliver the gateway's public identity after Connect.
    pub(crate) fn simulate_connect_keys(&mut self, app: &App, peer: u8) -> Result<(), String> {
        let g = Self::test_gateway(app);
        self.quick = self.saved(&g).cloned();
        let plan = Plan::client("203.0.113.7", None, "1.1.1.1").unwrap();
        let own = pairing::tests::identity(1);
        let reply = serde_json::to_vec(&pairing::tests::identity(peer)).unwrap();
        self.receive(app, Waiting::RemoteKeys(g, plan, own), reply)
    }
    /// Queue a reply to a gateway (false) or client (true) start request.
    pub(crate) fn simulate_start_reply(&mut self, app: &App, client: bool, reply: Reply) {
        let plan = Plan::client("203.0.113.7", None, "1.1.1.1").unwrap();
        let pair = pairing::tests::pair(Self::test_gateway(app), plan, 1, 2);
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(reply).unwrap();
        let step = if client {
            Waiting::ClientStart(pair)
        } else {
            Waiting::GatewayStart(pair)
        };
        self.begin(step, rx);
    }
    pub(crate) fn starting_gateway(&self) -> bool {
        matches!(self.waiting, Some((Waiting::GatewayStart(_), _)))
    }
    pub(crate) fn reviewing_pair(&self) -> bool {
        matches!(self.review, Some(Review::Pair(_)))
    }
    pub(crate) fn offers_stop(&self) -> bool {
        self.offer_stop.is_some()
    }
    pub(crate) fn messages(&self) -> (&str, &str) {
        (&self.error, &self.note)
    }
    pub(crate) fn simulate_port(&mut self, port: &str) {
        self.port = port.into();
    }
    pub(crate) fn simulate_local_ports(&mut self, movable: bool) {
        self.local_ports = movable;
    }
    /// Ports of the plan waiting for this computer's keys, and why they moved.
    pub(crate) fn pending_ports(&self) -> Option<(Ports, &str)> {
        match &self.waiting {
            Some((Waiting::LocalKeys(_, plan), _)) => Some((plan.ports(), &self.port_note)),
            _ => None,
        }
    }
}

#[cfg(all(test, windows))]
impl Panel {
    pub(crate) fn simulate_missing_helper(&mut self) {
        self.installation = Installation::MissingHelper;
    }
}
