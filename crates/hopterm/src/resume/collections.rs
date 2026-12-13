//! Saved collections always reopen fresh sessions, using the current saved
//! profiles and pins. Persistent-shell tokens belong only to crash recovery.
use super::{App, Item, Layout, store};
use crate::style::*;
use egui::*;
use std::{collections::BTreeMap, path::Path};

type Catalog = BTreeMap<String, Layout>;
const NAME: &str = "workspaces-v1.json";
const INVALID: &str = "Cannot read workspaces-v1.json. Your saved workspaces were left unchanged.";
fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= 60 && !s.contains(char::is_control)
}
fn valid(catalog: &Catalog) -> bool {
    catalog.len() <= 64
        && catalog.iter().all(|(name, l)| {
            valid_name(name)
                && l.valid()
                && !l.tabs.is_empty()
                && l.tabs
                    .iter()
                    .all(|t| !matches!(t, Item::Ssh { shell: Some(_), .. }))
        })
}
fn load(dir: &Path) -> Result<Catalog, &'static str> {
    let Some(data) = store::read_bytes(dir, NAME).map_err(|_| INVALID)? else {
        return Ok(Catalog::new());
    };
    let c = serde_json::from_slice(&data).map_err(|_| INVALID)?;
    valid(&c).then_some(c).ok_or(INVALID)
}
fn save(dir: &Path, previous: &Catalog, next: &Catalog) -> Result<(), &'static str> {
    if !valid(next) {
        return Err("Use up to 64 workspaces, 32 tabs each and 60 characters per name.");
    }
    if &load(dir)? != previous {
        return Err("Workspaces changed on disk. Reopen this dialog to refresh.");
    }
    let data = serde_json::to_vec(next).map_err(|_| INVALID)?;
    store::write_bytes(dir, NAME, &data, dir.join(NAME).exists())
}
pub(crate) struct Panel {
    catalog: Catalog,
    name: String,
    selected: Option<String>,
    error: Option<&'static str>,
    deleting: bool,
}
impl Panel {
    pub(crate) fn new(app: &App) -> Self {
        let loaded = app
            .recovery
            .dir
            .as_deref()
            .ok_or("Local storage is unavailable.")
            .and_then(load);
        let error = loaded.as_ref().err().copied();
        Self {
            catalog: loaded.unwrap_or_default(),
            name: String::new(),
            selected: None,
            error,
            deleting: false,
        }
    }
    fn update(&mut self, app: &App, next: Catalog) {
        let Some(dir) = app.recovery.dir.as_deref() else {
            return;
        };
        match save(dir, &self.catalog, &next) {
            Err(e) => self.error = Some(e),
            Ok(()) => {
                self.catalog = next;
                self.error = None;
                self.selected = None;
                self.name.clear();
                self.deleting = false;
            }
        }
    }
    pub(crate) fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        ui.heading("Saved workspaces");
        ui.label(
            "Save local folders, verified SSH and SFTP tabs, and pane positions on this computer.",
        );
        ui.weak(
            "Opens fresh sessions. Excludes commands, external clients and running tmux shells.",
        );
        let mut layout = Layout::capture(app);
        for tab in &mut layout.tabs {
            if let Item::Ssh { shell, .. } = tab {
                *shell = None;
            }
        }
        let ready = layout.valid()
            && !layout.tabs.is_empty()
            && layout
                .tabs
                .iter()
                .all(|t| matches!(t, Item::Local { .. }) || t.profile(&app.work).is_some());
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.name)
                    .hint_text("Workspace name")
                    .char_limit(60)
                    .desired_width(255.),
            );
            let name = self.name.trim().to_owned();
            if ui
                .add_enabled_ui(
                    ready && valid_name(&name) && !self.catalog.contains_key(&name),
                    |ui| action_button(ui, &format!("Save {} tabs", layout.tabs.len()), Icon::Save),
                )
                .inner
                .clicked()
            {
                let mut next = self.catalog.clone();
                next.insert(name, layout);
                self.update(app, next);
            }
        });
        if self.catalog.contains_key(self.name.trim()) {
            ui.weak("Choose a new name to keep the existing workspace.");
        }
        rule(ui);
        ScrollArea::vertical().max_height(130.).show(ui, |ui| {
            for (name, layout) in &self.catalog {
                if row(
                    ui,
                    "folder",
                    name,
                    &format!("{} tabs", layout.tabs.len()),
                    self.selected.as_ref() == Some(name),
                )
                .clicked()
                {
                    self.selected = Some(name.clone());
                    self.deleting = false;
                }
            }
            if self.catalog.is_empty() {
                ui.weak("No saved workspaces yet.");
            }
        });
        let mut close = false;
        if let Some(name) = self.selected.clone() {
            let l = &self.catalog[&name];
            ScrollArea::vertical()
                .id_salt("preview")
                .max_height(100.)
                .show(ui, |ui| {
                    for tab in &l.tabs {
                        match tab {
                            Item::Local { start } => ui.label(
                                start
                                    .as_ref()
                                    .map_or_else(|| "Local".into(), |p| p.display().to_string()),
                            ),
                            Item::Ssh {
                                target, files_only, ..
                            } => ui.label(format!(
                                "{}   {}",
                                if tab.profile(&app.work).is_none() {
                                    "Skip"
                                } else if *files_only {
                                    "SFTP"
                                } else {
                                    "SSH"
                                },
                                target
                            )),
                        };
                    }
                });
            ui.horizontal_wrapped(|ui| {
                if self.deleting {
                    ui.label(format!("Forget {name}?"));
                    if danger(ui, "Forget").clicked() {
                        let mut next = self.catalog.clone();
                        next.remove(&name);
                        self.update(app, next);
                    }
                    if action_button(ui, "Cancel", Icon::Back).clicked() {
                        self.deleting = false;
                    }
                } else {
                    if confirm(ui, "Open in new tabs", Icon::Play).clicked() {
                        app.restore_layout(ui.ctx(), &self.catalog[&name]);
                        close = true;
                    }
                    if action_button(ui, "Remove…", Icon::Trash).clicked() {
                        self.deleting = true;
                    }
                }
            });
        }
        if let Some(err) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, err);
        }
        close || action_button(ui, "Close", Icon::Close).clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collections_preserve_modes_and_never_replace_unreadable_data() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let file = dir.join(NAME);
        let mut layout = Layout::default();
        layout.tabs.push(Item::Ssh {
            profile: uuid::Uuid::new_v4(),
            target: "test@host:22".into(),
            fingerprint: format!("SHA256:{}", "A".repeat(43)),
            shell: None,
            pinned: None,
            files_only: true,
        });
        let original = Catalog::from([("Staging".into(), layout.clone())]);
        save(dir, &Catalog::new(), &original).unwrap();
        assert!(load(dir).unwrap() == original);
        if let Item::Ssh { shell, .. } = &mut layout.tabs[0] {
            *shell = Some(uuid::Uuid::new_v4())
        }
        assert!(!valid(&Catalog::from([("Staging".into(), layout)])));
        std::fs::write(&file, "corrupt").unwrap();
        assert!(save(dir, &original, &Catalog::new()).is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "corrupt");
    }
}
