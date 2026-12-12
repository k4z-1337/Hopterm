#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod actions;
mod backup;
mod chrome;
mod dialogs;
mod files;
#[cfg(target_os = "linux")]
mod linux_drag;
mod metrics;
mod model;
mod session;
mod smoke;
mod style;
mod window;

use dialogs::{Dialog, Editor};
use egui::{Context, ViewportCommand};
use hopterm_ssh::{Auth, Command};
use hopterm_vault::{Event, Vault};
use model::*;
use session::{PendingPassword, Remember, State, Tab};
use std::time::{Duration, Instant};

const ICON: &[u8] = include_bytes!("../../../design/hopterm.png");
fn main() -> eframe::Result {
    let icon = image::load_from_memory(ICON)
        .expect("embedded icon")
        .thumbnail(128, 128)
        .into_rgba8();
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280., 784.])
        .with_min_inner_size([860., 560.])
        .with_drag_and_drop(true)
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
    eframe::run_native(
        "HopTerm",
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
    )
}

struct App {
    store: Option<Store>,
    work: Workspace,
    vault: Option<Vault>,
    unlocked: bool,
    last_activity: Instant,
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
    fn new(ctx: &Context) -> Self {
        let smoke = smoke::Smoke::from_args();
        let dir = smoke.as_ref().map(|s| s.path().to_owned()).or_else(|| {
            directories::ProjectDirs::from("org", "HopTerm", "HopTerm")
                .map(|d| d.config_dir().to_owned())
        });
        let mut app = Self::open(ctx, dir);
        if app.fatal.is_none() {
            if let Some(mut probe) = smoke {
                probe.start(&mut app, ctx);
                app.smoke = Some(probe);
            } else {
                app.local(ctx);
            }
        }
        app
    }
    fn open(ctx: &Context, dir: Option<std::path::PathBuf>) -> Self {
        let (store,work,fatal)=match dir.and_then(|dir|Store::open(&dir).ok()){
            Some((store,settings))=>(Some(store),settings,None),
            None=>(None,Workspace::default(),Some(
                "Cannot open the workspace. Close any older HopTerm window first, then check permissions and workspace.json. No files were replaced.".into()
            )),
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
        style::style(ctx, work.settings.theme);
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
            store,
            work,
            vault,
            unlocked: false,
            last_activity: Instant::now(),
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
            dialog: None,
            notice: None,
            fatal,
            smoke: None,
            quit: false,
            logo,
            #[cfg(target_os = "linux")]
            linux: Default::default(),
        }
    }
    fn save(&mut self) -> bool {
        if self
            .store
            .as_ref()
            .is_some_and(|store| store.save(&self.work).is_ok())
        {
            true
        } else {
            self.fatal=Some("Unable to save workspace.json. The previous copy has been preserved. Free space or restore write access and retry.".into());
            false
        }
    }
    fn tell(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }
    fn add(&mut self, tab: Tab) {
        self.serial = self.serial.max(tab.id);
        self.tabs.push(tab);
        self.select(self.tabs.len() - 1);
    }
    fn local(&mut self, ctx: &Context) {
        self.add(Tab::local(self.serial + 1, ctx));
    }
    fn select(&mut self, i: usize) {
        if self.tabs.is_empty() {
            return;
        }
        self.tabs[self.active].files.invalidate();
        if self.split == Some(i) {
            self.split = Some(self.active);
            self.other_first = !self.other_first;
        }
        self.active = i;
        self.scroll_tab = true;
        self.files_focus = false;
        self.files = self.tabs[i].profile.is_some();
        self.tabs[i].terminal.request_focus();
    }
    fn toggle_split(&mut self, ctx: &Context) {
        if self.split.take().is_none() {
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
        let target = if i == self.active {
            self.split.unwrap_or(i)
        } else {
            self.active
        };
        if self.split == Some(i) || self.active == i {
            self.split = None;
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
        if self.tabs[i].state == State::Closed {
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
    fn save_profile(&mut self, profile: Profile) {
        let old = if let Some(p) = self.work.hosts.iter_mut().find(|h| h.id == profile.id) {
            Some(std::mem::replace(p, profile))
        } else {
            self.work.hosts.push(profile);
            None
        };
        if self.save()
            && let Some(old) = old
            && let Some(c) = old.credential
            && !self
                .work
                .hosts
                .iter()
                .any(|h| h.credential.as_ref().is_some_and(|s| s.id == c.id))
            && let Err(reason) = c.delete(&old.address)
        {
            self.tell(reason)
        }
    }
    fn open_profile(&mut self, profile: Profile) {
        let mut edit = Editor::new(profile);
        if let Err(e) = self.connect(&mut edit) {
            edit.message = e.to_string();
            self.dialog = Some(Dialog::Editor(Box::new(edit)));
        }
    }
    fn reconnect(&mut self, index: usize, ctx: &Context) {
        if self.tabs[index].state != State::Closed {
            return;
        }
        let Some(p) = self.tabs[index].profile.clone() else {
            self.serial += 1;
            self.tabs[index] = Tab::local(self.serial, ctx);
            self.select(index);
            return;
        };
        let saved = self
            .work
            .hosts
            .iter()
            .find(|h| h.id == p.id && h.address.target() == p.address.target())
            .cloned();
        let persist = saved.is_some();
        let mut editor = Editor::new(saved.unwrap_or(p));
        editor.save = persist;
        editor.reconnect = Some(self.tabs[index].id);
        if let Err(msg) = self.connect(&mut editor) {
            editor.message = msg.into();
            self.dialog = Some(Dialog::Editor(Box::new(editor)));
        }
    }
    fn connect(&mut self, e: &mut Editor) -> Result<()> {
        let mut p = e.profile.clone();
        p.address.normalize()?;
        let a = &p.address;
        let key = self.work.trust.get(&a.endpoint()).cloned();
        let mut pending = None;
        let auth = match a.method {
            Method::Agent => Auth::Agent,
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
                    if e.remember == Remember::Vault && !self.unlocked {
                        return Err("Unlock or create the master key first.");
                    }
                    if e.remember != Remember::Never && e.save {
                        pending = Some(PendingPassword {
                            value: e.pass.clone(),
                            save: e.remember,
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
            self.save_profile(updated);
        }
        let mut fresh = Tab::ssh(self.serial + 1, p, key, auth, pending);
        if let Some(i) = self.tabs.iter().position(|old| {
            e.reconnect == Some(old.id)
                && old.state == State::Closed
                && old.title() == fresh.title()
                && (old.files.jobs.is_empty() || old.key.is_some() && old.key == fresh.key)
        }) {
            // Only the same verified endpoint can retry the old transfer queue.
            // A new terminal and session id invalidate all old input and gestures.
            fresh.files.recover(&mut self.tabs[i].files);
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
        let allowed = accept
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
            self.work.trust.insert(endpoint, fingerprint.clone());
            self.tabs[i].key = Some(fingerprint);
            self.save();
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
        {
            return;
        }
        p = existing.clone();
        let vault = if secret.save == Remember::Vault {
            if !self.unlocked {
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
                t.profile = Some(p.clone());
                self.save_profile(p);
            }
            Err(e) => self.tell(e),
        }
    }
    fn poll(&mut self, ctx: &Context) {
        if self.unlocked {
            let (focused, input) = ctx.input(|i| {
                (
                    i.focused,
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
            if !focused || self.last_activity.elapsed() >= hopterm_vault::IDLE_LIMIT {
                self.lock()
            } else if input {
                self.last_activity = Instant::now();
                if let Some(v) = &mut self.vault {
                    v.on_event(Event::UserActivity)
                }
            }
        }

        for i in 0..self.tabs.len() {
            let t = &mut self.tabs[i];
            t.poll(ctx);

            if t.connected_now {
                self.authenticated(i);
            }
        }
        if self.dialog.is_none()
            && let Some(i) = self.tabs.iter().position(|t| t.challenge.is_some())
        {
            self.dialog = Some(Dialog::Trust(i));
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed().as_secs() > 7)
        {
            self.notice = None;
        }
        ctx.request_repaint_after(Duration::from_millis(if self.dialog.is_some() {
            100
        } else {
            400
        }));
    }
}
impl eframe::App for App {
    #[cfg(target_os = "linux")]
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        self.linux.input(ctx, input);
    }
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if let Some(reason) = self.fatal.clone() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.heading("HopTerm");
                ui.label(reason);
                if ui.button("Close window").clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                if self.store.is_some() && ui.button("Retry save").clicked() && self.save() {
                    self.fatal = None;
                }
            });
            return;
        }
        #[cfg(target_os = "linux")]
        if let Some(msg) = self.linux.update(ctx, frame) {
            self.tell(msg);
        }
        self.poll(ctx);
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quit
            && self.smoke.is_none()
            && (self
                .tabs
                .iter()
                .any(|t| t.profile.is_some() && t.state != State::Closed)
                || self.dialog.is_some())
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
        self.window(ctx, frame);
        self.dialogs(ctx);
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
mod ui_tests;
