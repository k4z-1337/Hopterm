use super::*;
use crate::{backup::secret_field, style::*};
use egui::{Key, RichText, TextEdit, Ui};
use zeroize::Zeroize;

pub enum View {
    Stay,
    Close,
    Manual,
    Done,
}
enum Operation {
    Discover(Receiver<Result<Option<Remote>>>),
    Prepare(Receiver<Result<Prepared>>),
}
pub struct Setup {
    account: Account,
    found: Option<Remote>,
    worker: Option<Operation>,
    revision: u64,
    error: Option<&'static str>,
    checked: bool,
    remember: bool,
    advanced: bool,
    separate: bool,
    disconnect: bool,
    keep_local: bool,
}
impl Default for Setup {
    fn default() -> Self {
        Self {
            account: Account::default(),
            found: None,
            worker: None,
            revision: 0,
            error: None,
            checked: false,
            remember: true,
            advanced: false,
            separate: false,
            disconnect: false,
            keep_local: false,
        }
    }
}

fn count(n: usize, singular: &str) -> String {
    if n == 1 {
        format!("1 {singular}")
    } else {
        format!("{n} {singular}s")
    }
}

fn password(ui: &mut Ui, value: &mut String, hint: &str) {
    let mut secret = Secret::new(std::mem::take(value));
    secret_field(ui, &mut secret, hint, false);
    *value = std::mem::take(&mut *secret);
}
fn field(ui: &mut Ui, value: &mut String, hint: &str) {
    ui.add(
        TextEdit::singleline(value)
            .margin(egui::Margin::symmetric(6, 5))
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
}
fn close(ui: &mut Ui) -> View {
    if ui.add(ActionButton::new("Close")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
        View::Close
    } else {
        View::Stay
    }
}
fn manual(ui: &mut Ui) -> View {
    if action_button(ui, "Manual backup…", Icon::Save)
        .on_hover_text("Encrypted file, SSH session or forwarded port")
        .clicked()
    {
        View::Manual
    } else {
        close(ui)
    }
}
impl Setup {
    fn connect(&mut self) -> Result<()> {
        self.error = None;
        let a = &mut self.account;
        a.host = a.host.trim().to_owned();
        a.user = a.user.trim().to_owned();
        a.database = a.database.trim().to_owned();
        if self.separate {
            hopterm_backup::direct::validate_sync_password(&a.encryption)?;
        } else {
            a.encryption.zeroize();
        }
        let account = a.clone();
        self.worker = Some(Operation::Discover(worker(move || account.discover(true))?));
        Ok(())
    }
    fn prepare(&mut self, w: &Workspace, v: &mut Option<Vault>) -> Result<()> {
        self.error = None;
        if !self.checked || self.worker.is_some() {
            return Err("Connect to check the database first.");
        }
        if self.keep_local && w.hosts.is_empty() {
            return Err("Restore the saved data to this empty workspace.");
        }
        let mut staged = None;
        let mut os_import = None;
        if self.found.is_some() && !self.keep_local {
            if !w.hosts.is_empty() {
                return Err(
                    "A restore needs an empty profile list. No local or remote profiles have changed.",
                );
            }
            if self.account.include && v.as_ref().map(Vault::header) != w.header.as_deref() {
                return Err(LOCKED);
            }
            let preview = &self.found.as_ref().unwrap().snapshot;
            if self.account.include && v.is_none() {
                // The OS keychain may prompt or block. Only stage to a local vault on the UI thread.
                os_import = self.found.take();
            } else {
                staged = Some(preview.stage(v.as_mut(), self.account.include)?);
            }
        }
        let remember = self.remember;
        let account = self.account.clone();
        if os_import.is_some() {
            self.checked = false;
        }
        self.worker = Some(Operation::Prepare(worker(move || {
            let mut p = Prepared {
                key: None,
                imported: staged,
            };
            if remember {
                p.key = Some(account::remember(&account)?);
            }
            if let Some(r) = os_import {
                p.imported = Some(r.snapshot.stage(None, true)?);
            }
            Ok(p)
        })?));
        Ok(())
    }
    fn poll(
        &mut self,
        controller: &mut Controller,
        w: &mut Workspace,
        store: &Store,
    ) -> Result<bool> {
        match self.worker.as_ref() {
            Some(Operation::Discover(rx)) => {
                let Some(result) = ready(rx) else {
                    return Ok(false);
                };
                self.worker = None;
                self.found = result?;
                self.revision = self.found.as_ref().map_or(0, |r| r.revision);
                self.account.include = w.hosts.is_empty()
                    && self
                        .found
                        .as_ref()
                        .is_some_and(|r| r.snapshot.hosts().any(|(_, saved)| saved));
                self.checked = true;
            }
            Some(Operation::Prepare(rx)) => {
                let Some(result) = ready(rx) else {
                    return Ok(false);
                };
                self.worker = None;
                let p = result?;
                if p.imported.is_some() && !w.hosts.is_empty() {
                    return Err("The local profile list changed. Reconnect to review it.");
                }
                self.checked = false;
                p.attach(controller, &self.account, self.revision, w, store)?;
                return Ok(true);
            }
            None => {}
        }
        Ok(false)
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        ctrl: &mut Controller,
        w: &mut Workspace,
        v: &mut Option<Vault>,
        store: Option<&Store>,
    ) -> View {
        ui.heading("Database sync");
        let Some(store) = store else {
            ui.label("Open a writable workspace first.");
            return close(ui);
        };
        match self.poll(ctrl, w, store) {
            Ok(true) => return View::Done,
            Err(e) => self.error = Some(e),
            _ => {}
        }
        if let Some(e) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
        if let Some(op) = &self.worker {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match op {
                    Operation::Discover(_) => "Checking the database for saved profiles…",
                    Operation::Prepare(_) => "Securing this connection…",
                });
            });
            return if ui.add(ActionButton::new("Cancel")).clicked() {
                View::Close
            } else {
                View::Stay
            };
        }
        if ctrl.link.is_some() || ctrl.error.is_some() {
            return self.dashboard(ui, ctrl, w, store);
        }
        if self.checked {
            return self.preview(ui, w, v);
        }
        self.form(ui)
    }
    fn dashboard(
        &mut self,
        ui: &mut Ui,
        ctrl: &mut Controller,
        w: &mut Workspace,
        store: &Store,
    ) -> View {
        if let Some(link) = &ctrl.link {
            ui.add(egui::Label::new(RichText::new(&link.label).strong()).wrap());
            ui.label(format!(
                "{}  ·  Revision {}  ·  {}",
                ctrl.status(),
                link.revision,
                count(link.count, "profile")
            ));
            ui.weak(if link.include {
                "Saved passwords included. Unlock the vault to sync protected changes."
            } else {
                "Saved passwords excluded."
            });
            if link.key.is_none() {
                ui.strong("Connected for this session only.");
            }
        }
        if let Some(e) = ctrl.error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
        if self.disconnect {
            ui.label("Stop automatic sync and forget this device’s database login? Your profiles and remote history will stay in place.");
            return ui
                .horizontal_wrapped(|ui| {
                    if danger(ui, "Disconnect").clicked() {
                        if let Err(e) = ctrl.forget(w, store) {
                            self.error = Some(e);
                        } else {
                            *self = Self::default();
                        }
                    } else if ui.add(ActionButton::new("Cancel")).clicked() {
                        self.disconnect = false;
                    }
                    View::Stay
                })
                .inner;
        }
        ui.label("Local changes sync automatically. To restore after a reinstall, connect with the same database login.");
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(ctrl.pending.is_none(), |ui| {
                if !matches!(ctrl.error, Some(MISSING | CONFLICT)) {
                    let send = if ctrl.error == Some(NO_HOSTS) {
                        danger(ui, "Sync empty list")
                    } else {
                        confirm(ui, "Sync now", Icon::Refresh)
                    };
                    if send.clicked() {
                        ctrl.confirmed_empty = ctrl.error == Some(NO_HOSTS);
                        ctrl.schedule(Duration::ZERO);
                    }
                }
                if ui.add(ActionButton::new("Disconnect…")).clicked() {
                    self.disconnect = true;
                }
            });
            manual(ui)
        })
        .inner
    }
    fn preview(&mut self, ui: &mut Ui, w: &Workspace, v: &mut Option<Vault>) -> View {
        ui.strong(self.account.label());
        let restoring = self.found.is_some();
        if let Some(remote) = &self.found {
            let passwords = remote.snapshot.hosts().filter(|(_, saved)| *saved).count();
            let size = remote.snapshot.hosts().len();
            ui.label(format!(
                "Found revision {}  ·  {}  ·  {}",
                remote.revision,
                count(size, "profile"),
                count(passwords, "saved password")
            ));
            if size != 0 {
                // Keep the labels aligned and allocate rows only to visible profiles.
                egui::Frame::group(ui.style())
                    .inner_margin(7.)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(119.)
                            .auto_shrink([false, true])
                            .show_rows(ui, 22., size, |ui, range| {
                                for (a, saved) in
                                    remote.snapshot.hosts().skip(range.start).take(range.len())
                                {
                                    ui.horizontal(|ui| {
                                        let target = a.target();
                                        let width = ui.available_width();
                                        let cell = |ui: &mut Ui, width: f32, text: RichText| {
                                            ui.allocate_ui(egui::vec2(width, 22.), |ui| {
                                                ui.set_width(width);
                                                ui.add(egui::Label::new(text).truncate())
                                            });
                                        };
                                        cell(ui, width * 0.28, RichText::new(&a.name).strong());
                                        cell(ui, width * 0.48, RichText::new(target));
                                        let label = match (a.method, saved) {
                                            (_, true) => "Password",
                                            (Method::Password, false) => "Ask",
                                            (Method::Agent, _) => "SSH agent",
                                            (Method::Key, _) => "Key file",
                                            (Method::Interactive, _) => "Interactive",
                                        };
                                        ui.weak(label);
                                    });
                                }
                            });
                    });
            }
            if w.hosts.is_empty() {
                ui.label("Restore the saved settings and profiles, then sync changes from this device. Verify host keys before reconnecting.");
            } else {
                ui.label("This computer already has saved profiles. Restoring requires an empty profile list. Nothing has been replaced.");
                if check(
                    ui,
                    &mut self.keep_local,
                    "Use this computer’s profiles for the next revision",
                )
                .clicked()
                {
                    self.account.include = false;
                }
            }
        } else {
            if w.hosts.is_empty() {
                ui.label("No saved data found. Start sync to save your settings and any profiles you add later.");
            } else {
                ui.label(format!(
                    "No saved data found. Start sync to save settings and {} from this computer.",
                    count(w.hosts.len(), "profile")
                ));
            }
            ui.weak("If you expected a restore, check the server and database name first.");
        }
        rule(ui);
        check(
            ui,
            &mut self.account.include,
            "Include saved SSH passwords, including future changes",
        );
        if self.account.include {
            ui.weak(if v.is_some() {
                "Passwords use the local vault. Unlock it before restoring."
            } else {
                "Passwords on this computer use the system keychain."
            });
        }
        if restoring
            && !self.account.include
            && self
                .found
                .as_ref()
                .is_some_and(|r| r.snapshot.hosts().any(|(_, p)| p))
        {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Passwords will be omitted from this restore and future syncs.",
            );
        }
        check(
            ui,
            &mut self.remember,
            "Remember database login in the system keychain",
        );
        if !self.remember {
            ui.weak("Sync will stop when you close HopTerm.");
        }
        ui.weak("The database keeps the latest 25 revisions. Private keys and host trust stay on this device.");
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            let can_apply = !restoring
                || (w.hosts.is_empty() && !self.keep_local)
                || (!w.hosts.is_empty() && self.keep_local);
            if ui
                .add_enabled_ui(can_apply, |ui| {
                    if self.keep_local {
                        danger(ui, "Sync local profiles")
                    } else if restoring {
                        confirm(ui, "Restore & sync", Icon::Download)
                    } else {
                        confirm(ui, "Start sync", Icon::Refresh)
                    }
                })
                .inner
                .clicked()
                && let Err(e) = self.prepare(w, v)
            {
                self.error = Some(e);
            }
            if action_button(ui, "Back", Icon::Back).clicked() {
                self.checked = false;
                self.found = None;
                self.error = None;
                self.keep_local = false;
            }
            close(ui)
        })
        .inner
    }
    fn form(&mut self, ui: &mut Ui) -> View {
        ui.label("Sync settings and hosts, or restore them after a reinstall.");
        let a = &mut self.account;
        ui.horizontal(|ui| {
            for engine in [Backend::Postgres, Backend::MySql, Backend::Mongo] {
                let active = engine == a.engine;
                if ui
                    .add(ActionButton::new(engine.label()).selected(active))
                    .clicked()
                    && !active
                {
                    a.engine = engine;
                    a.port = engine.port();
                    a.srv = false;
                }
            }
        });
        rule(ui);
        egui::Grid::new("sync-form")
            .num_columns(2)
            .min_col_width(89.)
            .spacing([6., 7.])
            .show(ui, |ui| {
                ui.label("Server");
                ui.horizontal(|ui| {
                    ui.set_width(359.);
                    ui.allocate_ui(egui::vec2(if a.srv { 358. } else { 253. }, 28.), |ui| {
                        field(ui, &mut a.host, "db.example.com");
                    });
                    if !a.srv {
                        ui.label("Port");
                        ui.add_sized(
                            [60., 27.],
                            egui::DragValue::new(&mut a.port).range(1..=65535),
                        )
                        .on_hover_text("Port");
                    }
                });
                ui.end_row();
                ui.label("Username");
                field(ui, &mut a.user, "Database user");
                ui.end_row();
                ui.label("Password");
                password(ui, &mut a.password, "Database password");
                ui.end_row();
                if self.advanced {
                    ui.label("Database");
                    field(ui, &mut a.database, "hopterm_sync");
                    ui.end_row();
                    if a.engine == Backend::Mongo {
                        ui.label("Auth source");
                        field(ui, &mut a.auth_source, "admin");
                        ui.end_row();
                    }
                }
            });
        if a.engine == Backend::Mongo {
            check(ui, &mut a.srv, "Use DNS SRV (MongoDB Atlas)");
            ui.weak("MongoDB requires a replica set.");
        }
        ui.horizontal(|ui| {
            if ui
                .add(ActionButton::new("Advanced").with_icon(if self.advanced {
                    Icon::Up
                } else {
                    Icon::Down
                }))
                .clicked()
            {
                self.advanced = !self.advanced;
            }
            ui.weak(format!("{}  ·  Verified TLS", a.database));
        });
        if self.advanced || self.separate {
            check(ui, &mut self.separate, "Use a separate encryption password");
            if self.separate {
                password(ui, &mut a.encryption, "Same password on every device");
            } else {
                a.encryption.zeroize();
            }
        }
        ui.weak(if self.separate {
            "Keep the encryption password separately. You need it on a new device."
        } else {
            "Your database password also decrypts your settings. Keep the original password or choose a separate one in Advanced."
        });
        ui.label(
            RichText::new("HopTerm checks for saved data before creating a new database.")
                .size(13.),
        );
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            let complete = !self.account.host.trim().is_empty()
                && !self.account.user.trim().is_empty()
                && !self.account.password.is_empty();
            if ui
                .add_enabled_ui(complete, |ui| confirm(ui, "Connect", Icon::Play))
                .inner
                .clicked()
                && let Err(e) = self.connect()
            {
                self.error = Some(e);
            }
            manual(ui)
        })
        .inner
    }
}

#[cfg(test)]
mod tests;
