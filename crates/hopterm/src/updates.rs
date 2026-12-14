//! Device-local update policy. Network and hashing run off the UI thread.
//! Only a normal application exit can replace installed files.
mod github;
mod notes;
pub(crate) use notes::installed as changelog;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

use crate::style::{Icon, action_button, check, confirm, rule};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
// The gateway installer is compatible with this specific helper build.
// Its package stays pinned across desktop releases.
const GATEWAY_VERSION: &str = "1.6.6";
const DAY: u64 = 24 * 3600;
const SAVE_ERROR: &str =
    "Couldn’t save update preferences. Check the workspace folder permissions.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    WindowsZip,
    LinuxTar,
    LinuxDeb,
    MacArm,
    MacIntel,
}

impl Target {
    // Fallback for a read-only mount or unpackaged build. This determines
    // the manual download only. Automatic replacement requires a known layout.
    fn native(os: &str, arch: &str, abi: &str) -> Option<Self> {
        match (os, arch, abi) {
            ("windows", "x86_64", "msvc") => Some(Self::WindowsZip),
            ("linux", "x86_64", "gnu") => Some(Self::LinuxTar),
            ("macos", "aarch64", _) => Some(Self::MacArm),
            ("macos", "x86_64", _) => Some(Self::MacIntel),
            _ => None,
        }
    }
    fn manual() -> Option<Self> {
        let abi = if cfg!(target_env = "gnu") {
            "gnu"
        } else if cfg!(target_env = "msvc") {
            "msvc"
        } else {
            ""
        };
        Self::native(std::env::consts::OS, std::env::consts::ARCH, abi)
    }
    fn suffix(self) -> &'static str {
        match self {
            Self::WindowsZip => "x86_64-pc-windows-msvc.zip",
            Self::LinuxTar => "x86_64-unknown-linux-gnu.tar.gz",
            Self::LinuxDeb => "x86_64-unknown-linux-gnu.deb",
            Self::MacArm => "aarch64-apple-darwin.tar.gz",
            Self::MacIntel => "x86_64-apple-darwin.tar.gz",
        }
    }
    fn filename(self, version: &str) -> String {
        format!("hopterm-v{version}-{}", self.suffix())
    }
    fn label(self) -> &'static str {
        match self {
            Self::WindowsZip => "Windows x64",
            Self::LinuxTar => "Linux x64 · portable",
            Self::LinuxDeb => "Linux x64 · Debian package",
            Self::MacArm => "macOS · Apple silicon",
            Self::MacIntel => "macOS · Intel",
        }
    }
    fn automatic(self) -> bool {
        self != Self::LinuxDeb
    }
}

// Never restore update consent from a remote workspace or an encrypted backup.
#[derive(Default, Serialize, Deserialize)]
struct Preferences {
    disabled: bool,
    last_check: Option<u64>,
    attempted: Option<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Preferences {
    fn load(path: &Path) -> io::Result<Self> {
        match path.symlink_metadata() {
            Ok(m) if m.is_file() && m.len() <= 4096 => {
                Ok(serde_json::from_slice(&fs::read(path)?)?)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    fn due_in(&self, time: u64) -> Duration {
        let wait = self
            .last_check
            .and_then(|last| time.checked_sub(last))
            .map(|elapsed| DAY.saturating_sub(elapsed))
            .unwrap_or(0);
        Duration::from_secs(wait.max(5))
    }
}

enum Event {
    Available(String, Vec<String>),
    Done(Result<Option<github::Package>, &'static str>),
}

struct Job {
    rx: mpsc::Receiver<Event>,
    stop: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(
    root: &Path,
    target: Option<Target>,
    events: &mpsc::Sender<Event>,
    stop: &AtomicBool,
) -> Result<Option<github::Package>, &'static str> {
    let agent = github::client();
    let release = github::latest(&agent)?;
    if let Some(version) = release.newer_than(VERSION)? {
        events
            .send(Event::Available(
                version.clone(),
                notes::entries(release.body.as_deref().unwrap_or_default()),
            ))
            .map_err(|_| "Update canceled.")?;
        if let Some(t) = target.filter(|t| t.automatic())
            && !stop.load(Ordering::Relaxed)
        {
            return github::download(&agent, release, version, t, root, stop).map(Some);
        }
    }
    Ok(None)
}

#[derive(Default)]
pub(crate) struct Controller {
    path: Option<PathBuf>,
    prefs: Preferences,
    next: Option<Instant>,
    target: Option<Target>,
    job: Option<Job>,
    checked: bool,
    available: Option<String>,
    notes: Vec<String>,
    ready: Option<github::Package>,
    error: Option<&'static str>,
    preference_error: Option<&'static str>,
}

impl Controller {
    pub fn open(root: Option<&Path>) -> Self {
        let Some(root) = root else {
            return Self::default();
        };
        let path = root.join("updates.json");
        let mut state = Self {
            path: Some(path.clone()),
            ..Default::default()
        };
        match Preferences::load(&path) {
            Ok(prefs) => state.prefs = prefs,
            Err(_) => {
                state.prefs.disabled = true;
                state.preference_error =
                    Some("Can’t read updates.json. Automatic updates are paused.");
            }
        }
        state
    }

    // Only start the timer for a real desktop session, never for a smoke fixture.
    pub fn start(&mut self) -> Option<String> {
        self.target = platform::target();
        self.next = Some(Instant::now() + self.prefs.due_in(now()));
        let expected = self.prefs.attempted.take()?;
        let _ = self.save();
        if expected == VERSION {
            Some(format!("Updated to HopTerm {VERSION}"))
        } else {
            self.error = Some(
                "The last installation didn’t finish. Check folder permissions or install manually.",
            );
            self.next = Some(Instant::now() + Duration::from_secs(DAY));
            Some("Update incomplete. See Help → Check for updates.".into())
        }
    }

    fn save(&mut self) -> bool {
        let ok = self
            .path
            .as_deref()
            .is_some_and(|p| self.prefs.save(p).is_ok());
        self.preference_error = (!ok).then_some(SAVE_ERROR);
        ok
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.job = None;
        self.ready = None;
        self.available = None;
        self.error = None;
        self.checked = false;
        self.prefs.last_check = None;
        self.prefs.disabled = !enabled;
        if !self.save() {
            self.prefs.disabled = true;
        }
        self.next = Some(Instant::now());
    }

    pub fn check_now(&mut self) {
        if self.job.is_some() || self.ready.is_some() {
            return;
        }
        let Some(dir) = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
        else {
            return;
        };
        self.error = None;
        self.available = None;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let target = self.target.filter(|_| !self.prefs.disabled);
        self.next = Some(Instant::now() + Duration::from_secs(DAY));
        let spawned = std::thread::Builder::new()
            .name("hopterm-update".into())
            .spawn(move || {
                let result = run(&dir, target, &tx, &cancel);
                let _ = tx.send(Event::Done(result));
            });
        if spawned.is_ok() {
            self.job = Some(Job { rx, stop });
        } else {
            self.error = Some("Couldn’t start the update check.");
        }
    }

    pub fn poll(&mut self) -> Option<String> {
        if !self.prefs.disabled && self.next.is_some_and(|t| t <= Instant::now()) {
            self.check_now();
        }
        let result = match self.job.as_ref()?.rx.try_recv() {
            Ok(Event::Available(version, notes)) => {
                self.notes = notes;
                self.available = Some(version);
                return None;
            }
            Ok(Event::Done(result)) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("The update check was interrupted."),
        };
        self.job = None;
        self.checked = true;
        self.next = Some(Instant::now() + Duration::from_secs(DAY));
        match result {
            Ok(Some(pkg)) if !self.prefs.disabled => {
                let notice = format!("HopTerm {} is ready to install when you quit.", pkg.version);
                self.ready = Some(pkg);
                return Some(notice);
            }
            Err(e) => {
                self.error = Some(e);
                self.next = Some(Instant::now() + Duration::from_secs(3600));
            }
            _ => {}
        }
        // Keep available updates discoverable on a quick relaunch. A staged
        // package is intentionally never trusted across processes.
        if self.error.is_none()
            && self.available.is_none()
            && self.preference_error.is_none()
            && !self.prefs.disabled
        {
            self.prefs.last_check = Some(now());
            self.save();
        }
        self.available
            .as_ref()
            .map(|v| format!("HopTerm {v} is available. See Help → Check for updates."))
    }

    pub fn install_on_exit(&mut self) {
        self.job = None;
        let Some(pkg) = self.ready.take() else {
            return;
        };
        if self.prefs.disabled
            || std::thread::panicking()
            || self.target != Some(pkg.target)
            || !pkg.target.automatic()
        {
            return;
        }
        // Leave a receipt even if replacement is interrupted. The next launch
        // judges success by its own compiled version, never by an external flag.
        self.prefs.attempted = Some(pkg.version.clone());
        self.prefs.last_check = None;
        if !self.save() {
            return;
        }
        if let Err(e) = pkg
            .checked_file()
            .and_then(|file| platform::apply(pkg.target, file, &pkg.version))
        {
            eprintln!("HopTerm update failed: {e}");
        }
    }

    pub fn badge(&self) -> Option<&'static str> {
        self.available.as_ref()?;
        Some(if self.ready.is_some() {
            "Update ready"
        } else if self.job.is_some() {
            "Downloading…"
        } else {
            "Update available"
        })
    }

    pub fn toggle(&mut self, ui: &mut egui::Ui) {
        let mut auto = !self.prefs.disabled;
        if check(ui, &mut auto, "Automatically update from GitHub")
            .on_hover_text("Check daily and install verified updates on quit. Turn off to cancel a pending update.")
            .changed() {
            self.set_enabled(auto);
        }
    }

    pub fn warning(&self, ui: &mut egui::Ui) {
        if let Some(e) = self.preference_error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
    }

    pub fn dialog(&mut self, ui: &mut egui::Ui) -> bool {
        ui.heading("Software updates");
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("HopTerm {VERSION}"));
            ui.weak(
                self.target
                    .or_else(Target::manual)
                    .map_or("Manual installation", Target::label),
            );
        });
        rule(ui);
        if let Some(version) = self.available.as_deref() {
            notes::show(ui, version, &self.notes);
            if self.ready.is_some() {
                ui.label("Verified and ready. Quit when you’re finished to install this update. Turn off automatic updates below to cancel.");
            } else if self.job.is_some() {
                ui.label("Downloading and verifying the update…");
            } else if self.target == Some(Target::LinuxDeb) {
                ui.label("Use your package manager to update this installation.");
                ui.hyperlink_to(
                    "Download .deb",
                    github::url(version, &Target::LinuxDeb.filename(version)),
                );
            } else if self.target.is_none() {
                ui.label("This installation needs a manual upgrade.");
                if let Some(target) = Target::manual() {
                    let name = target.filename(version);
                    ui.hyperlink_to(
                        format!("Download for {}", target.label()),
                        github::url(version, &name),
                    );
                }
            } else if self.prefs.disabled {
                ui.label("Automatic installation is off. Enable it below or download the release yourself.");
            }
        } else if self.job.is_some() {
            ui.label("Checking GitHub Releases…");
        } else if self.error.is_none() {
            ui.label(if self.checked {
                "You’re up to date."
            } else {
                "Check GitHub for a newer stable release."
            });
        }
        if let Some(e) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
        rule(ui);
        self.toggle(ui);
        self.warning(ui);
        ui.weak("Checks daily on this device. Compatible packages install on normal quit. Your sessions stay open until you close them.");
        rule(ui);
        ui.horizontal(|ui| {
            let busy = self.job.is_some() || self.ready.is_some();
            if ui
                .add_enabled_ui(!busy, |ui| action_button(ui, "Check now", Icon::Refresh))
                .inner
                .clicked()
            {
                self.check_now();
            }
            confirm(ui, "Done", Icon::Check).clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
        })
        .inner
    }
}

/// The Linux gateway fetches the package itself. Verify only its signed
/// manifest here, independently of the desktop OS and updater settings.
pub(crate) fn gateway_package_hash() -> Result<String, &'static str> {
    let agent = github::client();
    let release = github::pinned_release(&agent, GATEWAY_VERSION)?;
    github::signed_asset(
        &agent,
        &release,
        GATEWAY_VERSION,
        Target::LinuxDeb,
        &AtomicBool::new(false),
    )
    .map(|(_, digest)| digest)
}

/// Fetch only this build's companion tools, even if a newer release exists.
/// Signature verification covers the entire ZIP before extraction or UAC.
#[cfg(windows)]
pub(crate) fn windows_vpn_kit() -> Result<Vec<u8>, &'static str> {
    let agent = github::client();
    let release = github::pinned_release(&agent, VERSION)?;
    let dir = tempfile::tempdir().map_err(|_| "Cannot create a VPN download folder")?;
    let kit = github::download(
        &agent,
        release,
        VERSION.into(),
        Target::WindowsZip,
        dir.path(),
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    kit.verified_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gateway_installer_downloads_the_pinned_gateway_release() {
        let install = include_str!("../../hopterm-ssh/src/gateway/install.sh");
        let url = format!(
            "/releases/download/v{GATEWAY_VERSION}/{}",
            Target::LinuxDeb.filename(GATEWAY_VERSION)
        );
        assert_eq!(install.matches(&url).count(), 1);
    }

    #[test]
    fn matches_packaged_architecture_and_refuses_unsupported_combinations() {
        for (os, arch, abi, expected) in [
            ("windows", "x86_64", "msvc", Some(Target::WindowsZip)),
            ("linux", "x86_64", "gnu", Some(Target::LinuxTar)),
            ("macos", "x86_64", "", Some(Target::MacIntel)),
            ("macos", "aarch64", "", Some(Target::MacArm)),
            ("linux", "x86_64", "musl", None),
            ("linux", "aarch64", "gnu", None),
            ("windows", "aarch64", "msvc", None),
            ("windows", "x86_64", "gnu", None),
            ("macos", "x86", "", None),
            ("freebsd", "x86_64", "", None),
        ] {
            assert_eq!(Target::native(os, arch, abi), expected);
        }
        assert!(!Target::LinuxDeb.automatic());
        assert_eq!(
            Target::LinuxDeb.filename("1.2.0"),
            "hopterm-v1.2.0-x86_64-unknown-linux-gnu.deb"
        );
    }

    fn mock_job(state: &mut Controller) -> (mpsc::Sender<Event>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        state.job = Some(Job {
            rx,
            stop: stop.clone(),
        });
        (tx, stop)
    }

    #[test]
    fn opt_out_persists_cancels_work_and_never_joins_a_backup() {
        let d = tempfile::tempdir().unwrap();
        let mut state = Controller::open(Some(d.path()));
        assert!(!state.prefs.disabled);
        let (tx, stop) = mock_job(&mut state);
        tx.send(Event::Available("2.0.0".into(), vec!["New feature".into()]))
            .unwrap();
        state.poll();
        assert_eq!(state.badge(), Some("Downloading…"));
        assert_eq!(state.notes, ["New feature"]);
        state.set_enabled(false);
        assert!(stop.load(Ordering::Relaxed));
        assert!(tx.send(Event::Done(Ok(None))).is_err());
        assert_eq!(state.badge(), None);
        let mut state = Controller::open(Some(d.path()));
        state.next = Some(Instant::now());
        state.poll();
        assert!(state.prefs.disabled && state.job.is_none());
        let (tx, _) = mock_job(&mut state);
        tx.send(Event::Available("2.0.0".into(), vec![])).unwrap();
        tx.send(Event::Done(Ok(None))).unwrap();
        state.poll();
        assert!(state.poll().unwrap().contains("2.0.0"));
        assert_eq!(state.badge(), Some("Update available"));
        assert!(state.ready.is_none());
        state.set_enabled(true);
        assert!(!Controller::open(Some(d.path())).prefs.disabled);
        assert!(!d.path().join("workspace.json").exists());
    }

    #[test]
    fn failed_or_corrupt_settings_never_enable_updates() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("updates.json");
        fs::write(&path, "garbage").unwrap();
        let mut state = Controller::open(Some(d.path()));
        assert!(state.prefs.disabled && state.preference_error.is_some());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        state.set_enabled(true);
        assert!(state.prefs.disabled && state.preference_error.is_some());
    }

    #[test]
    fn checks_are_throttled_across_launches_and_retry_after_network_errors() {
        let d = tempfile::tempdir().unwrap();
        let mut state = Controller::open(Some(d.path()));
        assert_eq!(state.prefs.due_in(now()), Duration::from_secs(5));
        let (tx, _) = mock_job(&mut state);
        tx.send(Event::Done(Err("offline"))).unwrap();
        state.poll();
        assert!(state.prefs.last_check.is_none());
        assert!(state.next.unwrap() <= Instant::now() + Duration::from_secs(3600));
        let (tx, _) = mock_job(&mut state);
        state.error = None;
        tx.send(Event::Done(Ok(None))).unwrap();
        state.poll();
        let loaded = Controller::open(Some(d.path()));
        let last = loaded.prefs.last_check.unwrap();
        assert_eq!(
            loaded.prefs.due_in(last + 60),
            Duration::from_secs(DAY - 60)
        );
        assert_eq!(loaded.prefs.due_in(last - 60), Duration::from_secs(5));
        assert_eq!(loaded.prefs.due_in(last + DAY + 10), Duration::from_secs(5));
    }
}
