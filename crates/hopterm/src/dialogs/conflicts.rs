//! Dropped uploads start at once. A name that already exists on the server
//! asks Replace or Skip, unless the person told HopTerm to remember a choice.
//! Interrupted uploads resume on their own when the same server reconnects.
use super::{Action, App, Dialog, rule};
use crate::{
    files,
    session::{Direction, State},
    style::{ActionButton, Icon, check, confirm},
    upload_prefs::OnExisting,
};
use egui::{Key, ScrollArea, Ui};
use std::collections::HashSet;
use uuid::Uuid;

const SKIPPED: &str = "Skipped. A file with this name already exists.";
const NOT_REPLACED: &str = "Not replaced. Reconnect and upload it again.";

impl App {
    /// Recovery records that no tab is running right now.
    pub(crate) fn idle_uploads(&self) -> HashSet<Uuid> {
        self.interrupted().iter().map(|item| item.token).collect()
    }

    pub(crate) fn upload_dropped(&mut self, review: files::Review) {
        let idle = self.idle_uploads();
        let replace = self.upload_prefs.on_existing == OnExisting::Replace;
        let t = &mut self.tabs[self.active];
        if !t.trusted(&self.work) {
            return self.tell("Host trust changed. Reconnect before uploading.");
        }
        if let Err(e) = review.submit(t, replace, &idle) {
            self.tell(e);
        }
    }

    /// Resume every interrupted upload that belongs to this freshly connected
    /// tab. Each partial file is checked byte for byte before it continues.
    pub(crate) fn resume_uploads(&mut self, i: usize) {
        let items = self.interrupted();
        let t = &mut self.tabs[i];
        let mut resumed = 0;
        for item in items {
            if item.direction() == Direction::Upload && item.check(t, &self.work.trust).is_ok() {
                t.resume(item, false);
                resumed += 1;
            }
        }
        match resumed {
            0 => {}
            1 => self.tell("Resuming an interrupted upload."),
            n => self.tell(format!("Resuming {n} interrupted uploads.")),
        }
    }

    /// Gather uploads that met an existing file and apply the saved choice.
    pub(crate) fn collect_conflicts(&mut self) {
        let choice = self.upload_prefs.on_existing;
        for t in &mut self.tabs {
            for job in std::mem::take(&mut t.files.conflicts) {
                self.conflicts.push((t.id, job));
            }
        }
        if self.conflicts.is_empty() {
            return;
        }
        match choice {
            OnExisting::Ask => {
                if self.dialog.is_none() {
                    self.dialog = Some(Dialog::Replace(false));
                }
            }
            OnExisting::Replace => self.settle_conflicts(true),
            OnExisting::Skip => self.settle_conflicts(false),
        }
    }

    fn settle_conflicts(&mut self, replace: bool) {
        let idle = self.idle_uploads();
        for (tab, id) in std::mem::take(&mut self.conflicts) {
            let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) else {
                continue;
            };
            let Some(at) = t.files.jobs.iter().position(|j| j.id == id && j.done) else {
                continue;
            };
            if !replace {
                t.files.jobs[at].error = Some(SKIPPED.into());
            } else if t.state != State::Live || !t.trusted(&self.work) {
                t.files.jobs[at].error = Some(NOT_REPLACED.into());
            } else {
                let job = t.files.jobs.remove(at);
                t.upload(job.local, job.remote, true, &idle);
            }
        }
    }

    fn conflict_names(&self) -> Vec<String> {
        self.conflicts
            .iter()
            .filter_map(|(tab, id)| {
                let t = self.tabs.iter().find(|t| t.id == *tab)?;
                t.files
                    .jobs
                    .iter()
                    .find(|j| j.id == *id)
                    .map(|j| j.remote.clone())
            })
            .collect()
    }

    pub(super) fn replace_dialog(&mut self, ui: &mut Ui, remember: &mut bool) -> Action {
        let names = self.conflict_names();
        if names.is_empty() {
            self.conflicts.clear();
            return Action::Close;
        }
        ui.heading(if names.len() == 1 {
            "Replace existing file?"
        } else {
            "Replace existing files?"
        });
        ui.label(if names.len() == 1 {
            "A file with this name is already on the server."
        } else {
            "Files with these names are already on the server."
        });
        rule(ui);
        ScrollArea::vertical()
            .id_salt("existing-uploads")
            .max_height(140.)
            .show(ui, |ui| {
                for name in &names {
                    ui.monospace(name);
                }
            });
        rule(ui);
        check(ui, remember, "Remember my choice");
        ui.weak("You can change this later in Settings → General.");
        let mut choice = None;
        ui.horizontal_wrapped(|ui| {
            if confirm(ui, "Replace", Icon::Upload).clicked() {
                choice = Some(true);
            }
            if ui.add(ActionButton::new("Skip")).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape))
            {
                choice = Some(false);
            }
        });
        let Some(replace) = choice else {
            return Action::Stay;
        };
        if *remember {
            let saved = if replace {
                OnExisting::Replace
            } else {
                OnExisting::Skip
            };
            if let Err(e) = self.upload_prefs.set(saved) {
                self.tell(e);
            }
        }
        self.settle_conflicts(replace);
        Action::Close
    }

    pub(super) fn upload_setting(&mut self, ui: &mut Ui) {
        let current = self.upload_prefs.on_existing;
        ui.horizontal_wrapped(|ui| {
            for choice in OnExisting::ALL {
                if ui
                    .add(ActionButton::new(choice.label()).selected(current == choice))
                    .clicked()
                    && choice != current
                    && let Err(e) = self.upload_prefs.set(choice)
                {
                    self.tell(e);
                }
            }
        });
    }
}
