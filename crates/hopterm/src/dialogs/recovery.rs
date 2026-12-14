use super::{Action, App, Dialog, Editor, Profile, rule, size, warn};
use crate::style::{ActionButton, Icon, action_button, confirm, danger};
use crate::{model::Result, uploads::Receipt};
use egui::{Key, ProgressBar, Ui};
use uuid::Uuid;

impl App {
    pub(crate) fn interrupted(&self) -> Vec<Receipt> {
        let Some(journal) = &self.journal else {
            return Vec::new();
        };
        let active: std::collections::HashSet<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.files.jobs.iter())
            .filter(|job| !job.done)
            .filter_map(|job| job.token)
            .collect();
        journal
            .all()
            .into_iter()
            .filter(|item| !active.contains(&item.token))
            .collect()
    }

    pub(crate) fn resume_transfer(&mut self, receipt: &Receipt, verify_remote: bool) -> Result<()> {
        // Revalidate the exact receipt at the point of consent. A live
        // connection is never chosen just by name, profile ID or IP.
        if !self.interrupted().contains(receipt) {
            return Err("The transfer changed. Review the current list.");
        }
        let tab = &mut self.tabs[self.active];
        receipt.check(tab, &self.work.trust)?;
        tab.resume(receipt.clone(), verify_remote);
        Ok(())
    }

    fn recovery_editor(&self, item: &Receipt) -> Editor {
        let profile = self.work.hosts.iter().find(|p| item.matches(p));
        let mut editor = Editor::new(profile.cloned().unwrap_or_else(|| {
            let mut p = Profile::default();
            p.address.host = item.host.clone();
            p.address.port = item.port;
            p.address.user = item.user.clone();
            p
        }));
        editor.save = profile.is_some();
        editor.show_recovery = true;
        editor
    }

    pub(super) fn recovery(&mut self, ui: &mut Ui, remove: &mut Option<Uuid>) -> Action {
        let items = self.interrupted();
        if items.is_empty() {
            return Action::Close;
        }
        ui.heading("Resume transfers");
        ui.label("Check the account and both paths. HopTerm verifies each partial file before continuing.");
        ui.weak(
            "Uploads resume on their own when you reconnect to the same server. Downloads wait here. Choose Later to return from Tools → Transfers.",
        );
        for item in items {
            rule(ui);
            let download = item.download_sha256.is_some();
            let direction = if download { "Download" } else { "Upload" };
            ui.strong(format!(
                "{direction}  ·  {}@{}  ·  port {}",
                item.user, item.host, item.port
            ));
            let local = item.local.display().to_string();
            let (from, to) = if download {
                (&item.remote, &local)
            } else {
                (&local, &item.remote)
            };
            ui.label(format!("From   {from}"));
            ui.label(format!("To       {to}"));
            ui.weak(&item.fingerprint);
            ui.add(
                ProgressBar::new(item.bytes as f32 / item.total.max(1) as f32)
                    .corner_radius(3.)
                    .text(format!(
                        "Last recorded  ·  {} of {}",
                        size(item.bytes),
                        size(item.total)
                    )),
            );
            if *remove == Some(item.token) {
                warn(
                    ui,
                    "Forget this recovery entry? The original and any partial copy will stay in place.",
                );
                let partial = format!(".hopterm-{}.part", item.token);
                if download {
                    ui.monospace(item.local.with_file_name(partial).display().to_string());
                } else {
                    ui.monospace(partial);
                }
                if danger(ui, "Forget entry").clicked() {
                    if let Some(journal) = &self.journal
                        && let Err(e) = journal.forget(item.token)
                    {
                        self.tell(e);
                    }
                    *remove = None;
                    return Action::Stay;
                }
                if ui.add(ActionButton::new("Keep entry")).clicked() {
                    *remove = None;
                }
                continue;
            }
            let trusted = self.work.trust.get(&item.endpoint()) == Some(&item.fingerprint);
            if !trusted {
                warn(
                    ui,
                    "The trusted key has changed or was removed. This transfer is blocked.",
                );
            }
            let mut action = None;
            // A connection can become ready mid-click. A press on Connect
            // or Switch must never count as consent to resume a transfer.
            let ready = item.available(&self.tabs[self.active]);
            let target = if ready {
                Some(self.active)
            } else {
                self.tabs.iter().position(|t| item.available(t))
            };
            let controls = (item.token, trusted, ready, target.map(|i| self.tabs[i].id));
            let id = ui.id().with(("verify-download", item.token));
            ui.push_id(controls, |ui| {
                let mut verify_remote = false;
                if download && item.bytes > 0 && trusted && ready {
                    verify_remote = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                    if crate::style::check(ui, &mut verify_remote, "Recheck saved bytes on server").changed() {
                        ui.data_mut(|d| d.insert_temp(id, verify_remote));
                    }
                    ui.weak(if verify_remote {
                        "Reads the saved portion over SSH again and stops if the contents differ."
                    } else {
                        "Use for stable files. Size and time checks can miss a rewrite. Recheck if unsure."
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if trusted {
                        if ready {
                            if confirm(
                                ui,
                                &format!("Resume on tab #{}", self.tabs[self.active].id),
                                Icon::Play,
                            )
                            .clicked()
                            {
                                match self.resume_transfer(&item, verify_remote) {
                                    Ok(()) => action = Some(Action::Show(Dialog::Transfers)),
                                    Err(reason) => self.tell(reason),
                                }
                            }
                        } else if let Some(i) = target {
                            if confirm(
                                ui,
                                &format!("Switch to tab #{}", self.tabs[i].id),
                                Icon::Next,
                            )
                            .clicked()
                            {
                                self.select(i);
                            }
                        } else if confirm(ui, "Connect…", Icon::Terminal).clicked() {
                            action = Some(Action::Show(Dialog::Editor(Box::new(
                                self.recovery_editor(&item),
                            ))));
                        }
                    }
                    if action_button(ui, "Forget…", Icon::Trash).clicked() {
                        *remove = Some(item.token);
                    }
                })
            });
            if let Some(a) = action {
                return a;
            }
        }
        rule(ui);
        if ui.add(ActionButton::new("Later")).clicked() || ui.input(|i| i.key_pressed(Key::Escape))
        {
            Action::Close
        } else {
            Action::Stay
        }
    }
}
