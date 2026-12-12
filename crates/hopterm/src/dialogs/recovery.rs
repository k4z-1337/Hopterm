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

    pub(crate) fn resume_upload(&mut self, receipt: &Receipt) -> Result<()> {
        // Revalidate the exact receipt at the point of consent. A live
        // connection is never chosen just by name, profile ID or IP.
        if !self.interrupted().contains(receipt) {
            return Err("The transfer changed. Review the current list.");
        }
        let tab = &mut self.tabs[self.active];
        receipt.check(tab, &self.work.trust)?;
        tab.resume(receipt.clone());
        Ok(())
    }

    fn recovery_editor(&self, upload: &Receipt) -> Editor {
        let profile = self.work.hosts.iter().find(|p| upload.matches(p));
        let mut editor = Editor::new(profile.cloned().unwrap_or_else(|| {
            let mut p = Profile::default();
            p.address.host = upload.host.clone();
            p.address.port = upload.port;
            p.address.user = upload.user.clone();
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
        ui.heading("Interrupted uploads");
        ui.label("Choose a file to continue. HopTerm checks the server’s partial copy before sending the remaining bytes.");
        ui.weak(
            "Nothing resumes automatically. Choose Later to return here from Tools → Transfers.",
        );
        for item in items {
            rule(ui);
            ui.strong(format!(
                "{}@{}  ·  port {}",
                item.user, item.host, item.port
            ));
            ui.label(format!("From   {}", item.local.display()));
            ui.label(format!("To       {}", item.remote));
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
                    "Forget this recovery entry? The local file and any hidden server copy will stay in place.",
                );
                ui.monospace(format!(".hopterm-{}.part", item.token));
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
                    "The trusted key has changed or was removed. This upload is blocked.",
                );
            }
            let mut action = None;
            ui.push_id(item.token, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if trusted {
                        if item.available(&self.tabs[self.active]) {
                            if confirm(
                                ui,
                                &format!("Resume on tab #{}", self.tabs[self.active].id),
                                Icon::Play,
                            )
                            .clicked()
                            {
                                match self.resume_upload(&item) {
                                    Ok(()) => action = Some(Action::Show(Dialog::Transfers)),
                                    Err(reason) => self.tell(reason),
                                }
                            }
                        } else if let Some(i) = self.tabs.iter().position(|t| item.available(t)) {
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
