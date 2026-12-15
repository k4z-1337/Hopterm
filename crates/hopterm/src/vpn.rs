//! One button connects this computer to a Linux gateway over a trusted SSH
//! tab. Each step of the pipeline skips itself when nothing needs doing:
//! this PC's tools, the gateway's tools, its firewall and forwarding, any
//! leftover session, key pairing, both starts and the handshake. A failed
//! start is rolled back on both sides so the next Connect starts fresh.
//! SSH pairs the public identities. Local helpers keep the private keys,
//! firewall rules and routing changes outside the desktop process.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod client;
mod flow;
mod gateway;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
mod macos;
mod pairing;
mod prefs;
#[cfg(target_os = "macos")]
use macos::Installation;
#[cfg(windows)]
mod windows;
use super::{App, Tab, style::*};
use egui::{ComboBox, Key, TextEdit, Ui};
use hopterm_ssh::{Command, VpnAction, VpnRequest};
use hopterm_vpn::{Identity, Plan, Ports, Setup};
use std::{
    cell::RefCell,
    net::Ipv4Addr,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows::Installation;

const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));
const SETUP: &str = "https://github.com/k4z-1337/Hopterm/blob/main/docs/vpn.md";
type Reply = Result<Vec<u8>, String>;
const LOST: &str = "Result unknown. Check the client and gateway before trying again.";
/// How long Connect waits for traffic to pass the tunnel.
const HANDSHAKE: Duration = Duration::from_secs(15);
const NO_GATEWAY: &str = "Open an SSH tab to your Linux server first.";

#[cfg(windows)]
const HELPER: &str = r"C:\Program Files\HopTerm VPN\hopterm-vpn.exe";
#[cfg(target_os = "macos")]
const HELPER: &str = "/Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn";
#[cfg(target_os = "linux")]
const HELPER: &str = "/usr/bin/hopterm-vpn";

/// Ask the installed local helper a read-only question without privileges.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn probe_helper(arg: &str) -> Option<Vec<u8>> {
    let mut cmd = std::process::Command::new(HELPER);
    cmd.arg(arg)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    cmd.output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| out.stdout)
}

/// Whether the installed local helper accepts ports other than
/// 51820/51821. Helpers up to 1.6.5 fail the probe.
fn local_ports() -> bool {
    if cfg!(test) {
        return true;
    }
    #[cfg(any(target_os = "macos", windows))]
    if Installation::check() != Installation::Ready {
        return false;
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        probe_helper("capabilities")
            .is_some_and(|out| out == format!("{}\n", hopterm_vpn::CAPABILITIES).as_bytes())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    false
}

/// This PC's VPN tools, as far as Connect cares. Only Windows installs
/// them on its own.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tools {
    Current,
    /// Installed, but older than this desktop expects, or incomplete.
    Old,
    Missing,
}
#[cfg(windows)]
fn local_tools() -> Tools {
    match Installation::check() {
        Installation::MissingHelper => Tools::Missing,
        Installation::MissingTools => Tools::Old,
        Installation::Ready => {
            if probe_helper("tools")
                .is_some_and(|out| out == format!("{}\n", hopterm_vpn::TOOLS).as_bytes())
            {
                Tools::Current
            } else {
                Tools::Old
            }
        }
    }
}

fn spawn(work: impl FnOnce() -> Reply + Send + 'static) -> Receiver<Reply> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx
}

fn local(action: VpnAction) -> Receiver<Reply> {
    spawn(move || {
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
        result
    })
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
            .ok_or_else(|| {
                "The SSH tab to the server closed or reconnected. Choose Connect again.".into()
            })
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

/// A verified connection. Kept for this run of HopTerm, so reopening the
/// panel still shows Connected and offers Disconnect.
#[derive(Clone)]
struct Link {
    server: Gateway,
    verified: Instant,
}
thread_local! {
    static LINK: RefCell<Option<Link>> = const { RefCell::new(None) };
}
fn link() -> Option<Link> {
    LINK.with(|l| l.borrow().clone())
}
fn set_link(value: Option<Link>) {
    LINK.with(|l| *l.borrow_mut() = value);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Goal {
    /// The whole pipeline.
    Connect,
    /// Advanced: tools, firewall and forwarding on the gateway only.
    Setup,
}

/// Retries that may happen once per Connect.
#[derive(Default)]
struct Tried {
    leftover: bool,
    local: bool,
}

struct Job {
    goal: Goal,
    server: Gateway,
    plan: Option<Plan>,
    tried: Tried,
    /// Things to fix outside HopTerm, shown once Connect ends.
    warnings: Vec<String>,
    /// What the gateway preparation changed, for Advanced.
    summary: String,
    /// Why a started Connect is being rolled back.
    failure: String,
    undo_failed: bool,
    trust_new_key: bool,
}
impl Job {
    fn plan(&self) -> Result<Plan, String> {
        self.plan.clone().ok_or_else(|| LOST.into())
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
enum Stage {
    Probe,
    ToolsStop,
    ToolsInstall,
    Resolve,
    Check,
    Leftover,
    Package,
    Install,
    Prepare,
    LocalIdentity,
    LocalStop,
    RemoteIdentity(Identity),
    GatewayStart(Pair),
    ClientStart(Pair),
    Verify(Pair),
    Poll(Pair, Instant),
    Sleep(Pair, Instant),
    LocalStatus(Pair),
    UndoClient { gateway: bool },
    UndoGateway,
    DisconnectClient,
    DisconnectGateway,
    // Advanced, one request each.
    GatewayStatus,
    GatewayStop,
    ClientStatus,
    ClientStop,
    RemoveRules,
    Refresh { stopped: bool },
}

#[cfg(windows)]
const APPROVE: &str = " Approve the Windows prompt.";
#[cfg(target_os = "macos")]
const APPROVE: &str = " Approve the macOS prompt.";
#[cfg(not(any(windows, target_os = "macos")))]
const APPROVE: &str = " Approve the administrator prompt.";

impl Stage {
    fn message(&self) -> String {
        let (text, approve) = match self {
            Self::Probe => ("Checking this PC's VPN tools…", false),
            Self::ToolsStop | Self::Refresh { stopped: false } => (
                "Stopping any VPN session on this PC to update its tools…",
                true,
            ),
            Self::ToolsInstall | Self::Refresh { stopped: true } => {
                ("Updating this PC's VPN tools…", true)
            }
            Self::Resolve => ("Finding the server's IPv4 address…", false),
            Self::Check => ("Checking the server…", false),
            Self::Leftover => ("Stopping an earlier HopTerm session on the server…", false),
            Self::Package => ("Verifying the signed gateway package…", false),
            Self::Install => (
                "Installing the gateway tools on the server. This can take a few minutes…",
                false,
            ),
            Self::Prepare => ("Opening the VPN ports and forwarding on the server…", false),
            Self::LocalIdentity => ("Reading this PC's VPN keys…", true),
            Self::LocalStop => ("Clearing an earlier VPN session on this PC…", true),
            Self::RemoteIdentity(_) => ("Pairing keys with the server…", false),
            Self::GatewayStart(_) => ("Starting the server side…", false),
            Self::ClientStart(_) => ("Starting the tunnel on this PC…", true),
            Self::Verify(_) | Self::Poll(..) | Self::Sleep(..) => {
                ("Waiting for the handshake…", false)
            }
            Self::LocalStatus(_) => ("Checking the tunnel on this PC…", true),
            Self::UndoClient { .. } => ("Undoing the start on this PC…", true),
            Self::UndoGateway | Self::DisconnectGateway | Self::GatewayStop => {
                ("Stopping the server side…", false)
            }
            Self::DisconnectClient | Self::ClientStop => ("Disconnecting this PC…", true),
            Self::GatewayStatus => ("Checking the server side…", false),
            Self::ClientStatus => ("Checking this PC…", true),
            Self::RemoveRules => ("Removing HopTerm's firewall rules from the server…", false),
        };
        if approve {
            format!("{text}{APPROVE}")
        } else {
            text.into()
        }
    }
}

/// Paused until the user answers.
enum Ask {
    /// The server needs a sudo password for setup.
    Password,
    /// The gateway's VPN identity differs from the saved pairing.
    NewKey(Box<Pair>, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Simple,
    Advanced,
}

pub struct Panel {
    view: View,
    admin: Option<(Gateway, crate::model::Secret)>,
    #[cfg(any(target_os = "macos", windows))]
    installation: Installation,
    tab: u64,
    /// Public IPv4 override. Empty uses the SSH host or its resolved address.
    endpoint: String,
    /// WireGuard UDP port on the gateway. Empty picks one automatically.
    port: String,
    /// The local helper accepts ports other than 51820/51821.
    local_ports: bool,
    prefs: prefs::Prefs,
    /// DNS field while "Change" is open.
    dns: Option<String>,
    /// Selected networks, as typed in Advanced.
    routes: String,
    /// Reviewed pairings: public fingerprints and routing choices only.
    pairings: Vec<pairing::Saved>,
    job: Option<Job>,
    waiting: Option<(Stage, Receiver<Reply>)>,
    ask: Option<Ask>,
    note: String,
    error: String,
}

impl Panel {
    pub fn open(app: &App) -> Self {
        let dir = app.recovery.dir();
        let prefs = dir.map(prefs::load).unwrap_or_default();
        let loaded = dir.map(pairing::load).transpose();
        let mut panel = Self {
            view: View::Simple,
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
            routes: prefs.networks.clone().unwrap_or_default(),
            prefs,
            dns: None,
            pairings: loaded.clone().ok().flatten().unwrap_or_default(),
            job: None,
            waiting: None,
            ask: None,
            note: String::new(),
            error: String::new(),
        };
        let choices = panel.choices(app);
        let best = link()
            .and_then(|l| choices.iter().find(|g| **g == l.server).cloned())
            .or_else(|| {
                let active = app.tabs.get(app.active).map(|t| t.id);
                choices.iter().find(|g| Some(g.tab) == active).cloned()
            })
            .or_else(|| choices.first().cloned());
        if let Some(g) = best {
            panel.select(&g)
        }
        if let Err(e) = loaded {
            panel.note = e.into();
        }
        panel
    }
    fn choices(&self, app: &App) -> Vec<Gateway> {
        app.tabs
            .iter()
            .filter_map(|t| Gateway::for_tab(t, app))
            .collect()
    }
    fn saved(&self, g: &Gateway) -> Option<&pairing::Saved> {
        self.pairings.iter().find(|s| s.matches(g))
    }
    fn select(&mut self, g: &Gateway) {
        if self.tab == g.tab {
            return;
        }
        self.admin = None;
        self.tab = g.tab;
        self.endpoint.clear();
        self.port.clear();
        self.ask = None;
        self.note.clear();
        self.error.clear();
        // Keep a port and address the user chose for this server earlier.
        if let Some(plan) = self.saved(g).map(|s| s.plan.clone()) {
            if flow::literal_endpoint(&g.host).is_some_and(|ip| ip != plan.endpoint) {
                self.endpoint = plan.endpoint.to_string();
            }
            self.port = plan.ports.map(|p| p.wg.to_string()).unwrap_or_default();
        }
    }
    fn full(&self) -> bool {
        self.prefs.networks.is_none()
    }
    fn save_prefs(&mut self, app: &App) {
        if let Some(dir) = app.recovery.dir()
            && let Err(e) = prefs::save(dir, &self.prefs)
        {
            self.error = e.into();
        }
    }
    /// The plan for this Connect, once the endpoint is known.
    fn plan(&self, endpoint: Ipv4Addr) -> Result<Plan, String> {
        let dns = self.prefs.dns().to_string();
        let plan = Plan::client(&endpoint.to_string(), self.prefs.networks.as_deref(), &dns)?;
        match self.port.trim() {
            "" => Ok(plan),
            port => {
                let wg = port.parse().map_err(|_| Ports::new(0).unwrap_err())?;
                Ok(plan.with_ports(Ports::new(wg)?))
            }
        }
    }
    fn wait(&mut self, stage: Stage, rx: Receiver<Reply>) {
        self.waiting = Some((stage, rx));
    }
    fn job(&mut self) -> Result<&mut Job, String> {
        self.job.as_mut().ok_or_else(|| LOST.into())
    }
    fn server(&self) -> Result<Gateway, String> {
        self.job
            .as_ref()
            .map(|j| j.server.clone())
            .ok_or_else(|| LOST.into())
    }
    fn remote_step(&mut self, app: &App, stage: Stage, action: VpnAction) -> Result<(), String> {
        let rx = self.remote(app, &self.server()?, action)?;
        self.wait(stage, rx);
        Ok(())
    }

    // ---- Starting work ----

    fn reset(&mut self) {
        self.note.clear();
        self.error.clear();
        self.ask = None;
    }
    fn connect(&mut self, app: &App, g: Gateway, goal: Goal) {
        self.reset();
        self.dns = None;
        self.job = Some(Job {
            goal,
            server: g,
            plan: None,
            tried: Tried::default(),
            warnings: Vec::new(),
            summary: String::new(),
            failure: String::new(),
            undo_failed: false,
            trust_new_key: false,
        });
        #[cfg(windows)]
        if goal == Goal::Connect {
            self.wait(
                Stage::Probe,
                spawn(|| {
                    Ok(
                        match if cfg!(test) {
                            Tools::Current
                        } else {
                            local_tools()
                        } {
                            Tools::Current => b"current".to_vec(),
                            Tools::Old => b"old".to_vec(),
                            Tools::Missing => b"missing".to_vec(),
                        },
                    )
                }),
            );
            return;
        }
        if let Err(e) = self.locate(app) {
            self.fail(e);
        }
    }
    /// Find the gateway's public IPv4, then check the server.
    fn locate(&mut self, app: &App) -> Result<(), String> {
        let g = self.server()?;
        let manual = self.endpoint.trim();
        let ip = if manual.is_empty() {
            flow::literal_endpoint(&g.host)
        } else {
            Some(manual.parse().map_err(
                |_| "Enter the server's public IPv4 address in Advanced, or leave it empty.",
            )?)
        };
        match ip {
            Some(ip) => {
                self.job()?.plan = Some(self.plan(ip)?);
                self.check(app)
            }
            None => {
                let host = g.host.clone();
                self.wait(
                    Stage::Resolve,
                    spawn(move || {
                        use std::net::ToSocketAddrs;
                        let found = if cfg!(test) {
                            None
                        } else {
                            (host.as_str(), 22).to_socket_addrs().ok().and_then(|mut a| {
                                a.find_map(|a| match a.ip() {
                                    std::net::IpAddr::V4(ip) => Some(ip),
                                    _ => None,
                                })
                            })
                        };
                        found.map(|ip| ip.to_string().into_bytes()).ok_or_else(|| {
                            format!("Couldn't find an IPv4 address for {host}. Enter the server's public IPv4 in Advanced.")
                        })
                    }),
                );
                Ok(())
            }
        }
    }
    fn check(&mut self, app: &App) -> Result<(), String> {
        self.remote_step(app, Stage::Check, VpnAction::CheckGateway)
    }
    fn identity(&mut self) {
        self.wait(Stage::LocalIdentity, local(VpnAction::Identity));
    }
    fn start_gateway(&mut self, app: &App, pair: Pair) -> Result<(), String> {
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
        self.wait(Stage::GatewayStart(pair), rx);
        Ok(())
    }
    /// Prove that traffic passes the tunnel. A full tunnel tries a few TCP
    /// connections, which nothing else can reach while the kill switch is on.
    /// Selected networks ask the gateway, whose SSH session still works.
    fn verify(&mut self, app: &App, pair: Pair) {
        let deadline = Instant::now() + HANDSHAKE;
        if pair.client.plan.routes.is_empty() {
            let targets = flow::probes(pair.client.plan.dns.unwrap_or(prefs::DEFAULT_DNS));
            self.wait(
                Stage::Verify(pair),
                spawn(move || {
                    if cfg!(test) {
                        return Err("Tunnel probes are disabled in tests.".into());
                    }
                    while Instant::now() < deadline {
                        for t in &targets {
                            if std::net::TcpStream::connect_timeout(t, Duration::from_secs(2))
                                .is_ok()
                            {
                                return Ok(b"ok".to_vec());
                            }
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Err("No traffic through the tunnel.".into())
                }),
            );
        } else {
            self.poll(app, pair, deadline);
        }
    }
    fn poll(&mut self, app: &App, pair: Pair, deadline: Instant) {
        match self.remote(app, &pair.server, VpnAction::Status) {
            Ok(rx) => self.wait(Stage::Poll(pair, deadline), rx),
            Err(_) => self.wait(Stage::LocalStatus(pair), local(VpnAction::Status)),
        }
    }
    fn connected(&mut self, server: Gateway) {
        set_link(Some(Link {
            server,
            verified: Instant::now(),
        }));
        let job = self.job.take();
        if let Some(job) = job {
            self.note = job.warnings.join(" ");
            if !job.summary.is_empty() {
                self.note = format!("{} {}", job.summary, self.note).trim().to_owned();
            }
        }
    }
    /// Roll back a started Connect, then show why it failed.
    fn undo(&mut self, app: &App, reason: String, client: bool, gateway: bool) {
        if let Some(job) = self.job.as_mut() {
            job.failure = reason;
        }
        if client {
            self.wait(Stage::UndoClient { gateway }, local(VpnAction::Stop));
        } else if gateway {
            if self
                .remote_step(app, Stage::UndoGateway, VpnAction::Stop)
                .is_err()
            {
                if let Some(job) = self.job.as_mut() {
                    job.undo_failed = true;
                }
                self.finish_undo();
            }
        } else {
            self.finish_undo();
        }
    }
    fn finish_undo(&mut self) {
        let Some(job) = self.job.take() else { return };
        let mut text = job.failure;
        text.push_str(if job.undo_failed {
            " HopTerm could not undo every step. Use Disconnect this PC only or Stop gateway only in Advanced."
        } else {
            " HopTerm undid the start on both sides, so the next Connect starts fresh."
        });
        self.error = text;
    }
    fn fail(&mut self, error: String) {
        self.job = None;
        self.error = flow::plain(&error);
    }

    // ---- Replies ----

    fn advance(&mut self, app: &App, stage: Stage, reply: Reply) -> Result<(), String> {
        let exact = |bytes: &[u8], ok: &str| {
            if bytes == format!("{ok}\n").as_bytes() {
                Ok(())
            } else {
                Err(LOST.to_owned())
            }
        };
        match stage {
            Stage::Probe => match reply.as_deref() {
                Ok(b"current") => self.locate(app)?,
                Ok(b"missing") => self.wait(Stage::ToolsInstall, install_tools()),
                _ => {
                    let refreshed =
                        self.prefs.tools_for.as_deref() == Some(env!("CARGO_PKG_VERSION"));
                    // A release whose helper predates the probe refreshes once.
                    if refreshed {
                        self.locate(app)?
                    } else {
                        self.wait(Stage::ToolsStop, local(VpnAction::Stop))
                    }
                }
            },
            // Update the tools even if nothing was running to stop.
            Stage::ToolsStop => {
                set_link(None);
                self.wait(Stage::ToolsInstall, install_tools())
            }
            Stage::ToolsInstall => {
                reply.map_err(|e| format!("Couldn't install this PC's VPN tools. {e}"))?;
                self.tools_refreshed(app);
                self.locate(app)?
            }
            Stage::Resolve => {
                let text = String::from_utf8(reply?).map_err(|_| LOST)?;
                let ip = text.parse().map_err(|_| LOST)?;
                self.job()?.plan = Some(self.plan(ip)?);
                self.check(app)?
            }
            Stage::Check => self.checked(app, &reply?)?,
            Stage::Leftover => {
                self.job()?.tried.leftover = true;
                match reply.and_then(|b| exact(&b, "stopped")) {
                    Ok(()) => self.check(app)?,
                    // Stopping needs sudo, which this server only gives with a password.
                    Err(_) if !self.has_password(&self.server()?) => {
                        self.job()?.tried.leftover = false;
                        self.ask_password()?
                    }
                    Err(e) => return Err(e),
                }
            }
            Stage::Package => {
                let package_sha256 = String::from_utf8(reply.map_err(|_| {
                    "Could not verify the signed Linux package on GitHub. Nothing was sent to the server. Check your connection and try again."
                })?)
                .map_err(|_| LOST)?;
                let rx = self.remote(
                    app,
                    &self.server()?,
                    VpnAction::InstallGateway {
                        package_sha256,
                        forward: false,
                    },
                )?;
                self.wait(Stage::Install, rx);
            }
            Stage::Install => {
                let bytes = reply?;
                if bytes != b"installed\n" {
                    return Err(gateway::failure(&bytes).into());
                }
                self.prepare(app)?
            }
            Stage::Prepare => {
                let prepared = flow::Prepared::parse(&reply?)?;
                let ports = self.job()?.plan()?.ports();
                let job = self.job()?;
                job.summary = prepared.summary(ports);
                job.warnings
                    .extend(prepared.warnings().into_iter().map(String::from));
                if job.goal == Goal::Setup {
                    let job = self.job.take().ok_or(LOST)?;
                    self.note = format!("{} {}", job.summary, job.warnings.join(" "))
                        .trim()
                        .to_owned();
                } else {
                    self.identity()
                }
            }
            Stage::LocalIdentity => match reply {
                Ok(bytes) => {
                    let own = Identity::decode(&bytes)?;
                    let rx = self.remote(app, &self.server()?, VpnAction::Identity)?;
                    self.wait(Stage::RemoteIdentity(own), rx);
                }
                Err(e) if flow::stale_local(&e) && !self.job()?.tried.local => {
                    self.job()?.tried.local = true;
                    self.wait(Stage::LocalStop, local(VpnAction::Stop));
                }
                Err(e) => return Err(e),
            },
            Stage::LocalStop => {
                exact(&reply?, "stopped")?;
                set_link(None);
                self.identity()
            }
            Stage::RemoteIdentity(own) => {
                let server = self.server()?;
                server.current(app)?;
                let client = Setup {
                    plan: self.job()?.plan()?,
                    own,
                    peer: Identity::decode(&reply?)?,
                };
                client.validate()?;
                let pair = Pair { server, client };
                let now = pair.client.peer.fingerprint();
                if !self.job()?.trust_new_key
                    && let Some(saved) = self.saved(&pair.server)
                    && saved.gateway != now
                {
                    self.ask = Some(Ask::NewKey(Box::new(pair), now));
                    return Ok(());
                }
                self.start_gateway(app, pair)?
            }
            Stage::GatewayStart(pair) => match reply.and_then(|b| exact(&b, "started")) {
                Ok(()) => {
                    let data = serde_json::to_vec(&pair.client).map_err(|_| LOST)?;
                    self.wait(Stage::ClientStart(pair), local(VpnAction::Start(data)));
                }
                Err(e) => self.undo(app, flow::plain(&e), false, true),
            },
            Stage::ClientStart(pair) => match reply.and_then(|b| exact(&b, "started")) {
                Ok(()) => {
                    self.remember(app, &pair);
                    self.verify(app, pair)
                }
                Err(e) => self.undo(app, flow::plain(&e), true, true),
            },
            Stage::Verify(pair) => match reply {
                Ok(_) => self.connected(pair.server),
                Err(_) => self.wait(Stage::LocalStatus(pair), local(VpnAction::Status)),
            },
            Stage::Poll(pair, deadline) => match reply.as_deref() {
                Ok(b"Connected\n") => self.connected(pair.server),
                Ok(_) if Instant::now() < deadline => {
                    let until = Instant::now() + Duration::from_millis(1500);
                    self.wait(
                        Stage::Sleep(pair, deadline),
                        spawn(move || {
                            std::thread::sleep(until.saturating_duration_since(Instant::now()));
                            Ok(Vec::new())
                        }),
                    )
                }
                Ok(_) => {
                    let ports = pair.client.plan.ports();
                    self.undo(app, flow::no_reply(ports), true, true)
                }
                Err(_) => self.wait(Stage::LocalStatus(pair), local(VpnAction::Status)),
            },
            Stage::Sleep(pair, deadline) => self.poll(app, pair, deadline),
            Stage::LocalStatus(pair) => {
                let ports = pair.client.plan.ports();
                let reason = match reply.as_deref() {
                    Ok(b"Connected\n") => flow::NO_TRAFFIC.to_owned(),
                    _ => flow::no_reply(ports),
                };
                self.undo(app, reason, true, true)
            }
            Stage::UndoClient { gateway } => {
                if reply.and_then(|b| exact(&b, "stopped")).is_err() {
                    self.job()?.undo_failed = true;
                }
                set_link(None);
                let failure = self.job()?.failure.clone();
                self.undo(app, failure, false, gateway)
            }
            Stage::UndoGateway => {
                if reply.and_then(|b| exact(&b, "stopped")).is_err() {
                    self.job()?.undo_failed = true;
                }
                self.finish_undo()
            }
            Stage::DisconnectClient => {
                exact(&reply?, "stopped")?;
                set_link(None);
                let server = self.server()?;
                if server.current(app).is_ok() {
                    self.remote_step(app, Stage::DisconnectGateway, VpnAction::Stop)?;
                } else {
                    self.job = None;
                    self.note = "Disconnected. Normal routing is back on this PC. HopTerm stops the server side on the next Connect.".into();
                }
            }
            Stage::DisconnectGateway => {
                self.job = None;
                self.note = match reply.and_then(|b| exact(&b, "stopped")) {
                    Ok(()) => "Disconnected. Normal routing is back on this PC and the server side stopped.".into(),
                    Err(_) => "Disconnected. Normal routing is back on this PC. HopTerm couldn't reach the server, so it stops the server side on the next Connect.".into(),
                };
            }
            Stage::GatewayStatus => self.note = format!("Server · {}", status(&reply?, true)),
            Stage::ClientStatus => self.note = format!("This PC · {}", status(&reply?, false)),
            Stage::GatewayStop => {
                exact(&reply?, "stopped")?;
                self.note =
                    "Server side stopped. This PC keeps its kill switch until you disconnect it."
                        .into();
            }
            Stage::ClientStop => {
                exact(&reply?, "stopped")?;
                set_link(None);
                self.note = "This PC is disconnected. Normal routing restored.".into();
            }
            Stage::RemoveRules => self.note = flow::removed(&reply?)?,
            Stage::Refresh { stopped: false } => {
                set_link(None);
                self.wait(Stage::Refresh { stopped: true }, install_tools())
            }
            Stage::Refresh { stopped: true } => {
                reply?;
                self.tools_refreshed(app);
                self.note = "This PC's VPN tools are up to date.".into();
            }
        }
        Ok(())
    }

    fn tools_refreshed(&mut self, app: &App) {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.installation = if cfg!(test) {
                Installation::Ready
            } else {
                Installation::check()
            };
        }
        self.local_ports = local_ports();
        self.prefs.tools_for = Some(env!("CARGO_PKG_VERSION").into());
        self.save_prefs(app);
    }

    /// Act on the gateway check: stop a leftover session, ask for a sudo
    /// password, install or update the tools, then prepare the gateway.
    fn checked(&mut self, app: &App, bytes: &[u8]) -> Result<(), String> {
        self.server()?.current(app)?;
        let local_ports = self.local_ports;
        let job = self.job()?;
        if gateway::active(bytes) {
            if job.goal == Goal::Connect && !job.tried.leftover {
                // A session from an earlier attempt. Connect replaces it.
                return self.remote_step(app, Stage::Leftover, VpnAction::Stop);
            }
            return Err(gateway::failure(bytes).into());
        }
        // Keep manually provisioned servers on other distributions usable.
        if bytes == b"error platform\n" && job.goal == Goal::Connect {
            job.warnings.push(
                "This server is not Ubuntu 24.04+ or Debian 13+, so HopTerm did not set up its firewall or forwarding.".into(),
            );
            self.identity();
            return Ok(());
        }
        let check = gateway::Check::parse(bytes)?;
        let (plan, moved) = gateway::choose_ports(&check, job.plan()?, local_ports)?;
        let job = self.job()?;
        job.plan = Some(plan);
        job.warnings.extend(moved);
        let password = self.has_password(&self.server()?);
        let restricted = !check.admin && check.status;
        if check.admin || password {
            if check.needs_install() {
                self.wait(
                    Stage::Package,
                    spawn(|| {
                        if cfg!(test) {
                            return Err("Gateway downloads are disabled in tests.".into());
                        }
                        crate::updates::gateway_package_hash()
                            .map(String::into_bytes)
                            .map_err(|_| String::new())
                    }),
                );
                return Ok(());
            }
            return self.prepare(app);
        }
        if restricted
            && !check.needs_install()
            && check.forwarding
            && self.job()?.goal == Goal::Connect
        {
            // sudo here only runs the HopTerm helper. Skip what needs more.
            self.job()?.warnings.push("This account's sudo only runs the HopTerm helper, so HopTerm left the server firewall unchanged.".into());
            self.identity();
            return Ok(());
        }
        self.ask_password()
    }
    fn ask_password(&mut self) -> Result<(), String> {
        self.ask = Some(Ask::Password);
        let server = self.server()?;
        if self.admin.as_ref().is_none_or(|(g, _)| *g != server) {
            self.admin = Some((server, Default::default()));
        }
        Ok(())
    }
    fn prepare(&mut self, app: &App) -> Result<(), String> {
        let wg = self.job()?.plan()?.ports().wg;
        self.remote_step(app, Stage::Prepare, VpnAction::PrepareGateway { wg })
    }
    /// Save the pairing once both sides started, so a changed gateway key
    /// can be noticed next time.
    fn remember(&mut self, app: &App, pair: &Pair) {
        let saved = pairing::Saved::from(pair);
        if self.saved(&pair.server) == Some(&saved) {
            return;
        }
        let result = app
            .recovery
            .dir()
            .ok_or("Local storage is unavailable, so the pairing was not saved.")
            .and_then(|dir| pairing::remember(dir, &mut self.pairings, saved));
        if let (Err(e), Some(job)) = (result, self.job.as_mut()) {
            job.warnings.push(e.into());
        }
    }
    fn disconnect(&mut self, server: Option<Gateway>) {
        self.reset();
        self.job = server.map(|server| Job {
            goal: Goal::Connect,
            server,
            plan: None,
            tried: Tried::default(),
            warnings: Vec::new(),
            summary: String::new(),
            failure: String::new(),
            undo_failed: false,
            trust_new_key: false,
        });
        if self.job.is_some() {
            self.wait(Stage::DisconnectClient, local(VpnAction::Stop));
        } else {
            self.wait(Stage::ClientStop, local(VpnAction::Stop));
        }
    }
    fn single(&mut self, app: &App, g: &Gateway, stage: Stage, action: VpnAction) {
        self.reset();
        match self.remote(app, g, action) {
            Ok(rx) => self.wait(stage, rx),
            Err(e) => self.error = e,
        }
    }

    // ---- Drawing ----

    fn simple(&mut self, ui: &mut Ui, app: &App, current: Option<&Gateway>) {
        let linked = link();
        let connected = linked.is_some();
        #[cfg(target_os = "macos")]
        if let Some(issue) = self.installation.issue() {
            ui.colored_label(ui.visuals().warn_fg_color, issue);
            ui.hyperlink_to("Set up the Mac VPN helper", SETUP);
            return;
        }
        let Some(g) = current else {
            ui.label(NO_GATEWAY);
            if connected && ui.add(ActionButton::new("Disconnect")).clicked() {
                self.disconnect(None);
            }
            return;
        };
        ui.add_space(4.);
        let busy = self.waiting.is_some() || self.ask.is_some();
        let label = if connected { "Disconnect" } else { "Connect" };
        let big = ActionButton::primary(label).font(crate::chrome::bold(16.));
        if ui
            .add_enabled(!busy, big)
            .on_hover_text(if connected {
                "Stop the tunnel on this PC and on the server"
            } else {
                "Set up everything needed and connect"
            })
            .clicked()
        {
            if connected {
                self.disconnect(Some(g.clone()));
            } else {
                self.connect(app, g.clone(), Goal::Connect);
            }
        }
        ui.add_space(4.);
        // The status line: the current step, the result or the one problem.
        if let Some((stage, _)) = &self.waiting {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(stage.message());
            });
        } else if !self.error.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, &self.error);
        } else if let Some(l) = &linked {
            ui.colored_label(
                accent(ui),
                format!(
                    "Connected · handshake verified {} ago",
                    ago(l.verified.elapsed())
                ),
            );
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        } else {
            ui.weak("Not connected");
        }
        if !self.note.is_empty() && self.waiting.is_none() {
            ui.label(&self.note);
        }
        match self.ask.take() {
            Some(Ask::Password) => {
                ui.add_space(4.);
                ui.strong("This server needs your sudo password to set up the VPN.");
                let mut go = false;
                if let Some((_, pw)) = &mut self.admin {
                    let r = crate::backup::secret_field(ui, pw, "Server sudo password", false);
                    go = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
                ui.horizontal(|ui| {
                    let ready = self.admin.as_ref().is_some_and(|(_, p)| !p.is_empty());
                    go |= ui
                        .add_enabled(ready, ActionButton::primary("Continue"))
                        .clicked();
                    if ui.add(ActionButton::new("Cancel")).clicked() {
                        self.job = None;
                        self.admin = None;
                        return;
                    }
                    if go && ready {
                        self.error.clear();
                        if let Err(e) = self.check(app) {
                            self.fail(e);
                        }
                    } else {
                        self.ask = Some(Ask::Password);
                    }
                });
            }
            Some(Ask::NewKey(pair, now)) => {
                ui.add_space(4.);
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "The server's VPN key changed since you last connected. Continue only if you reinstalled or reset the gateway.",
                );
                ui.monospace(format!("New key {now}"));
                ui.horizontal(|ui| {
                    if ui
                        .add(ActionButton::primary("Trust new gateway key"))
                        .clicked()
                    {
                        if let Some(job) = self.job.as_mut() {
                            job.trust_new_key = true;
                        }
                        if let Err(e) = self.start_gateway(app, *pair) {
                            self.fail(e);
                        }
                    } else if ui.add(ActionButton::new("Cancel")).clicked() {
                        self.job = None;
                    } else {
                        self.ask = Some(Ask::NewKey(pair, now));
                    }
                });
            }
            None => (),
        }
        ui.add_space(6.);
        rule(ui);
        // Routing and DNS on one line. DNS opens one field.
        if self.full() {
            ui.horizontal_wrapped(|ui| {
                ui.label("Full tunnel");
                ui.weak("·");
                match self.prefs.dns {
                    None => ui.label(format!("DNS {} (default)", prefs::DEFAULT_DNS)),
                    Some(ip) => ui.label(format!("DNS {ip}")),
                };
                if self.dns.is_none() && ui.add(ActionButton::new("Change")).clicked() {
                    self.dns = Some(self.prefs.dns.map(|ip| ip.to_string()).unwrap_or_default());
                }
            });
            if let Some(text) = &mut self.dns {
                let mut done = false;
                ui.horizontal(|ui| {
                    let r = ui.add(
                        TextEdit::singleline(text)
                            .desired_width(150.)
                            .hint_text(prefs::DEFAULT_DNS.to_string())
                            .char_limit(15),
                    );
                    done = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    done |= ui.add(ActionButton::new("Save")).clicked();
                    ui.weak("Empty uses the default.");
                });
                if done {
                    let text = text.clone();
                    match self.prefs.set_dns(&text) {
                        Ok(()) => {
                            self.dns = None;
                            self.save_prefs(app);
                        }
                        Err(e) => self.error = e.into(),
                    }
                }
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "Selected networks · {}",
                    self.prefs.networks.as_deref().unwrap_or_default()
                ));
                if ui.add(ActionButton::new("Change")).clicked() {
                    self.view = View::Advanced;
                }
            });
        }
        if !busy && !connected {
            ui.weak("Connect sets up the server, opens its firewall for the VPN and starts the tunnel. The kill switch stays on until you disconnect.");
        }
    }

    fn advanced(&mut self, ui: &mut Ui, app: &App, current: Option<&Gateway>) {
        #[cfg(any(target_os = "macos", windows))]
        let can_manage = self.installation != Installation::MissingHelper;
        #[cfg(not(any(target_os = "macos", windows)))]
        let can_manage = true;
        let idle = self.waiting.is_none() && self.ask.is_none();
        ui.strong("Routing");
        let mut full = self.full();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut full, true, "Full tunnel");
            ui.selectable_value(&mut full, false, "Selected networks");
        });
        if full != self.full() {
            self.prefs.networks = if full {
                None
            } else {
                Some(self.routes.clone())
            };
            self.save_prefs(app);
        }
        if full {
            ui.label("Route all IPv4 through the gateway. IPv6 is blocked until you disconnect.");
        } else {
            ui.label("Protect these IPv4 networks only. Other traffic and DNS stay local.");
            let r = ui.add(
                TextEdit::singleline(&mut self.routes)
                    .desired_width(540.)
                    .hint_text("10.40.0.0/16, 172.16.1.0/24")
                    .char_limit(512),
            );
            if r.changed() {
                self.prefs.networks = Some(self.routes.clone());
            }
            if r.lost_focus() {
                self.save_prefs(app);
            }
            if let Err(e) = Plan::client("192.0.2.1", Some(&self.routes), "") {
                ui.weak(e);
            }
        }
        rule(ui);
        ui.strong("Server");
        if let Some(g) = current {
            ui.horizontal(|ui| {
                ui.label("Public IPv4");
                ui.add(
                    TextEdit::singleline(&mut self.endpoint)
                        .desired_width(158.)
                        .hint_text(
                            flow::literal_endpoint(&g.host)
                                .map_or("Auto".into(), |ip| ip.to_string()),
                        )
                        .char_limit(15),
                );
                ui.weak("Empty uses the SSH address");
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
            let mut enabled = self.admin.as_ref().is_some_and(|(b, _)| b == g);
            if ui
                .checkbox(&mut enabled, "Use a server sudo password")
                .changed()
            {
                self.admin = enabled.then(|| (g.clone(), Default::default()));
            }
            if let Some((_, pw)) = &mut self.admin {
                gateway::password_field(ui, pw);
            }
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(idle, |ui| {
                    if ui.add(ActionButton::new("Set up gateway")).clicked() {
                        self.connect(app, g.clone(), Goal::Setup);
                    }
                    if ui.add(ActionButton::new("Gateway status")).clicked() {
                        self.single(app, g, Stage::GatewayStatus, VpnAction::Status);
                    }
                    if ui.add(ActionButton::new("Stop gateway only")).clicked() {
                        self.single(app, g, Stage::GatewayStop, VpnAction::Stop);
                    }
                    if ui
                        .add(ActionButton::new("Remove HopTerm firewall rules from gateway"))
                        .on_hover_text("Removes only the ufw rules commented 'HopTerm VPN' and HopTerm's AppArmor line")
                        .clicked()
                    {
                        self.single(app, g, Stage::RemoveRules, VpnAction::RemoveFirewall);
                    }
                });
            });
            if let Some(saved) = self.saved(g).cloned() {
                ui.monospace(format!("SSH     {}", g.key));
                ui.monospace(format!("Client  {}", saved.client));
                ui.monospace(format!("Gateway {}", saved.gateway));
                if ui
                    .add_enabled(idle, ActionButton::new("Forget pairing"))
                    .clicked()
                {
                    let result = app
                        .recovery
                        .dir()
                        .ok_or("Local storage is unavailable.")
                        .and_then(|dir| pairing::forget(dir, &mut self.pairings, g));
                    match result {
                        Ok(()) => self.note =
                            "Pairing forgotten. The next Connect trusts the gateway's key again."
                                .into(),
                        Err(e) => self.error = e.into(),
                    }
                }
            } else {
                ui.monospace(format!("SSH     {}", g.key));
                ui.weak("Fingerprints appear here after the first Connect.");
            }
        } else {
            ui.label(NO_GATEWAY);
        }
        rule(ui);
        ui.strong("This PC");
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(idle && can_manage, |ui| {
                if ui.add(ActionButton::new("Local status")).clicked() {
                    self.reset();
                    self.wait(Stage::ClientStatus, local(VpnAction::Status));
                }
                if ui
                    .add(ActionButton::new("Disconnect this PC only"))
                    .clicked()
                {
                    self.reset();
                    self.wait(Stage::ClientStop, local(VpnAction::Stop));
                }
            });
            #[cfg(windows)]
            if ui
                .add_enabled(idle, ActionButton::new("Refresh Windows tools"))
                .clicked()
            {
                self.reset();
                let stage = if can_manage {
                    Stage::Refresh { stopped: false }
                } else {
                    Stage::Refresh { stopped: true }
                };
                let rx = if can_manage {
                    local(VpnAction::Stop)
                } else {
                    install_tools()
                };
                self.wait(stage, rx);
            }
        });
        #[cfg(any(target_os = "macos", windows))]
        if let Some(issue) = self.installation.issue() {
            ui.weak(issue);
        }
        ui.colored_label(accent(ui), "Kill switch enabled before the tunnel starts");
    }

    pub fn show(&mut self, ui: &mut Ui, app: &App) -> bool {
        ui.horizontal(|ui| {
            ui.heading("VPN");
            ui.weak(if cfg!(target_os = "macos") {
                "WireGuard + Rosenpass   ·   macOS preview"
            } else if cfg!(target_os = "linux") {
                "WireGuard + Rosenpass   ·   Linux preview"
            } else if cfg!(windows) {
                "WireGuard + Rosenpass   ·   Windows preview"
            } else {
                "WireGuard + Rosenpass   ·   Preview"
            });
        });
        ui.horizontal(|ui| {
            for (view, label) in [(View::Simple, "Simple"), (View::Advanced, "Advanced")] {
                if ui
                    .add(ActionButton::new(label).selected(self.view == view))
                    .clicked()
                {
                    self.view = view;
                }
            }
        });
        rule(ui);
        if self
            .admin
            .as_ref()
            .is_some_and(|(g, _)| g.current(app).is_err())
        {
            self.admin = None;
        }
        if let Some((stage, rx)) = self.waiting.take() {
            match rx.try_recv() {
                Ok(reply) => self.deliver(app, stage, reply),
                Err(TryRecvError::Disconnected) => self.deliver(app, stage, Err(LOST.into())),
                Err(TryRecvError::Empty) => self.waiting = Some((stage, rx)),
            }
        }
        if self.waiting.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let choices = self.choices(app);
        let current = choices.iter().find(|g| g.tab == self.tab).cloned();
        if !SUPPORTED && !cfg!(test) {
            ui.strong("The VPN client is available on Windows x64, Linux and macOS.");
            ui.label("These clients connect to a Linux gateway. This build cannot install a VPN or enforce a system kill switch.");
            ui.label("For individual apps, use Tools → SSH tunnels → SOCKS5. That option leaves system routes unchanged and has no kill switch.");
        } else {
            // Pick the server only when there is a real choice.
            if choices.len() > 1 {
                ui.horizontal(|ui| {
                    ui.strong("Server");
                    ComboBox::from_id_salt("vpn-tab")
                        .selected_text(
                            current
                                .as_ref()
                                .map_or("Choose a server", |g| g.account.as_str()),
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
                                }
                            }
                        });
                });
            } else if let Some(g) = &current {
                ui.horizontal(|ui| {
                    ui.strong("Server");
                    ui.label(&g.account);
                });
            }
            let current = choices.iter().find(|g| g.tab == self.tab);
            match self.view {
                View::Simple => ui.push_id("vpn-simple", |ui| self.simple(ui, app, current)),
                View::Advanced => {
                    ui.push_id("vpn-advanced", |ui| {
                        self.advanced(ui, app, current);
                        // Advanced shows results below its controls.
                        if let Some((stage, _)) = &self.waiting {
                            ui.horizontal_wrapped(|ui| {
                                ui.spinner();
                                ui.label(stage.message());
                            });
                        }
                        if !self.error.is_empty() {
                            ui.colored_label(ui.visuals().warn_fg_color, &self.error);
                        }
                        if !self.note.is_empty() {
                            ui.label(&self.note);
                        }
                        if self.ask.is_some() {
                            ui.weak("Connect is waiting for your answer on the Connect tab.");
                        }
                    })
                }
            };
        }
        rule(ui);
        ui.horizontal(|ui| {
            let done = ui.add(ActionButton::new("Done")).clicked();
            ui.hyperlink_to("Setup & recovery", SETUP);
            done || ui.input(|i| i.key_pressed(Key::Escape))
        })
        .inner
    }

    fn deliver(&mut self, app: &App, stage: Stage, reply: Reply) {
        if let Err(e) = self.advance(app, stage, reply) {
            // A wrong sudo password: ask again instead of ending Connect.
            if e.contains("Check your sudo access and password")
                && self.job.is_some()
                && self.ask_password().is_ok()
            {
                if let Some((_, pw)) = &mut self.admin {
                    pw.clear();
                }
                self.error = "The server did not accept that sudo password. Enter it again.".into();
                return;
            }
            self.fail(e);
        }
    }
}

fn install_tools() -> Receiver<Reply> {
    spawn(|| {
        #[cfg(windows)]
        {
            if cfg!(test) {
                Err("Installation disabled during tests.".into())
            } else {
                windows::setup()
            }
        }
        #[cfg(not(windows))]
        Err("Install the VPN helper as described in Setup & recovery.".into())
    })
}

fn ago(d: Duration) -> String {
    match d.as_secs() {
        s @ 0..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

fn status(bytes: &[u8], gateway: bool) -> &'static str {
    match bytes {
        b"Stopped\n" => "Stopped",
        b"Connected\n" => "Recent WireGuard handshake and Rosenpass running",
        b"Waiting for handshake\n" => "Waiting for handshake",
        b"WireGuard handshake is stale\n" => "WireGuard handshake is stale",
        b"VPN protection incomplete. Disconnect and retry\n" if gateway => {
            "Protection incomplete. Choose Connect to replace the session."
        }
        b"Rosenpass is not running. Disconnect and retry\n" if gateway => {
            "Rosenpass stopped. Choose Connect to replace the session."
        }
        b"VPN protection incomplete. Disconnect and retry\n" => {
            "Protection incomplete. Disconnect and retry."
        }
        b"Rosenpass is not running. Disconnect and retry\n" => {
            "Rosenpass stopped. Disconnect and retry."
        }
        _ => "Check the VPN helper on this machine. Status could not be verified.",
    }
}

#[cfg(test)]
mod tests;
