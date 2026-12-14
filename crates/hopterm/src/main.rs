#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod actions;
mod appearance;
mod backup;
mod chrome;
mod clients;
mod dialogs;
#[cfg(windows)]
mod explorer;
mod files;
#[cfg(windows)]
mod gdi;
mod host_menu;
mod import;
mod launch;
mod lean;
#[cfg(target_os = "linux")]
mod linux_drag;
mod metrics;
mod model;
mod panes;
mod productivity;
mod relay;
mod resume;
mod session;
mod smoke;
#[cfg(windows)]
mod software;
mod startup;
mod style;
mod sync;
mod transfer_view;
mod tunnels;
mod updates;
mod upload_prefs;
mod uploads;
mod vpn;
mod window;

use dialogs::{Dialog, Editor};
use egui::{Context, ViewportCommand};
use hopterm_ssh::{Auth, Command};
use hopterm_vault::{Event, Vault};
use model::*;
use session::{PendingPassword, Remember, State, Tab};
use std::time::{Duration, Instant, SystemTime};

const ICON: &[u8] = include_bytes!("../../../design/hopterm.png");
fn main() -> eframe::Result {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    #[cfg(windows)]
    if let Some(code) = startup::explorer_command(&args) {
        std::process::exit(code);
    }
    let smoke = smoke::Smoke::from_args();
    let startup = match startup::Startup::prepare(&args, smoke.as_ref()) {
        Ok(Some(s)) => s,
        Ok(None) => return Ok(()),
        Err(reason) => startup::fail(reason),
    };
    let icon = image::load_from_memory(ICON)
        .expect("embedded icon")
        .thumbnail(128, 128)
        .into_rgba8();
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280., 784.])
        .with_min_inner_size([860., 560.])
        .with_active(smoke.is_none())
        .with_drag_and_drop(smoke.is_none())
        .with_decorations(!cfg!(windows))
        .with_icon(egui::IconData {
            width: icon.width(),
            height: icon.height(),
            rgba: icon.into_raw(),
        });
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        ..Default::default()
    };
    #[cfg(windows)]
    return startup::windows::run(options, smoke, startup);
    #[cfg(not(windows))]
    eframe::run_native(
        "HopTerm",
        options,
        Box::new(move |cc| {
            let choice = std::env::var_os("HOPTERM_LEAN_UI");
            lean::enable(lean::decide(choice.as_deref(), "", false));
            Ok(Box::new(App::new(&cc.egui_ctx, smoke, startup)))
        }),
    )
}

struct App {
    /// Kept so the native frame clear can match the installed terminal colors.
    ctx: Context,
    store: Option<Store>,
    listener: Option<startup::Listener>,
    recovery: resume::Recovery,
    #[cfg(windows)]
    explorer_status: Option<Result<bool>>,
    journal: Option<uploads::Journal>,
    upload_prefs: upload_prefs::UploadPrefs,
    /// Uploads as (tab, job) waiting for Replace or Skip.
    conflicts: Vec<(u64, u64)>,
    work: Workspace,
    productivity: productivity::Tools,
    stacked: bool,
    grid: Option<[usize; 4]>,
    updates: updates::Controller,
    appearance: appearance::Appearance,
    sync: sync::Controller,
    vault: Option<Vault>,
    unlocked: bool,
    last_activity: Instant,
    last_frame: SystemTime,
    tabs: Vec<Tab>,
    active: usize,
    split: Option<usize>,
    other_first: bool,
    serial: u64,
    files: bool,
    files_focus: bool,
    sidebar: bool,
    sidebar_width: Option<f32>,
    collapsed: bool,
    scroll_tab: bool,
    filter: String,
    selected_host: Option<uuid::Uuid>,
    dialog: Option<Dialog>,
    notice: Option<(String, Instant)>,
    fatal: Option<String>,
    smoke: Option<smoke::Smoke>,
    quit: bool,
    logo: egui::TextureHandle,
    #[cfg(target_os = "linux")]
    linux: linux_drag::Desktop,
}
impl App {
    fn new(ctx: &Context, smoke: Option<smoke::Smoke>, startup: startup::Startup) -> Self {
        let startup::Startup {
            config,
            workspace,
            cwd,
        } = startup;
        let mut app = Self::from_workspace(ctx, config.clone(), workspace);
        if app.fatal.is_none() {
            if let Some(mut probe) = smoke {
                probe.start(&mut app, ctx);
                app.smoke = Some(probe);
            } else {
                if let Some(message) = app.updates.start() {
                    app.tell(message);
                }
                app.listener = config.and_then(|d| startup::Listener::new(d, ctx.clone()));
                app.offer_layout(ctx, cwd);
            }
        }
        app
    }
    fn offer_recovery(&mut self) {
        if !self.interrupted().is_empty() {
            self.dialog = Some(Dialog::Recover(None));
        }
    }
    #[cfg(test)]
    fn open(ctx: &Context, dir: Option<std::path::PathBuf>) -> Self {
        let data = dir.as_deref().and_then(|path| Store::open(path).ok());
        Self::from_workspace(ctx, dir, data)
    }
    fn from_workspace(
        ctx: &Context,
        dir: Option<std::path::PathBuf>,
        workspace: Option<(Store, Workspace)>,
    ) -> Self {
        let (store, work, fatal) = match workspace {
            Some((store, settings)) => (Some(store), settings, None),
            None => (
                None, Workspace::default(),
                Some("Cannot open the workspace. Close any older HopTerm window first, then check permissions and workspace.json. No files were replaced.".into()),
            ),
        };
        let vault = work
            .header
            .as_ref()
            .and_then(|x| Vault::from_header(x).ok());
        let fatal = if work.header.is_some() && vault.is_none() {
            Some(
                "The vault header is damaged. Restore the workspace from a known good copy.".into(),
            )
        } else {
            fatal
        };
        style::install_fonts(ctx);
        let mut notice = None;
        let journal = dir.as_deref().filter(|_| fatal.is_none()).and_then(|d| {
            match uploads::Journal::open(d) {
                Ok(journal) => Some(journal),
                Err(reason) => {
                    notice = Some((reason.to_owned(), Instant::now()));
                    None
                }
            }
        });
        let appearance = appearance::Appearance::open(
            dir.as_deref().filter(|_| fatal.is_none()),
            work.settings.theme,
        );
        style::apply(ctx, appearance.look);
        let logo = image::load_from_memory(ICON)
            .unwrap()
            .thumbnail(64, 64)
            .into_rgba8();
        let logo = ctx.load_texture(
            "HopTerm",
            egui::ColorImage::from_rgba_unmultiplied(
                [logo.width() as usize, logo.height() as usize],
                &logo,
            ),
            egui::TextureOptions::LINEAR,
        );
        Self {
            ctx: ctx.clone(),
            productivity: productivity::Tools::open(dir.as_deref().filter(|_| fatal.is_none())),
            stacked: false,
            grid: None,
            appearance,
            updates: updates::Controller::open(dir.as_deref().filter(|_| fatal.is_none())),
            sync: sync::Controller::open(dir.as_deref().filter(|_| fatal.is_none())),
            store,
            listener: None,
            recovery: resume::Recovery::open(dir.as_deref().filter(|_| fatal.is_none())),
            #[cfg(windows)]
            explorer_status: None,
            journal,
            upload_prefs: upload_prefs::UploadPrefs::open(
                dir.as_deref().filter(|_| fatal.is_none()),
            ),
            conflicts: Vec::new(),
            work,
            vault,
            unlocked: false,
            last_activity: Instant::now(),
            last_frame: SystemTime::now(),
            tabs: Vec::new(),
            active: 0,
            split: None,
            other_first: false,
            serial: 0,
            files: false,
            files_focus: false,
            sidebar: true,
            sidebar_width: None,
            collapsed: false,
            scroll_tab: true,
            filter: String::new(),
            selected_host: None,
            dialog: None,
            notice,
            fatal,
            smoke: None,
            quit: false,
            logo,
            #[cfg(target_os = "linux")]
            linux: Default::default(),
        }
    }
    fn persist(&self) -> Result<()> {
        self.store
            .as_ref()
            .ok_or("Workspace unavailable")?
            .save(&self.work)
            .map_err(|_| "Could not save the change. Check free space and workspace permissions.")
    }
    fn save_settings(&mut self, ctx: &Context, previous: Settings) {
        if let Err(e) = self.persist() {
            self.work.settings = previous;
            self.tell(e);
        }
        self.restyle(ctx);
    }
    fn tell(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }
    fn attach_journal(&self, tab: &mut Tab) {
        tab.journal = self.journal.clone();
        tab.recover_uploads = tab.journal.is_some();
        tab.recover_downloads = tab.journal.is_some() && !self.work.disable_download_recovery;
    }
    fn add(&mut self, mut tab: Tab) {
        self.attach_journal(&mut tab);
        self.serial = self.serial.max(tab.id);
        self.tabs.push(tab);
        self.select(self.tabs.len() - 1);
    }
    fn local(&mut self, ctx: &Context) {
        self.local_at(ctx, None);
    }
    fn local_at(&mut self, ctx: &Context, cwd: Option<std::path::PathBuf>) -> bool {
        let tab = Tab::local(self.serial + 1, ctx, cwd);
        let started = tab.state == State::Live;
        self.add(tab);
        started
    }
    fn poll_launches(&mut self, ctx: &Context) {
        if self.quit {
            return;
        }
        let Some(listener) = self.listener.take() else {
            return;
        };
        if listener.ready() {
            launch::poll(&listener.dir, |target| {
                if self.dialog.is_some() {
                    return false;
                }
                let opened = self.local_at(ctx, Some(target.to_owned()));
                ctx.memory_mut(|m| m.stop_text_input());
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.request_repaint();
                opened
            });
        }
        self.listener = Some(listener);
    }
    fn select(&mut self, i: usize) {
        if self.tabs.is_empty() {
            return;
        }
        self.tabs[self.active].files.invalidate();
        self.focus_slot(i);
        if self.split == Some(i) {
            self.split = Some(self.active);
            self.other_first = !self.other_first;
        }
        self.active = i;
        self.scroll_tab = true;
        self.files_focus = self.tabs[i].files_only;
        self.files = self.tabs[i].profile.is_some() && !self.tabs[i].files_only;
        self.tabs[i].terminal.request_focus();
    }
    fn toggle_split(&mut self, ctx: &Context) {
        self.stacked = false;
        if self.grid.take().is_none() && self.split.take().is_none() {
            if self.tabs.len() < 2 {
                self.local(ctx);
            }
            self.split = Some(if self.active == 0 { 1 } else { self.active - 1 });
            self.other_first = self.split.is_some_and(|i| i < self.active);
        }
        self.files_focus = false;
        self.tabs[self.active].terminal.request_focus();
    }
    fn close_tab(&mut self, i: usize, ctx: &Context) {
        self.tabs[i].checkpoint();
        let grid_next = self.remove_slot(i);
        let target = if i == self.active {
            self.split.or(grid_next).unwrap_or(i)
        } else {
            self.active
        };
        if self.split == Some(i) || self.active == i {
            self.split = None;
            self.stacked = false;
        }
        self.split = self.split.map(|s| if s > i { s - 1 } else { s });
        self.tabs.remove(i);
        self.active = 0;
        if self.tabs.is_empty() {
            self.local(ctx)
        } else {
            self.select(if target > i {
                target - 1
            } else {
                target.min(self.tabs.len() - 1)
            })
        }
    }
    fn request_close(&mut self, i: usize, ctx: &Context) {
        if self.tabs[i].state == State::Closed && self.tabs[i].shell_id.is_none() {
            self.close_tab(i, ctx)
        } else {
            self.dialog = Some(Dialog::Close(i));
        }
    }
    fn lock(&mut self) {
        if let Some(v) = &mut self.vault {
            v.lock();
        }
        self.unlocked = false;
    }
    fn set_vault_lock(&mut self, policy: VaultLock) -> Result<()> {
        let previous = self.work.vault_lock();
        self.work.set_vault_lock(policy);
        if let Err(e) = self.persist() {
            self.work.set_vault_lock(previous);
            return Err(e);
        }
        if let Some(v) = self.vault.as_mut() {
            v.set_idle_lock(policy != VaultLock::Session);
            self.unlocked = v.is_unlocked();
        }
        self.last_activity = Instant::now();
        Ok(())
    }

    fn save_profile(&mut self, profile: Profile) -> Result<()> {
        let store = self.store.as_ref().ok_or("Workspace unavailable")?;
        let id = profile.id;
        if let Some(warning) = store.save_profile(&mut self.work, profile)? {
            self.tell(warning);
        }
        // Refresh only the visible alias after a successful commit. A tab
        // can outlive an edit to its address or a change in credentials.
        if let Some(saved) = self.work.hosts.iter().find(|p| p.id == id) {
            for tab in &mut self.tabs {
                if let Some(current) = tab.profile.as_mut().filter(|p| p.same_route(saved)) {
                    current.address.name.clone_from(&saved.address.name);
                    tab.name = if tab.files_only {
                        format!("SFTP · {}", saved.address.name)
                    } else {
                        saved.address.name.clone()
                    };
                }
            }
        }
        Ok(())
    }
    fn open_profile(&mut self, profile: Profile) {
        self.connect_or_unlock(Editor::new(profile))
    }
    fn connect_or_unlock(&mut self, mut edit: Editor) {
        if edit.requires_vault() && !self.unlocked && self.vault.is_some() {
            self.dialog = Some(Dialog::Master(dialogs::Master::for_connect(Box::new(edit))));
            return;
        }
        if let Err(e) = self.connect(&mut edit) {
            edit.message = e.to_string();
            self.dialog = Some(Dialog::Editor(Box::new(edit)));
        }
    }
    fn reopen_session(&mut self, mut original: Profile, reconnect: Option<u64>, files_only: bool) {
        let saved = self
            .work
            .hosts
            .iter()
            .find(|h| h.id == original.id && h.address.target() == original.address.target());
        let mut editor = if let Some(p) = saved {
            Editor::new(p.clone())
        } else {
            // The open tab can outlive an edit or removal. Never save its
            // cached identity over another endpoint or reuse a retired login.
            original.id = uuid::Uuid::new_v4();
            original.credential = None;
            let mut edit = Editor::new(original);
            edit.save = false;
            edit
        };
        editor.reconnect = reconnect;
        editor.files_only = files_only;
        if editor.save {
            self.connect_or_unlock(editor);
        } else {
            self.dialog = Some(Dialog::Editor(Box::new(editor)));
        }
    }
    fn reconnect(&mut self, index: usize, ctx: &Context) {
        if self.tabs[index].state != State::Closed {
            return;
        }
        let Some(p) = self.tabs[index].profile.clone() else {
            self.serial += 1;
            self.tabs[index] = if let Some(program) = self.tabs[index].program.clone() {
                Tab::client(self.serial, ctx, program)
            } else {
                Tab::local(self.serial, ctx, self.tabs[index].start_folder.clone())
            };
            self.select(index);
            return;
        };
        self.reopen_session(p, Some(self.tabs[index].id), self.tabs[index].files_only);
    }
    fn connect(&mut self, e: &mut Editor) -> Result<()> {
        e.check_login(&self.work)?;
        let mut p = e.profile.clone();
        p.address.normalize()?;
        let gateway = e.gateway(&self.tabs, &self.work)?;
        let a = &p.address;
        let key = self.work.trust.get(&a.endpoint()).cloned();
        let prior = self
            .tabs
            .iter()
            .find(|t| e.reconnect == Some(t.id) && t.state == State::Closed);
        let folder = prior
            .filter(|t| t.title() == a.target() && key.is_some() && t.key == key)
            .and_then(Tab::pinned_folder);
        let shell =
            if let Some((tab, token)) = prior.and_then(|t| t.shell_id.map(|token| (t, token))) {
                if !e.save
                    || tab.title() != a.target()
                    || key.is_none()
                    || tab.key != key
                    || !self
                        .work
                        .hosts
                        .iter()
                        .any(|saved| saved.id == p.id && saved.address.target() == a.target())
                {
                    return Err("Saved host or trusted key changed. Open a new session instead.");
                }
                Some(hopterm_ssh::PersistentShell::Attach(token))
            } else if e.keep_shell {
                if !e.save {
                    return Err("Save the connection profile to keep a remote shell.");
                }
                if self.tabs.len() >= 32 {
                    return Err("Close a tab before adding a persistent shell.");
                }
                self.recovery.can_start()?;
                Some(hopterm_ssh::PersistentShell::Create(uuid::Uuid::new_v4()))
            } else {
                None
            };
        if e.files_only && shell.is_some() {
            return Err("An SFTP-only tab cannot attach to a shell.");
        }
        let mut pending = None;
        let auth = match a.method {
            Method::Agent => Auth::Agent,
            Method::Interactive => Auth::Interactive,
            Method::Key => {
                if !p.key.is_file() {
                    return Err("Choose the local private key for this profile.");
                }
                Auth::KeyFile {
                    path: p.key.clone(),
                    passphrase: (!e.pass.is_empty()).then(|| e.pass.to_string()),
                }
            }
            Method::Password => {
                if e.pass.is_empty() {
                    let c = p
                        .credential
                        .as_ref()
                        .filter(|_| e.unchanged())
                        .ok_or("Enter your SSH password.")?;
                    if key.as_ref().is_some_and(|k| k != &c.fingerprint) {
                        return Err("Saved password belongs to a different server key.");
                    }
                    Auth::Password(c.read(a, &mut self.vault)?.to_string())
                } else {
                    if e.save && e.remember == Remember::Vault && !self.unlocked {
                        return Err("Unlock or create the master key first.");
                    }
                    if e.remember != Remember::Never && e.save {
                        pending = Some(PendingPassword {
                            value: e.pass.clone(),
                            save: e.remember,
                            previous: None,
                        });
                    }
                    p.credential = None;
                    Auth::Password(e.pass.to_string())
                }
            }
        };
        if a.method != Method::Password {
            p.credential = None
        }
        if a.method != Method::Key {
            p.key.clear();
        }
        if e.save {
            // Keep a working saved login until a replacement has authenticated.
            let mut updated = p.clone();
            if e.unchanged() && p.address.method == Method::Password {
                updated.credential = e.profile.credential.clone();
            }
            if let Some(secret) = &mut pending {
                secret.previous = updated.credential.as_ref().map(|c| c.id);
            }
            self.save_profile(updated)?;
        }
        if let (Some(hopterm_ssh::PersistentShell::Create(token)), Some(fingerprint)) =
            (shell, key.as_ref())
        {
            self.reserve_shell(&p, fingerprint, token)?;
        }
        let mut fresh = Tab::ssh_via(
            self.serial + 1,
            p,
            key,
            auth,
            pending,
            shell,
            (gateway, e.files_only),
        );
        fresh.restore_folder = folder;
        fresh.show_recovery = e.show_recovery;
        if let Some(i) = self.tabs.iter().position(|old| {
            e.reconnect == Some(old.id)
                && old.state == State::Closed
                && old.title() == fresh.title()
                && (old.files.jobs.is_empty() || old.key.is_some() && old.key == fresh.key)
        }) {
            // Only the same verified endpoint can retry the old transfer queue.
            // A new terminal and session id invalidate all old input and gestures.
            fresh.files.recover(&mut self.tabs[i].files);
            self.attach_journal(&mut fresh);
            fresh.recover_uploads &= self.tabs[i].recover_uploads;
            self.serial = fresh.id;
            self.tabs[i] = fresh;
            self.select(i);
        } else {
            self.add(fresh);
        }
        Ok(())
    }
    fn authenticate(&mut self, i: usize, accept: bool) {
        let Some((_, fingerprint)) = self.tabs[i].challenge.take() else {
            return;
        };
        let p = self.tabs[i].profile.as_ref().unwrap();
        let endpoint = p.address.endpoint();
        let mut allowed = accept
            && decode(&fingerprint).is_ok()
            && p.credential
                .as_ref()
                .is_none_or(|c| c.fingerprint == fingerprint)
            && self
                .work
                .trust
                .get(&endpoint)
                .is_none_or(|stored| stored == &fingerprint);
        if allowed {
            if !self.work.trust.contains_key(&endpoint) {
                self.work
                    .trust
                    .insert(endpoint.clone(), fingerprint.clone());
                if self.persist().is_err() {
                    self.work.trust.remove(&endpoint);
                    self.tell("Host key could not be saved. Authentication cancelled.");
                    allowed = false;
                }
            }
            if allowed {
                self.tabs[i].key = Some(fingerprint);
                if self.tabs[i].shell_id.is_some()
                    && let Err(reason) = self.enable_layout()
                {
                    self.tabs[i].key = None;
                    self.tell(reason);
                    allowed = false;
                }
            }
        } else if accept {
            self.tell("Server key differs from saved identity. Authentication refused.")
        }
        self.tabs[i].state = State::Connecting;
        self.tabs[i].send(Command::Trust(allowed));
    }
    fn authenticated(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        t.connected_now = false;
        if i == self.active {
            t.terminal.request_focus();
        }
        let (Some(mut p), Some(key), Some(secret)) =
            (t.profile.clone(), t.key.clone(), t.pending.take())
        else {
            return;
        };
        let Some(existing) = self.work.hosts.iter().find(|o| o.id == p.id) else {
            return;
        };
        if existing.address.target() != p.address.target()
            || existing.address.method != Method::Password
            || existing.credential.as_ref().map(|c| c.id) != secret.previous
            || self.work.trust.get(&p.address.endpoint()) != Some(&key)
        {
            self.tell("Connected. The saved login or host identity changed, so the password was not saved.");
            return;
        }
        p = existing.clone();
        let vault = if secret.save == Remember::Vault {
            if !self.unlocked || self.vault.is_none() {
                self.tell(
                    "Connected, but the master key was locked before the password could be saved.",
                );
                return;
            }
            self.vault.as_mut()
        } else {
            None
        };
        match Credential::store(&p.address, key, &secret.value, vault) {
            Ok(c) => {
                p.credential = Some(c);
                let previous_notice = self.notice.as_ref().map(|(_, when)| *when);
                match self.save_profile(p.clone()) {
                    Ok(()) => {
                        let location = if secret.save == Remember::Vault {
                            "vault"
                        } else {
                            "system keychain"
                        };
                        self.tabs[i].profile = Some(p);
                        if self.notice.as_ref().map(|(_, when)| *when) == previous_notice {
                            self.tell(format!("Login saved to the {location}"));
                        }
                    }
                    Err(e) => self.tell(e),
                }
            }
            Err(e) => self.tell(e),
        }
    }
    /// Check *before* applying a completed unlock or handling any queued input.
    /// Instant can pause during sleep. A large or backwards wall-clock jump
    /// between frames is a conservative fallback on all three desktops.
    fn guard_secrets(&mut self, focused: bool, input: bool, now: SystemTime) {
        let previous = std::mem::replace(&mut self.last_frame, now);
        let interrupted = now
            .duration_since(previous)
            .map_or(true, |d| d >= Duration::from_secs(15));
        let idle = self.last_activity.elapsed() >= hopterm_vault::IDLE_LIMIT;
        if !focused || interrupted || idle {
            let policy = self.work.vault_lock();
            if policy == VaultLock::Switch || (policy == VaultLock::Idle && (interrupted || idle)) {
                self.lock();
            }
            match &mut self.dialog {
                Some(Dialog::SignIn(login)) => login.clear(),
                Some(Dialog::Generate(form)) => form.clear(),
                Some(Dialog::Master(master)) => master.cancel_unlock(),
                Some(Dialog::NoMaster(form)) => form.clear(idle || interrupted),
                Some(Dialog::Editor(editor)) if idle || interrupted => {
                    editor.pass = Secret::default()
                }
                Some(Dialog::Backup(_) | Dialog::Sync(_)) if idle || interrupted => {
                    self.dialog = None;
                    self.tell("Closed inactive backup. Check history for any pending upload.");
                }
                _ => {}
            }
        }
        if focused && input {
            self.last_activity = Instant::now();
            if self.unlocked
                && let Some(v) = &mut self.vault
            {
                v.on_event(Event::UserActivity);
                self.unlocked = v.is_unlocked();
            }
        }
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some(message) = self.updates.poll() {
            self.tell(message);
        }
        let (focused, input) = ctx.input(|i| {
            (
                i.focused
                    && !i
                        .events
                        .iter()
                        .any(|e| matches!(e, egui::Event::WindowFocused(false))),
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key { pressed: true, .. }
                            | egui::Event::PointerButton { pressed: true, .. }
                            | egui::Event::Text(_)
                    )
                }),
            )
        });
        self.guard_secrets(focused, input, SystemTime::now());
        if let Some(store) = self.store.as_ref() {
            self.sync.poll(store, &self.work, &mut self.vault);
        }

        for i in 0..self.tabs.len() {
            let t = &mut self.tabs[i];
            t.poll(ctx);

            let authenticated = t.connected_now;
            for id in std::mem::take(&mut t.files.refresh_targets) {
                if let Some(target) = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == id && t.state == State::Live)
                {
                    target.refresh();
                }
            }
            if authenticated {
                self.authenticated(i);
                self.resume_uploads(i);
            }
        }
        self.collect_conflicts();
        if self.dialog.is_none()
            && let Some(i) = self.tabs.iter().position(|t| t.challenge.is_some())
        {
            self.dialog = Some(Dialog::Trust(i));
        }
        self.prompt_for_login();
        if self.dialog.is_none() && !self.tabs.is_empty() {
            let t = &mut self.tabs[self.active];
            if t.state == State::Live
                && std::mem::take(&mut t.show_recovery)
                && !self.interrupted().is_empty()
            {
                self.dialog = Some(Dialog::Recover(None));
            }
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed().as_secs() > 7)
        {
            self.notice = None;
        }
        // Remote sessions redraw only on input or real work while a dialog is idle.
        ctx.request_repaint_after(Duration::from_millis(
            if self.dialog.is_some() && !lean::active() {
                100
            } else {
                400
            },
        ));
    }
}
impl eframe::App for App {
    // A native clear replaces multiple textured, blended, window-sized quads.
    // Pane margins and unstyled terminal cells can use the cleared pixels.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        hopterm_terminal::Scheme::current(&self.ctx, visuals.dark_mode)
            .background_color()
            .to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.smoke.is_none() && self.fatal.is_none() {
            self.updates.install_on_exit();
        }
    }
    fn raw_input_hook(&mut self, _ctx: &Context, input: &mut egui::RawInput) {
        if self.smoke.is_some() {
            smoke::isolate_input(input);
        } else {
            #[cfg(target_os = "linux")]
            self.linux.input(_ctx, input);
        }
    }
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        #[cfg(target_os = "linux")]
        if self.smoke.is_none()
            && let Some(msg) = self.linux.update(ctx, frame)
        {
            self.tell(msg);
        }
        self.draw(ctx, frame);
    }
}

impl App {
    fn draw(&mut self, ctx: &Context, frame: &impl raw_window_handle::HasWindowHandle) {
        if let Some(reason) = self.fatal.clone() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.heading("HopTerm");
                ui.label(reason);
                if ui.add(hopterm_ui::Button::new("Close window")).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            });
            return;
        }
        self.poll(ctx);
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quit
            && self.smoke.is_none()
            && (self
                .tabs
                .iter()
                .any(|t| t.profile.is_some() && t.state != State::Closed)
                || self.dialog.is_some()
                || self.sync.pending())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.dialog.is_none() {
                self.dialog = Some(Dialog::Quit);
            }
        }
        // File managers may advertise a text version of a native file offer.
        // Never paste that local pathname into a terminal.
        if self.dialog.is_none()
            && !self.files_focus
            && self.tabs[self.active].terminal.has_focus()
            && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))))
            && arboard::Clipboard::new()
                .and_then(|mut cb| cb.get().file_list())
                .is_ok_and(|p| !p.is_empty())
        {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_))));
            self.tell("Files on clipboard. Click the server file list, then paste.");
        }
        // A restored backup or sync can replace the theme behind Settings.
        if self.appearance.look.theme().legacy != self.work.settings.theme {
            self.restyle(ctx);
        }
        self.window(ctx, frame);
        self.sync_terminal_tools(ctx);
        self.dialogs(ctx);
        // Dispatch all input to the tab it was intended for before an
        // external launch can change focus to a new local shell.
        if !ctx.input(|i| i.viewport().close_requested()) {
            self.poll_launches(ctx);
        }
        self.sync_monitoring(ctx);
        self.remember_layout(
            ctx,
            self.quit || ctx.input(|i| i.viewport().close_requested()),
        );
        if let Some((message, _)) = &self.notice {
            egui::Area::new(egui::Id::new("notice"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::RIGHT_BOTTOM, [-14., -38.])
                .show(ctx, |ui| {
                    ui.set_max_width(440.);
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(message);
                    });
                });
        }
        if let Some(mut smoke) = self.smoke.take() {
            smoke.update(self, ctx);
            self.smoke = Some(smoke);
        }
    }
}

#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod ui_tests;
