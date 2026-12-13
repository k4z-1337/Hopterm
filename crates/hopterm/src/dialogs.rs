use super::{
    App, Command, Profile, State,
    backup::{Backup, BackupView, secret_field},
    files,
    model::*,
    session::Remember,
    style::*,
};
use egui::*;
use hopterm_vault::Vault;
pub(crate) mod groups;
mod keychain;
mod keygen;
mod login;
mod recovery;
mod rename;
pub(crate) use rename::RenameHost;
use std::{sync::mpsc, time::Instant};
use uuid::Uuid;

pub enum Dialog {
    Picker(crate::actions::Picker),
    TerminalTools(Box<crate::productivity::Panel>),
    Help,
    Updates,
    Changelog,
    Retry {
        tab: u64,
        job: u64,
    },
    Editor(Box<Editor>),
    Settings,
    Sync(Box<crate::sync::Setup>),
    Backup(Box<Backup>),
    Trust(usize),
    SignIn(Box<login::SignIn>),
    Generate(Box<keygen::Generate>),
    Close(usize),
    Quit,
    Transfers,
    Resume,
    Clients(Box<crate::clients::Panel>),
    Collections(Box<crate::resume::collections::Panel>),
    Relay(Box<crate::relay::Review>),
    Tunnels(u64),
    Vpn(Box<crate::vpn::Panel>),
    Import(Box<crate::import::Import>),
    Group(Box<groups::Review>),
    Recover(Option<Uuid>),
    Upload(files::Review, bool),
    FileTool(Box<files::Tool>),
    Compare(Box<crate::relay::Compare>),
    Manage {
        tab: u64,
        path: String,
        original: Option<String>,
        value: String,
    },
    RenameHost(Box<RenameHost>),
    Remove(Uuid),
    Forget(String),
    Master(Master),
    NoMaster(Box<keychain::NoMaster>),
}

pub struct Editor {
    pub profile: Profile,
    pub reconnect: Option<u64>,
    pub show_recovery: bool,
    first: bool,
    pub pass: Secret,
    pub save: bool,
    pub keep_shell: bool,
    pub files_only: bool,
    pub remember: Remember,
    pub message: String,
    original: Address,
    original_login: Option<Uuid>,
    jump_tab: Option<u64>,
    path: String,
}
impl Editor {
    pub fn new(profile: Profile) -> Self {
        let original = profile.address.clone();
        let remember = match profile.credential.as_ref() {
            Some(c) if c.sealed.is_some() => Remember::Vault,
            Some(_) => Remember::System,
            None => Remember::Never,
        };
        let path = profile.key.to_string_lossy().into_owned();
        Self {
            original,
            original_login: profile.credential.as_ref().map(|c| c.id),
            jump_tab: None,
            reconnect: None,
            show_recovery: false,
            keep_shell: false,
            files_only: false,
            first: true,
            path,
            profile,
            pass: Secret::default(),
            save: true,
            remember,
            message: String::new(),
        }
    }
    pub(super) fn requires_vault(&self) -> bool {
        self.profile.address.method == Method::Password
            && if self.pass.is_empty() {
                self.unchanged()
                    && self
                        .profile
                        .credential
                        .as_ref()
                        .is_some_and(|c| c.sealed.is_some())
            } else {
                self.save && self.remember == Remember::Vault
            }
    }
    pub fn unchanged(&self) -> bool {
        self.original.target() == self.profile.address.target()
            && self.original.method == self.profile.address.method
    }
    pub fn check_login(&self, work: &Workspace) -> Result<()> {
        let current = work
            .hosts
            .iter()
            .find(|h| h.id == self.profile.id)
            .and_then(|h| h.credential.as_ref())
            .map(|c| c.id);
        if current != self.original_login {
            return Err(
                "The saved login changed. Reopen the profile to review its current password choice.",
            );
        }
        Ok(())
    }
}
#[derive(Default)]
pub struct Master {
    old: Secret,
    new: Secret,
    repeat: Secret,
    rotate: bool,
    message: String,
    worker: Option<mpsc::Receiver<Result<Vault>>>,
    resume: Option<Box<Editor>>,
    connect_after: bool,
    focused_once: bool,
}
impl Master {
    pub(super) fn for_connect(editor: Box<Editor>) -> Self {
        Self {
            resume: Some(editor),
            connect_after: true,
            ..Default::default()
        }
    }
    pub(super) fn cancel_unlock(&mut self) {
        // Drop the receiver too. A KDF finishing after a lock must never
        // restore access, even if focus returns before the next frame.
        if self.worker.take().is_some() {
            self.message = "Unlock interrupted. Enter your passphrase again.".into();
        }
        self.old = Secret::default();
        self.new = Secret::default();
        self.repeat = Secret::default();
        if let Some(e) = &mut self.resume {
            // Clearing an entered replacement must never silently reuse an old login.
            if !e.pass.is_empty() {
                self.connect_after = false;
            }
            e.pass = Secret::default();
        }
    }
    fn start(&mut self, header: Option<Vec<u8>>) {
        if (header.is_none() || self.rotate)
            && (self.new != self.repeat
                || self.new.chars().count() < hopterm_vault::MIN_PASSPHRASE
                || self.new.len() > 1024
                || self.new.trim().is_empty())
        {
            self.message = "Use matching passphrases with at least 8 characters.".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        let old = std::mem::take(&mut *self.old);
        let new = std::mem::take(&mut *self.new);
        self.repeat = Secret::default();
        let rotate = self.rotate;
        std::thread::spawn(move || {
            let run = || {
                if let Some(h) = header {
                    let mut v = Vault::from_header(&h).map_err(|_| "Invalid vault header")?;
                    if rotate {
                        v.unlock(old.clone())
                            .and_then(|()| v.change_passphrase(old, new))
                    } else {
                        v.unlock(old)
                    }
                    .map_err(|_| "Unable to unlock. Check your passphrase.")?;
                    Ok(v)
                } else {
                    Vault::create(new).map_err(|_| "Could not initialize vault")
                }
            };
            let _ = tx.send(run());
        });
    }
}
enum Action {
    Stay,
    Close,
    Show(Dialog),
    AcceptUpload,
    Run(crate::actions::CommandId),
}

#[test]
fn delayed_unlock_is_discarded_when_focus_is_lost() {
    let (tx, rx) = mpsc::channel();
    let mut state = Master {
        worker: Some(rx),
        old: Secret::new("test".into()),
        ..Default::default()
    };
    state.cancel_unlock();
    assert!(tx.send(Err("late result")).is_err());
    assert!(state.old.is_empty() && state.worker.is_none());
}
fn warn(ui: &mut Ui, text: &str) {
    if !text.is_empty() {
        ui.colored_label(ui.visuals().warn_fg_color, text);
    }
}
fn cancel(ui: &mut Ui) -> bool {
    ui.add(ActionButton::new("Cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape))
}
impl App {
    pub fn dialogs(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let popup = Frame::window(&ctx.style())
            .inner_margin(16)
            .corner_radius(6.);
        let mut modal =
            Modal::new(Id::new(("hopterm-modal", std::mem::discriminant(&dialog)))).frame(popup);
        if crate::lean::active() {
            // Skip the translucent full-window backdrop. Outside clicks stay blocked.
            modal = modal.backdrop_color(Color32::TRANSPARENT);
        }
        let action = modal
            .show(ctx, |ui| {
                ui.set_width(if let Dialog::FileTool(tool) = &dialog {
                    tool.width(ctx)
                } else if matches!(dialog, Dialog::Compare(_)) {
                    (ctx.content_rect().width() - 96.).clamp(595., 850.)
                } else if matches!(
                    dialog,
                    Dialog::Transfers
                        | Dialog::Recover(_)
                        | Dialog::Tunnels(_)
                        | Dialog::Vpn(_)
                        | Dialog::TerminalTools(_)
                        | Dialog::Clients(_)
                        | Dialog::Collections(_)
                        | Dialog::Resume
                        | Dialog::Relay(_)
                        | Dialog::Import(_)
                        | Dialog::Group(_)
                ) {
                    595.
                } else {
                    454.
                });
                ui.spacing_mut().item_spacing.y = if ctx.content_rect().height() < 650. {
                    5.
                } else {
                    8.
                };
                // Recompute available height on every pass. A shorter previous dialog
                // must not cap the viewport when options reveal additional fields.
                let height = (ctx.content_rect().height() - 72.).max(200.);
                ui.set_max_height(height);
                ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        self.contents(ui, &mut dialog)
                    })
                    .inner
            })
            .inner;
        self.dialog = match action {
            Action::Run(cmd) => {
                self.run(cmd, ctx);
                return;
            }
            Action::Stay => Some(dialog),
            Action::Show(d) => Some(d),
            Action::Close => None,
            Action::AcceptUpload => {
                if let Dialog::Upload(r, track) = dialog {
                    let t = &mut self.tabs[self.active];
                    if !t.trusted(&self.work) {
                        self.tell("Host trust changed. Reconnect before uploading.");
                        return;
                    }
                    let previous = std::mem::replace(&mut t.recover_uploads, track);
                    if let Err(e) = r.submit(t) {
                        t.recover_uploads = previous;
                        self.tell(e);
                    }
                }
                None
            }
        };
        if self.dialog.is_none() && !self.files_focus {
            self.tabs[self.active].terminal.request_focus();
        }
    }
    fn contents(&mut self, ui: &mut Ui, dialog: &mut Dialog) -> Action {
        let ctx = &ui.ctx().clone();
        match dialog {
            Dialog::TerminalTools(panel) => {
                if self.terminal_tools(ui, panel) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Picker(picker) => {
                if let Some(command) = picker.show(ui, self) {
                    return Action::Run(command);
                }
                if cancel(ui) {
                    return Action::Close;
                }
                Action::Stay
            }
            Dialog::Help => {
                ui.heading("Explore HopTerm");
                ui.label("Open Session > New SSH connection. Compare the fingerprint with your provider before trusting a server.");
                ui.label("Open a saved host again for another terminal. Click the split icon to view two tabs. Select a pane to switch files and graphs.");
                ui.label("The server explorer follows Bash by default. Open a folder to pin it. Drop or paste copied files into the list, then check the destination.");
                ui.label("Use Ctrl+K for commands and Ctrl+Shift+F to search scrollback. On Mac use Command instead of Ctrl.");
                ui.hyperlink_to(
                    "Documentation and keyboard shortcuts",
                    "https://github.com/mclol0/Hopterm#readme",
                );
                ui.weak(format!(
                    "HopTerm {}   ·   MIT or Apache-2.0",
                    env!("CARGO_PKG_VERSION")
                ));
                if primary(ui, "Close").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    return Action::Close;
                }
                Action::Stay
            }
            Dialog::Retry { tab, job } => {
                let Some(t) = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == *tab && t.state == State::Live)
                else {
                    return Action::Close;
                };
                let Some(j) = t
                    .files
                    .jobs
                    .iter()
                    .find(|j| j.id == *job && j.done && j.error.is_some())
                else {
                    return Action::Close;
                };
                ui.heading("Retry transfer?");
                ui.label(t.title());
                ui.label(if j.direction == super::session::Direction::Upload {
                    "Upload from this computer"
                } else {
                    "Download to this computer"
                });
                ui.monospace(j.local.display().to_string());
                ui.label("Server path");
                ui.monospace(&j.remote);
                ui.weak("Copy again from the beginning. If the destination exists, the copy will stop without overwriting it.");
                let trusted = t.trusted(&self.work);
                if !trusted {
                    warn(ui, "Host trust changed. Reconnect before retrying.");
                }
                ui.horizontal_wrapped(|ui| {
                    if trusted
                        && t.files.count() < 64
                        && confirm(ui, "Retry", Icon::Refresh).clicked()
                    {
                        t.retry(*job);
                        return Action::Close;
                    }
                    if cancel(ui) {
                        return Action::Show(Dialog::Transfers);
                    }
                    Action::Stay
                })
                .inner
            }
            Dialog::Editor(e) => self.editor(ui, e),
            Dialog::Master(m) => self.master(ui, m),
            Dialog::Changelog => {
                if crate::updates::changelog(ui) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Updates => {
                if self.updates.dialog(ui) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Settings => self.settings(ui),
            Dialog::Sync(setup) => match setup.show(
                ui,
                &mut self.sync,
                &mut self.work,
                &mut self.vault,
                self.store.as_ref(),
            ) {
                crate::sync::View::Stay => Action::Stay,
                crate::sync::View::Close => Action::Close,
                crate::sync::View::Manual => Action::Show(Dialog::Backup(Box::new(
                    Backup::for_session(&self.work, self.tabs.get(self.active)),
                ))),
                crate::sync::View::Done => {
                    style(ctx, self.work.settings.theme);
                    self.tell("Database connected. See Sync & backups for status.");
                    Action::Close
                }
            },
            Dialog::Backup(b) => match b.show(
                ui,
                &mut self.work,
                &mut self.vault,
                self.tabs.get(self.active),
                self.store.as_ref(),
            ) {
                BackupView::Imported => {
                    style(ctx, self.work.settings.theme);
                    self.tell("Backup imported. Review restored profiles before connecting.");
                    Action::Close
                }
                BackupView::Close => Action::Close,
                BackupView::Stay => Action::Stay,
            },
            Dialog::SignIn(login) => login.show(ui, self),
            Dialog::Generate(form) => form.show(ui),
            Dialog::Trust(i) => {
                let t = &self.tabs[*i];
                let Some((alg, key)) = &t.challenge else {
                    return Action::Close;
                };
                ui.heading("Verify this server");
                ui.strong(t.title());
                if let Some(via) = t.profile.as_ref().and_then(|p| p.address.via.as_deref()) {
                    ui.weak(format!("Through {via}"));
                }
                rule(ui);
                ui.label(
                    "Compare the fingerprint with the server owner or provider before trusting it.",
                );
                ui.label(alg);
                ui.monospace(key);
                let mismatch = t
                    .profile
                    .as_ref()
                    .and_then(|p| p.credential.as_ref())
                    .is_some_and(|c| c.fingerprint != *key);
                if mismatch {
                    warn(
                        ui,
                        "This key differs from the saved password’s server. Authentication is blocked.",
                    )
                }
                ui.horizontal_wrapped(|ui| {
                    if !mismatch && confirm(ui, "Trust and connect", Icon::Lock).clicked() {
                        self.authenticate(*i, true);
                        return Action::Close;
                    }
                    if cancel(ui) {
                        self.authenticate(*i, false);
                        return Action::Close;
                    }
                    Action::Stay
                })
                .inner
            }
            Dialog::Close(i) => {
                let t = &self.tabs[*i];
                ui.heading("Close this tab?");
                ui.label(t.title());
                if let Some(id) = t.shell_id {
                    warn(
                        ui,
                        "Removing this tab forgets its shortcut. To resume later, quit HopTerm with the tab open. Type exit in the shell to end it on the server.",
                    );
                    ui.monospace(format!("tmux -L hopterm-{} attach", id.simple()));
                }
                if t.tunnels.count() > 0 {
                    warn(
                        ui,
                        "Closing this tab stops its SSH tunnels and all forwarded connections.",
                    );
                }
                if t.files.count() != 0 {
                    warn(ui, "Pending transfers in this tab will be interrupted.")
                }
                if self
                    .tabs
                    .iter()
                    .flat_map(|source| &source.files.jobs)
                    .any(|j| !j.done && j.destination.as_ref().is_some_and(|to| to.tab == t.id))
                {
                    warn(
                        ui,
                        "Another tab is copying files here. Closing this tab interrupts the copy.",
                    );
                }
                if t.files.jobs.iter().any(|j| !j.done && j.token.is_some()) {
                    ui.label("Open Transfers to resume tracked files after reconnecting.");
                }
                ui.horizontal_wrapped(|ui| {
                    if danger(ui, "Close session").clicked() {
                        self.close_tab(*i, ctx);
                        return Action::Close;
                    }
                    if cancel(ui) {
                        return Action::Close;
                    }
                    Action::Stay
                })
                .inner
            }
            Dialog::Quit => {
                ui.heading("Disconnect and quit?");
                if self.recovery.enabled() {
                    self.remember_layout(ui.ctx(), true);
                }
                if let Some(reason) = self.recovery.issue() {
                    warn(ui, reason);
                    warn(ui, "The latest layout may be missing on restart.");
                } else if self.tabs.iter().any(|t| t.shell_id.is_some()) {
                    ui.label("Persistent shells can stay on their servers. Reattaching requires the original saved host and trusted key.");
                }
                if self.sync.pending() {
                    warn(
                        ui,
                        "Remote changes are pending. Wait for Synced before reinstalling. HopTerm will retry saved changes next time you open it.",
                    );
                }
                ui.label("This closes all terminals, stops SSH tunnels and interrupts pending transfers.");
                if self
                    .tabs
                    .iter()
                    .any(|t| t.files.jobs.iter().any(|j| !j.done && j.token.is_some()))
                {
                    ui.label("HopTerm will offer to resume tracked files on your next launch. Folder transfers must be restarted.");
                }
                ui.horizontal_wrapped(|ui| {
                    if danger(ui, "Quit HopTerm").clicked() {
                        for tab in &self.tabs {
                            tab.checkpoint();
                        }
                        self.quit = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        return Action::Close;
                    }
                    if cancel(ui) {
                        return Action::Close;
                    }
                    Action::Stay
                })
                .inner
            }
            Dialog::NoMaster(form) => form.show(ui, self),
            Dialog::RenameHost(rename) => rename.show(ui, self),
            Dialog::Remove(id) => {
                ui.heading("Remove saved connection?");
                if let Some(p) = self.work.hosts.iter().find(|p| p.id == *id) {
                    ui.strong(format!("{}  ·  {}", p.address.name, p.address.target()));
                }
                ui.label(
                    "This also removes its stored login password. Open sessions stay connected.",
                );
                ui.horizontal_wrapped(|ui| {
                    if danger(ui, "Remove").clicked() {
                        if let Some(store) = &self.store {
                            match store.remove_profile(&mut self.work, *id) {
                                Ok(None) => {}
                                Ok(Some(warning)) | Err(warning) => self.tell(warning),
                            }
                        }
                        return Action::Close;
                    }
                    if cancel(ui) {
                        return Action::Close;
                    }
                    Action::Stay
                })
                .inner
            }
            Dialog::Forget(endpoint) => {
                ui.heading("Forget trusted host key?");
                ui.monospace(&*endpoint);
                ui.label("Verify the replacement fingerprint independently before reconnecting. Saved passwords remain bound to the original key.");
                ui.horizontal_wrapped(|ui| {
                    if danger(ui, "Forget key").clicked() {
                        if let Some(hash) = self.work.trust.remove(endpoint)
                            && let Err(e) = self.persist()
                        {
                            self.work.trust.insert(endpoint.clone(), hash);
                            self.tell(e);
                        }
                        return Action::Close;
                    }
                    if cancel(ui) {
                        return Action::Close;
                    }
                    Action::Stay
                })
                .inner
            }
            Dialog::Manage {
                tab,
                path,
                original,
                value,
            } => {
                let t = &self.tabs[self.active];
                if t.id != *tab || t.files.path != *path || t.state != State::Live {
                    self.tell("Directory changed. Please try again.");
                    return Action::Close;
                }
                ui.heading(if original.is_some() {
                    "Rename item"
                } else {
                    "New folder"
                });
                ui.monospace(&*path);
                ui.add(
                    TextEdit::singleline(value)
                        .margin(Margin::symmetric(6, 5))
                        .desired_width(f32::INFINITY)
                        .hint_text("Name"),
                );
                let (apply, cancelled) = ui
                    .horizontal_wrapped(|ui| {
                        (confirm(ui, "Apply", Icon::Check).clicked(), cancel(ui))
                    })
                    .inner;
                if apply {
                    if value.is_empty()
                        || value.contains(['/', '\\'])
                        || value.contains(char::is_control)
                        || matches!(value.as_str(), "." | "..")
                    {
                        self.tell("Invalid name");
                        return Action::Close;
                    }
                    let to = t.files.child(value);
                    t.send(if let Some(old) = original {
                        Command::Rename {
                            from: t.files.child(old),
                            to,
                        }
                    } else {
                        Command::Mkdir(to)
                    });
                    return Action::Close;
                }
                if cancelled {
                    return Action::Close;
                }
                Action::Stay
            }
            Dialog::Upload(r, track) => {
                ui.heading("Upload to server?");
                let d = r.pending.destination();
                ui.strong(format!(
                    "{}@{}:{}   ·   tab #{}",
                    d.connection.account, d.connection.host, d.connection.port, r.tab
                ));
                ui.monospace(&d.directory);
                rule(ui);
                ScrollArea::vertical()
                    .id_salt("review")
                    .max_height(140.)
                    .show(ui, |ui| {
                        for path in &r.paths {
                            ui.label(path.display().to_string());
                        }
                    });
                ui.weak("Existing names are skipped with an error. No files will be overwritten.");
                let tab = &mut self.tabs[self.active];
                if tab.journal.is_some() {
                    check(ui, track, "Offer to resume interrupted file uploads");
                    if *track {
                        ui.weak("Keeps paths and progress on this computer and a hidden partial on the server. Folders restart from the beginning.");
                    }
                } else {
                    warn(ui, "Upload recovery is unavailable for this workspace.");
                }
                ui.horizontal_wrapped(|ui| {
                    if confirm(ui, "Upload", Icon::Upload).clicked() {
                        return Action::AcceptUpload;
                    }
                    if cancel(ui) {
                        return Action::Close;
                    }
                    Action::Stay
                })
                .inner
            }
            Dialog::Transfers => self.transfers(ui),
            Dialog::Compare(view) => {
                use crate::relay::Comparison;
                match view.show(ui, self) {
                    Comparison::Stay => Action::Stay,
                    Comparison::Close => Action::Close,
                    Comparison::Review(copy) => Action::Show(Dialog::Relay(copy)),
                }
            }
            Dialog::FileTool(tool) => {
                if tool.show(ui, self) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Relay(review) => {
                if review.show(ui, self) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Clients(panel) => {
                if panel.show(ui, self) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Collections(panel) => {
                if panel.show(ui, self) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Resume => {
                if self.workspace_panel(ui) {
                    self.dialog.take().map_or(Action::Close, Action::Show)
                } else {
                    Action::Stay
                }
            }
            Dialog::Group(review) => {
                if review.show(ui, self) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Import(import) => {
                if import.show(ui, self) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Vpn(panel) => {
                if panel.show(ui, self) {
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Tunnels(id) => {
                if let Some(cmd) = self.tunnels(ui, id) {
                    self.clear_tunnel_consent();
                    return Action::Run(cmd);
                }
                rule(ui);
                if confirm(ui, "Done", Icon::Check).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    self.clear_tunnel_consent();
                    Action::Close
                } else {
                    Action::Stay
                }
            }
            Dialog::Recover(remove) => self.recovery(ui, remove),
        }
    }
    fn editor(&mut self, ui: &mut Ui, e: &mut Box<Editor>) -> Action {
        let existing = self.work.hosts.iter().any(|h| h.id == e.profile.id);
        ui.heading(if e.files_only {
            "SFTP connection"
        } else if existing {
            "SSH connection"
        } else {
            "New SSH connection"
        });
        let a = &mut e.profile.address;
        // A default label follows edits to the host until a name is supplied.
        if e.first && a.name == a.host {
            a.name.clear();
        }
        let previous = a.method;
        ui.horizontal(|ui| {
            let host = ui.add(
                TextEdit::singleline(&mut a.host)
                    .margin(Margin::symmetric(6, 5))
                    .desired_width((ui.available_width() - 107.).max(155.))
                    .hint_text("Host or IP address"),
            );
            if e.first && a.host.is_empty() {
                host.request_focus();
            }
            ui.label("Port");
            ui.add_sized([54., 27.], DragValue::new(&mut a.port).range(1..=65535));
        });
        ui.horizontal(|ui| {
            let label = ui.label("Name");
            let name_width = (ui.available_width() - if e.save { 162. } else { 0. }).max(120.);
            ui.add(
                TextEdit::singleline(&mut a.name)
                    .margin(Margin::symmetric(6, 5))
                    .desired_width(name_width - 12.)
                    .hint_text("Optional · defaults to address"),
            )
            .labelled_by(label.id)
            .on_hover_text("Shown on the tab and in Saved hosts. Leave blank to use the address.");
            if e.save {
                ui.add(
                    TextEdit::singleline(&mut a.group)
                        .margin(Margin::symmetric(6, 5))
                        .desired_width((ui.available_width() - 12.).max(80.))
                        .hint_text("Group"),
                );
            }
        });
        ui.add(
            TextEdit::singleline(&mut a.user)
                .margin(Margin::symmetric(6, 5))
                .desired_width(f32::INFINITY)
                .hint_text("Username"),
        );
        ui.horizontal_wrapped(|ui| {
            choice(
                ui,
                &mut a.method,
                Method::Agent,
                "SSH agent",
                Icon::Terminal,
            );
            choice(ui, &mut a.method, Method::Key, "Key file", Icon::Key);
            choice(ui, &mut a.method, Method::Password, "Password", Icon::Lock);
            choice(
                ui,
                &mut a.method,
                Method::Interactive,
                "Interactive",
                Icon::Key,
            );
        });
        if previous != a.method {
            // An unlock passphrase must never become a password on a different auth method.
            e.pass = Secret::default();
            e.message.clear();
            e.remember = Remember::Never;
        }
        let mut setup = false;
        let mut generate = false;
        match a.method {
            Method::Agent => {
                ui.weak("Choose a loaded key if your OpenSSH agent has more than one.");
            }
            Method::Interactive => {
                ui.weak("Answer the server's SSH prompts after verifying its key. Answers are never saved.");
            }
            Method::Key => {
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut e.path)
                            .margin(Margin::symmetric(6, 5))
                            .hint_text("Private key path")
                            .desired_width((ui.available_width() - 222.).max(120.)),
                    );
                    if action_button(ui, "Browse…", Icon::Folder).clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_file()
                    {
                        e.path = path.display().to_string();
                    }
                    generate = action_button(ui, "Generate…", Icon::Key).clicked();
                });
                e.profile.key = e.path.clone().into();
                secret_field(ui, &mut e.pass, "Key passphrase if required", false);
            }
            Method::Password => {
                let saved = e.profile.credential.is_some() && e.original.target() == a.target();
                let password = secret_field(
                    ui,
                    &mut e.pass,
                    if saved {
                        "Saved password · leave blank to use it"
                    } else {
                        "SSH password"
                    },
                    false,
                );
                if e.first && !saved && !a.host.is_empty() {
                    password.request_focus();
                }
                if e.save {
                    if saved && e.pass.is_empty() {
                        let sealed = e
                            .profile
                            .credential
                            .as_ref()
                            .is_some_and(|c| c.sealed.is_some());
                        ui.colored_label(
                            accent(ui),
                            if sealed {
                                "Saved in vault"
                            } else {
                                "Saved in system keychain"
                            },
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Save login");
                            choice(
                                ui,
                                &mut e.remember,
                                Remember::Never,
                                "Ask each time",
                                Icon::Terminal,
                            );
                            choice(
                                ui,
                                &mut e.remember,
                                Remember::System,
                                "System keychain",
                                Icon::Key,
                            );
                            choice(ui, &mut e.remember, Remember::Vault, "Vault", Icon::Lock);
                        });
                    }
                    if !self.unlocked {
                        setup = ui
                            .link(if self.vault.is_some() {
                                "Unlock vault"
                            } else {
                                "Set up master key (recommended)"
                            })
                            .clicked();
                    }
                    if saved && ui.add(ActionButton::new("Forget saved password")).clicked() {
                        e.profile.credential = None;
                        e.remember = Remember::Never;
                    }
                }
            }
        }
        if generate {
            let editor = std::mem::replace(e, Box::new(Editor::new(Profile::default())));
            return Action::Show(Dialog::Generate(Box::new(keygen::Generate::new(editor))));
        }
        login::route_picker(ui, self, &mut a.via, &mut e.jump_tab);
        rule(ui);
        if !e.files_only {
            check(ui,&mut a.bash,"Bash integration for automatic folder tracking").on_hover_text("Start interactive Bash with a temporary prompt hook. Turn off to use the account’s default shell.");
            check(
                ui,
                &mut a.monitor,
                "Monitor Linux CPU, memory, disk and network",
            );
        } else {
            ui.weak("Files only. No terminal, shell integration or monitoring commands.");
        }
        let attaching = self
            .tabs
            .iter()
            .any(|t| e.reconnect == Some(t.id) && t.shell_id.is_some());
        if attaching {
            ui.strong("Reattach existing tmux shell");
            ui.weak("A fresh login is available separately from the closed tab.");
        } else {
            check(ui, &mut e.save, "Save connection profile");
            if e.save && !e.files_only {
                check(ui, &mut e.keep_shell, "Keep shell running on server (tmux)")
                    .on_hover_text("For this connection only. The server needs tmux and must allow SSH command channels.");
                if e.keep_shell {
                    ui.weak("Enables local workspace recovery. Type exit to end the remote shell.");
                }
            } else {
                e.keep_shell = false;
            }
        }
        e.first = false;
        warn(ui, &e.message);
        let saving_login = e.save
            && a.method == Method::Password
            && !e.pass.is_empty()
            && e.remember != Remember::Never;
        if saving_login {
            ui.weak("The password is saved only after the SSH server accepts it.");
        } else if e.save && a.method == Method::Password && !e.pass.is_empty() {
            ui.weak("One-time login. Your saved password will not change.");
        }
        if setup {
            return Action::Show(Dialog::Master(Master {
                resume: Some(std::mem::replace(
                    e,
                    Box::new(Editor::new(Profile::default())),
                )),
                ..Default::default()
            }));
        }
        let mut action = Action::Stay;
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            let label = if saving_login {
                "Connect & save"
            } else {
                "Connect"
            };
            if confirm(ui, label, Icon::Play).clicked() {
                if e.requires_vault() && !self.unlocked {
                    action = Action::Show(Dialog::Master(Master::for_connect(std::mem::replace(
                        e,
                        Box::new(Editor::new(Profile::default())),
                    ))));
                    return;
                }
                match self.connect(e) {
                    Ok(()) => action = Action::Close,
                    Err(s) => e.message = s.into(),
                }
            }
            if e.save
                && !saving_login
                && !attaching
                && !e.keep_shell
                && action_button(ui, "Save only", Icon::Save).clicked()
            {
                let mut p = e.profile.clone();
                match e
                    .check_login(&self.work)
                    .and_then(|()| p.address.normalize())
                {
                    Ok(()) => {
                        if !e.unchanged() {
                            p.credential = None
                        }
                        if p.address.method != Method::Key {
                            p.key.clear()
                        }
                        match self.save_profile(p) {
                            Ok(()) => action = Action::Close,
                            Err(msg) => e.message = msg.into(),
                        }
                    }
                    Err(s) => e.message = s.into(),
                }
            }
            if cancel(ui) {
                action = Action::Close
            }
            if existing && action_button(ui, "Remove…", Icon::Trash).clicked() {
                action = Action::Show(Dialog::Remove(e.profile.id))
            }
        });
        action
    }
    fn master(&mut self, ui: &mut Ui, m: &mut Master) -> Action {
        let exists = self.vault.is_some();
        ui.heading(if !exists {
            "Set up a master key"
        } else if m.rotate {
            "Change master passphrase"
        } else {
            "Unlock vault"
        });
        if let Some(rx) = &m.worker {
            match rx.try_recv() {
                Ok(Ok(mut v)) => {
                    if !ui.input(|i| i.focused) {
                        m.cancel_unlock();
                        return Action::Stay;
                    }
                    if (!exists || m.rotate)
                        && self
                            .store
                            .as_ref()
                            .is_none_or(|s| s.save_vault(&mut self.work, &v).is_err())
                    {
                        m.worker = None;
                        m.message = "Could not save the vault. No change was made. Check disk space and try again.".into();
                        return Action::Stay;
                    }
                    v.set_idle_lock(self.work.vault_lock() != VaultLock::Session);
                    self.vault = Some(v);
                    self.unlocked = true;
                    self.last_activity = Instant::now();
                    if let Some(mut e) = m.resume.take() {
                        e.remember = Remember::Vault;
                        e.message.clear();
                        if m.connect_after {
                            match self.connect(&mut e) {
                                Ok(()) => return Action::Close,
                                Err(reason) => e.message = reason.into(),
                            }
                        }
                        return Action::Show(Dialog::Editor(e));
                    }
                    return Action::Close;
                }
                Ok(Err(e)) => {
                    m.message = e.into();
                    m.worker = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    m.message = "Vault worker stopped".into();
                    m.worker = None;
                }
                _ => {
                    ui.spinner();
                    return Action::Stay;
                }
            }
        }
        if m.connect_after
            && let Some(editor) = &m.resume
        {
            ui.strong(editor.profile.address.target());
            if editor.pass.is_empty() {
                ui.label("Your SSH password is saved. Enter your master passphrase to connect.");
            } else {
                ui.label("Unlock to save the new login after authentication.");
            }
        } else {
            ui.label(self.work.vault_lock().explanation());
        }
        let mut enter = false;
        if exists {
            let field = secret_field(ui, &mut m.old, "Master passphrase", false);
            if !m.focused_once {
                field.request_focus();
                m.focused_once = true;
            }
            enter = !m.rotate && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        }
        if m.rotate || !exists {
            secret_field(
                ui,
                &mut m.new,
                "New passphrase · at least 8 characters",
                false,
            );
            let repeat = secret_field(ui, &mut m.repeat, "Confirm passphrase", false);
            enter = repeat.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.weak("There is no passphrase reset. Keep an encrypted backup.");
        }
        warn(ui, &m.message);
        ui.horizontal_wrapped(|ui| {
            if confirm(
                ui,
                if !exists {
                    "Create vault"
                } else if m.rotate {
                    "Change passphrase"
                } else {
                    "Unlock"
                },
                Icon::Key,
            )
            .clicked()
                || enter
            {
                m.start(self.work.header.clone());
            }
            if cancel(ui) {
                if m.connect_after && m.resume.as_ref().is_some_and(|e| e.pass.is_empty()) {
                    return Action::Close;
                }
                return m
                    .resume
                    .take()
                    .map_or(Action::Close, |e| Action::Show(Dialog::Editor(e)));
            }
            Action::Stay
        })
        .inner
    }
    #[cfg(windows)]
    fn explorer_settings(&mut self, ui: &mut Ui) {
        use crate::explorer;

        ui.strong("File Explorer");
        let mut enabled = match *self.explorer_status.get_or_insert_with(explorer::installed) {
            Ok(value) => value,
            Err(message) => return warn(ui, message),
        };
        let toggle = check(ui, &mut enabled, "Open in HopTerm").on_hover_text(
            "Add the desktop and folder right-click menu for this Windows account. \
             Windows 11 may put it under Show more options.",
        );
        if !toggle.clicked() {
            return;
        }
        let result = if enabled {
            explorer::install().map(|()| "Open in HopTerm added to the right-click menu.")
        } else {
            explorer::remove().map(|()| "Open in HopTerm removed for this copy.")
        };
        self.explorer_status = Some(explorer::installed());
        self.tell(result.unwrap_or_else(|message| message));
    }

    fn settings(&mut self, ui: &mut Ui) -> Action {
        if ui.ctx().content_rect().height() < 650. {
            ui.spacing_mut().item_spacing.y = 4.;
        }
        ui.heading("Settings");
        let mut action = Action::Stay;
        let previous = self.work.settings.clone();
        let settings = &mut self.work.settings;
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Theme");
            for (label, t, icon) in [
                ("Dark", crate::model::Theme::Midnight, Icon::Moon),
                ("Light", crate::model::Theme::Paper, Icon::Sun),
                ("Classic blue", crate::model::Theme::Classic, Icon::Windows),
            ] {
                changed |= choice(ui, &mut settings.theme, t, label, icon).changed();
            }
        });
        changed |= ui
            .add(
                Slider::new(&mut settings.font, 10.0..=26.0)
                    .step_by(1.)
                    .text("Terminal size"),
            )
            .changed();
        if changed {
            self.save_settings(ui.ctx(), previous);
        }
        rule(ui);
        ui.horizontal(|ui| {
            if action_button(ui, "Sync & backups", Icon::Refresh).clicked() {
                action = Action::Show(Dialog::Sync(Box::default()));
            }
            ui.weak(self.sync.status());
        });
        rule(ui);
        #[cfg(windows)]
        {
            ui.horizontal_wrapped(|ui| self.explorer_settings(ui));
            rule(ui);
        }
        ui.horizontal_wrapped(|ui| {
            self.updates.toggle(ui);
            if action_button(ui, "Updates…", Icon::Download).clicked() {
                action = Action::Show(Dialog::Updates);
            }
        });
        self.updates.warning(ui);
        rule(ui);
        self.recovery_setting(ui);
        rule(ui);
        ui.strong("Master key");
        if self.vault.is_some() {
            let mut lock = self.work.vault_lock();
            ui.horizontal_wrapped(|ui| {
                choice(
                    ui,
                    &mut lock,
                    VaultLock::Switch,
                    "On app switch",
                    Icon::Lock,
                );
                choice(ui, &mut lock, VaultLock::Idle, "5 min idle", Icon::Lock);
                choice(
                    ui,
                    &mut lock,
                    VaultLock::Session,
                    "Once per session",
                    Icon::Key,
                );
            });
            if self.work.vault_lock() != lock
                && let Err(e) = self.set_vault_lock(lock)
            {
                self.tell(e);
            }
            ui.weak(self.work.vault_lock().explanation());
        } else {
            ui.weak("No master password. Choose System keychain to save a login on this device.");
        }
        ui.horizontal_wrapped(|ui| {
            if self.unlocked {
                if action_button(ui, "Lock vault", Icon::Lock).clicked() {
                    self.lock()
                }
            } else if action_button(
                ui,
                if self.vault.is_some() {
                    "Unlock vault"
                } else {
                    "Set up master key"
                },
                Icon::Key,
            )
            .clicked()
            {
                action = Action::Show(Dialog::Master(Master::default()))
            }
            if self.vault.is_some() && ui.add(ActionButton::new("Change passphrase")).clicked() {
                action = Action::Show(Dialog::Master(Master {
                    rotate: true,
                    ..Default::default()
                }))
            }
            if self.vault.is_some() && ui.add(ActionButton::new("No master password…")).clicked()
            {
                action = Action::Show(Dialog::NoMaster(Box::default()));
            }
        });
        ui.collapsing("Trusted servers", |ui| {
            if self.work.trust.is_empty() {
                ui.weak("None yet");
            }
            for (endpoint, hash) in &self.work.trust {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(endpoint);
                    if action_button(ui, "Forget…", Icon::Trash).clicked() {
                        action = Action::Show(Dialog::Forget(endpoint.clone()))
                    }
                });
                ui.monospace(hash);
            }
        });
        ui.collapsing("Keyboard shortcuts", |ui| {
            let mod_key = if cfg!(target_os = "macos") {
                "Cmd"
            } else {
                "Ctrl"
            };
            Grid::new("settings-keys").num_columns(2).show(ui, |ui| {
                for (key, action) in [
                    ("Mod+K", "Commands and hosts"),
                    ("Mod+Shift+N", "SSH connection"),
                    ("Mod+Shift+T", "Local shell"),
                    ("Mod+Shift+O", "Open a local folder"),
                    ("Mod+Shift+D", "Split view"),
                    ("Ctrl+Tab", "Next tab"),
                    ("Ctrl+Shift+Tab", "Previous tab"),
                    ("F6", "Switch between Files and the terminal"),
                    ("Mod+Shift+F", "Find in terminal"),
                    ("Mod+Shift+W", "Close tab"),
                ] {
                    ui.monospace(key.replace("Mod", mod_key));
                    ui.label(action);
                    ui.end_row();
                }
            });
        });
        ui.collapsing("Agent access", |ui| {
            ui.label("MCP is off by default. The separate hopterm-mcp tool limits agents to a list of approved hosts and operations. Service restarts require local confirmation.");
            ui.hyperlink_to("Open setup guide", "https://github.com/mclol0/Hopterm/blob/main/docs/mcp.md");
        });
        rule(ui);
        let done = ui
            .horizontal(|ui| {
                let clicked = confirm(ui, "Done", Icon::Check).clicked();
                ui.add_space(6.);
                ui.weak(format!(
                    "HopTerm   ·   {}   ·   MIT or Apache-2.0",
                    env!("CARGO_PKG_VERSION")
                ));
                clicked
            })
            .inner;
        if done || ui.input(|i| i.key_pressed(Key::Escape)) {
            return Action::Close;
        }
        action
    }
    fn transfers(&mut self, ui: &mut Ui) -> Action {
        ui.heading("Transfers");
        if self.journal.is_some() {
            let mut recover = !self.work.disable_download_recovery;
            if check(ui, &mut recover, "Offer to resume interrupted file downloads")
                .on_hover_text("Applies to new file downloads with a server modification time. Saves both paths locally. Excludes folders and drag or clipboard staging.")
                .changed()
            {
                self.work.disable_download_recovery = !recover;
                if let Err(reason) = self.persist() {
                    self.work.disable_download_recovery = recover;
                    self.tell(reason);
                } else {
                    for tab in &mut self.tabs {
                        tab.recover_downloads = recover;
                    }
                }
            }
        } else {
            ui.weak("Transfer recovery is unavailable in this workspace.");
        }
        let paused = self.interrupted();
        if !paused.is_empty()
            && primary(ui, &format!("Resume transfers ({})…", paused.len())).clicked()
        {
            return Action::Show(Dialog::Recover(None));
        }
        if paused.is_empty() && self.tabs.iter().all(|t| t.files.jobs.is_empty()) {
            ui.weak("No file transfers in this window.");
        }
        let mut notice = None;
        let mut next = None;
        for t in &mut self.tabs {
            if t.files.jobs.is_empty() {
                continue;
            }
            ui.strong(format!("{}   ·   #{}", t.title(), t.id));
            rule(ui);
            let mut stop = None;
            for j in t.files.jobs.iter_mut().rev() {
                // A recovery banner or another row can appear between pointer
                // down and up. Never reuse a live job's Cancel ID for its neighbor.
                let row_id = ("transfer", t.id, j.id, j.done, j.token.is_some());
                let row = |ui: &mut Ui| {
                    ui.label(match j.direction {
                        super::session::Direction::Upload => "Upload",
                        super::session::Direction::Download => "Download",
                        super::session::Direction::Stage => "Copy",
                        super::session::Direction::Relay => "Server copy",
                    });
                    ui.add_sized([170., 20.], Label::new(j.name()).truncate())
                        .on_hover_text(if let Some(to) = &j.destination {
                            format!("{}\n→ {}  ·  {}", j.remote, to.title, to.path)
                        } else {
                            format!("{}\n{}", j.remote, j.local.display())
                        });
                    if let Some(to) = &j.destination {
                        ui.add(Label::new(format!("→ #{}", to.tab)).truncate())
                            .on_hover_text(&to.title);
                    }
                    if !j.done && j.checking_partial {
                        ui.weak("Checking partial…");
                    } else {
                        ui.weak(size(j.bytes));
                    }
                    if !j.done {
                        if j.token.is_some()
                            && ui
                                .add_enabled(!j.cancelling, ActionButton::new("Pause"))
                                .on_hover_text("Keep the partial file and resume it after review.")
                                .clicked()
                        {
                            j.cancelling = true;
                            stop = Some(Command::Pause(j.id));
                        }
                        if ui
                            .add_enabled(!j.cancelling, ActionButton::new("Cancel"))
                            .clicked()
                        {
                            j.cancelling = true;
                            stop = Some(Command::Cancel(j.id));
                        }
                    } else if let Some(reason) = &j.error {
                        let pending = j
                            .token
                            .is_some_and(|token| paused.iter().any(|p| p.token == token));
                        if reason == hopterm_ssh::TRANSFER_PAUSED {
                            if pending {
                                if action_button(ui, "Resume…", Icon::Play).clicked() {
                                    next = Some(Dialog::Recover(None));
                                }
                                ui.weak("Paused");
                            } else {
                                ui.weak("Stopped");
                            }
                            return;
                        }
                        if pending {
                            if ui.add(ActionButton::new("Review…")).clicked() {
                                next = Some(Dialog::Recover(None));
                            }
                        } else if j.token.is_none()
                            && j.destination.is_none()
                            && t.state == State::Live
                            && action_button(ui, "Retry…", Icon::Refresh).clicked()
                        {
                            next = Some(Dialog::Retry {
                                tab: t.id,
                                job: j.id,
                            });
                        }
                        ui.add(
                            Label::new(RichText::new(reason).color(ui.visuals().warn_fg_color))
                                .truncate(),
                        )
                        .on_hover_text(reason);
                    } else if matches!(
                        j.direction,
                        super::session::Direction::Download | super::session::Direction::Stage
                    ) {
                        if action_button(ui, "Copy file", Icon::Copy).clicked()
                            && let Some(files::Request::Notice(n)) = files::copy_local(&j.local)
                        {
                            notice = Some(n);
                        }
                    } else {
                        ui.colored_label(accent(ui), "Complete");
                    }
                };
                ui.push_id(row_id, |ui| ui.horizontal_wrapped(row));
                if let Some(message) = j.recovery_warning {
                    warn(ui, message);
                }
            }
            if let Some(command) = stop {
                t.send(command);
            }
            if ui.add(ActionButton::new("Clear completed")).clicked() {
                t.files.jobs.retain(|j| !j.done)
            }
        }
        if let Some(dialog) = next {
            return Action::Show(dialog);
        }
        if let Some(n) = notice {
            self.tell(n);
            return Action::Close;
        }
        if ui.add(ActionButton::new("Close")).clicked() || ui.input(|i| i.key_pressed(Key::Escape))
        {
            Action::Close
        } else {
            Action::Stay
        }
    }
}
