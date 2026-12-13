//! Confirm a copy across two pinned, open SFTP views without creating a local file.
use crate::{
    App,
    model::{Result, decode},
    session::Tab,
    style::{ActionButton, Icon, accent, confirm, rule, size},
};
use egui::{ComboBox, Key, Label, Margin, Modifiers, Popup, ScrollArea, TextEdit, Ui};
use hopterm_transfers::{Focus, Gesture, PendingUpload};
use std::collections::{HashMap, HashSet};

const CHANGED: &str = "A session or folder changed. Cancel and review the copy again.";
const STALE: &str = "The source files changed. Refresh the folder and select the files again.";
const OCCUPIED: &str = "A destination name already exists. Choose a different name or folder.";
const REGULAR: &str =
    "Choose 1 to 64 regular files. Folders and links cannot be copied between tabs.";
const NO_TARGET: &str = "Open another trusted SSH tab and wait for its file list before copying.";
mod compare;
pub use compare::{Compare, Comparison};
type CopyPath = (String, String, u64, Option<u64>);

pub struct Review {
    source: PendingUpload,
    destination: PendingUpload,
    files: Vec<File>,
    folder: String,
    name: String,
    error: Option<&'static str>,
    revisions: [u64; 2],
    notice: Option<String>,
}

struct File {
    name: String,
    size: u64,
    modified: Option<u64>,
}

pub(crate) fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 1024
        && !name.contains(['/', '\\'])
        && !name.chars().any(|c| c.is_control() || matches!(c,
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}'))
}

fn valid_folder(path: &str) -> bool {
    path.len() <= 8192
        && (path == "/"
            || path
                .strip_prefix('/')
                .is_some_and(|p| p.split('/').all(valid_name)))
}

fn available(app: &App, tab: &Tab) -> bool {
    let (Some(profile), Some(explorer), Some(key)) = (&tab.profile, &tab.files.explorer, &tab.key)
    else {
        return false;
    };
    let shown = explorer.destination();
    let c = &shown.connection;
    tab.trusted(&app.work)
        && tab.files.listing.is_none()
        && tab.files.error.is_none()
        && c.session_id == tab.id
        && c.host == profile.address.host
        && c.port == profile.address.port
        && c.account == profile.address.user
        && decode(key).ok() == Some(c.host_key_sha256)
        && shown.directory == tab.files.path
        && valid_folder(&shown.directory)
}

pub(crate) fn capture(app: &App, id: u64) -> Result<PendingUpload> {
    app.tabs
        .iter()
        .find(|t| t.id == id && available(app, t))
        .and_then(|t| t.files.explorer.as_ref())
        .and_then(|x| x.begin(Gesture::Chooser, Focus::Files).ok())
        .ok_or(CHANGED)
}

pub(crate) fn current<'a>(app: &'a App, view: &PendingUpload) -> Result<&'a Tab> {
    let id = view.destination().connection.session_id;
    app.tabs
        .iter()
        .find(|t| {
            t.id == id
                && available(app, t)
                && t.files
                    .explorer
                    .as_ref()
                    .is_some_and(|x| view.is_current(x))
        })
        .ok_or(CHANGED)
}

// One pass per folder, even when reviewing a full 64-file batch.
fn sources<'a, 'b>(
    tab: &'a Tab,
    names: impl Iterator<Item = &'b str>,
) -> Result<Vec<&'a hopterm_ssh::Entry>> {
    let mut wanted = HashMap::new();
    for (index, name) in names.enumerate() {
        if wanted.insert(name, index).is_some() {
            return Err(REGULAR);
        }
    }
    let mut found = vec![None; wanted.len()];
    for entry in &tab.files.entries {
        if let Some(&i) = wanted.get(entry.name.as_str())
            && (entry.is_link
                || entry.is_dir
                || !valid_name(&entry.name)
                || tab.files.child(&entry.name).len() > 8192
                || found[i].replace(entry).is_some())
        {
            return Err(REGULAR);
        }
    }
    found.into_iter().map(|entry| entry.ok_or(STALE)).collect()
}

fn revisions(from: &Tab, to: &Tab) -> [u64; 2] {
    [from.files.listing_revision, to.files.listing_revision]
}

fn label(tab: &Tab) -> String {
    format!("{}   ·   {}   ·   #{}", tab.name, tab.title(), tab.id)
}

fn bound_label(app: &App, view: &PendingUpload) -> String {
    current(app, view).map_or_else(
        |_| {
            let c = &view.destination().connection;
            format!(
                "{}@{}:{}   ·   #{}",
                c.account, c.host, c.port, c.session_id
            )
        },
        label,
    )
}

impl Review {
    pub fn new(app: &App, source: u64, names: Vec<String>) -> Result<Self> {
        if !(1..=64).contains(&names.len()) {
            return Err(REGULAR);
        }
        let source = capture(app, source)?;
        let tab = current(app, &source)?;
        let entries = sources(tab, names.iter().map(String::as_str))?;
        let files = names
            .into_iter()
            .zip(entries)
            .map(|(name, entry)| File {
                name,
                size: entry.size,
                modified: entry.modified,
            })
            .collect::<Vec<_>>();
        let target = app
            .split
            .and_then(|i| app.tabs.get(i))
            .into_iter()
            .chain(app.tabs.iter())
            .find(|other| other.id != tab.id && available(app, other))
            .ok_or(NO_TARGET)?;
        let destination = capture(app, target.id)?;
        Ok(Self {
            source,
            destination,
            folder: target.files.path.clone(),
            name: files[0].name.clone(),
            files,
            error: None,
            revisions: revisions(tab, target),
            notice: None,
        })
    }

    fn paths(&self, app: &App) -> Result<Vec<CopyPath>> {
        let from = current(app, &self.source)?;
        let to = current(app, &self.destination)?;
        if from.id == to.id || app.tabs.get(app.active).is_none_or(|t| t.id != from.id) {
            return Err(CHANGED);
        }
        let folder = self
            .folder
            .strip_suffix('/')
            .filter(|s| !s.is_empty() && *s != "/")
            .unwrap_or(&self.folder);
        if !valid_folder(folder) {
            return Err("Enter an absolute folder such as /srv/app without . or .. components.");
        }
        let mut paths = Vec::with_capacity(self.files.len());
        let source_files = sources(from, self.files.iter().map(|file| file.name.as_str()))?;
        let mut names = HashSet::new();
        for (expected, entry) in self.files.iter().zip(source_files) {
            if entry.size != expected.size || entry.modified != expected.modified {
                return Err(STALE);
            }
            let name = if self.files.len() == 1 {
                &self.name
            } else {
                &expected.name
            };
            if !valid_name(name) {
                return Err("Enter one file name without path separators.");
            }
            let source = from.files.child(&expected.name);
            let target = format!("{}/{name}", folder.trim_end_matches('/'));
            if target.len() > 8192 {
                return Err("The destination path is too long.");
            }
            if !names.insert(name.as_str()) || (from.title() == to.title() && source == target) {
                return Err(OCCUPIED);
            }
            paths.push((source, target, expected.size, expected.modified));
        }
        if folder == to.files.path
            && to
                .files
                .entries
                .iter()
                .any(|e| names.contains(e.name.as_str()))
        {
            return Err(OCCUPIED);
        }
        Ok(paths)
    }

    pub(crate) fn submit(&self, app: &mut App) -> Result<()> {
        let paths = self.paths(app)?;
        app.queue_relay(
            self.source.destination().connection.session_id,
            self.destination.destination().connection.session_id,
            paths,
        )
    }

    pub fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let source = self.source.destination().connection.session_id;
        let mut target = self.destination.destination().connection.session_id;
        let count = self.files.len();
        let total = self
            .files
            .iter()
            .fold(0u64, |total, f| total.saturating_add(f.size));
        let popup = Popup::is_any_open(ui.ctx());
        ui.horizontal(|ui| {
            ui.heading("Copy to server");
            ui.colored_label(
                accent(ui),
                format!(
                    "{count} {}   ·   {}",
                    if count == 1 { "file" } else { "files" },
                    size(total)
                ),
            );
        });
        ui.horizontal(|ui| {
            ui.strong("From");
            let origin = bound_label(app, &self.source);
            ui.add(Label::new(&origin).truncate()).on_hover_text(origin);
        });
        let path = &self.source.destination().directory;
        ui.add(Label::new(egui::RichText::new(path).monospace()).truncate())
            .on_hover_text(path);
        ScrollArea::vertical()
            .id_salt("copy-source")
            .max_height(84.)
            .show(ui, |ui| {
                for file in &self.files {
                    ui.add(
                        Label::new(format!("{}   ·   {}", file.name, size(file.size))).truncate(),
                    )
                    .on_hover_text(&file.name);
                }
            });
        rule(ui);
        ui.horizontal(|ui| {
            let prompt = ui.strong("To");
            let title = bound_label(app, &self.destination);
            ComboBox::from_id_salt("copy-tab")
                .selected_text(&title)
                .width(ui.available_width() - 1.)
                .truncate()
                .show_ui(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    for tab in app
                        .tabs
                        .iter()
                        .filter(|t| t.id != source && available(app, t))
                    {
                        ui.selectable_value(&mut target, tab.id, label(tab))
                            .on_hover_text(tab.title());
                    }
                })
                .response
                .labelled_by(prompt.id)
                .on_hover_text(title);
        });
        if target != self.destination.destination().connection.session_id {
            match capture(app, target) {
                Ok(view) => {
                    self.folder.clone_from(&view.destination().directory);
                    self.destination = view;
                    self.notice = None;
                    self.error = self.paths(app).err();
                }
                Err(e) => self.error = Some(e),
            }
        }
        let mut changed = false;
        egui::Grid::new("copy-paths").num_columns(2).show(ui, |ui| {
            for (title, value) in [("Folder", &mut self.folder), ("Save as", &mut self.name)]
                .into_iter()
                .take(if count == 1 { 2 } else { 1 })
            {
                let prompt = ui.label(title);
                changed |= ui
                    .add(
                        TextEdit::singleline(value)
                            .margin(Margin::symmetric(6, 5))
                            .desired_width(490.),
                    )
                    .labelled_by(prompt.id)
                    .changed();
                ui.end_row();
            }
        });
        if changed {
            self.notice = None;
            // Editing a destination cannot fix a stale or invalid source.
            if !matches!(self.error, Some(STALE | REGULAR)) {
                self.error = None;
            }
        }
        ui.weak("Files pass through this computer in memory. Existing files won’t be overwritten.");
        let ready = self.validate_refresh(app);
        if let Some(reason) = if ready { self.error } else { Some(CHANGED) } {
            ui.colored_label(ui.visuals().error_fg_color, reason);
        } else if let Some(notice) = &self.notice {
            ui.weak(notice);
        }
        let ready = ready && !matches!(self.error, Some(STALE | OCCUPIED | REGULAR | CHANGED));
        let keys = !popup && !Popup::is_any_open(ui.ctx());
        let (copy, cancel) = ui
            .horizontal(|ui| {
                let copy = ui
                    .add_enabled_ui(ready, |ui| confirm(ui, "Copy", Icon::Copy).clicked())
                    .inner;
                let cancel = ui.add(ActionButton::new("Cancel")).clicked();
                ui.weak(if cfg!(target_os = "macos") {
                    "⌘+Enter to copy"
                } else {
                    "Ctrl+Enter to copy"
                });
                (copy, cancel)
            })
            .inner;
        if cancel || keys && ui.input(|i| i.key_pressed(Key::Escape)) {
            return true;
        }
        if ready
            && (copy || keys && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)))
        {
            match self.submit(app) {
                Ok(()) => return true,
                Err(e) => self.error = Some(e),
            }
        }
        false
    }

    fn validate_refresh(&mut self, app: &App) -> bool {
        let (Ok(from), Ok(to)) = (current(app, &self.source), current(app, &self.destination))
        else {
            return false;
        };
        let current = revisions(from, to);
        if current != self.revisions {
            self.revisions = current;
            self.error = self.paths(app).err();
            self.notice =
                Some("Folders refreshed. The selected source metadata is unchanged.".into());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::Profile,
        session::{Listing, State},
    };
    use hopterm_ssh::Entry;
    use hopterm_transfers::{Connection, Explorer};

    pub(super) fn workspace(ctx: &egui::Context) -> App {
        let mut app = App::open(ctx, None);
        for (id, name, folder) in [
            (1, "source", "/srv"),
            (2, "other", "/"),
            (3, "split", "/logs"),
        ] {
            let mut tab = Tab::empty(id, name.into());
            let mut profile = Profile::default();
            profile.address.host = name.into();
            profile.address.user = "ops".into();
            let fingerprint = format!("SHA256:{}", "A".repeat(43));
            app.work
                .trust
                .insert(profile.address.endpoint(), fingerprint.clone());
            tab.state = State::Live;
            tab.profile = Some(profile);
            tab.key = Some(fingerprint);
            tab.files.path = folder.into();
            let conn = Connection {
                session_id: id,
                generation: 1,
                account: "ops".into(),
                host: name.into(),
                port: 22,
                host_key_sha256: [0; 32],
            };
            tab.files.explorer = Some(Explorer::new(conn, folder).unwrap());
            app.add(tab);
        }
        app.tabs[0].files.entries = ["a.log", "b.log", "docs", "link"]
            .into_iter()
            .map(|name| Entry {
                name: name.into(),
                is_dir: name == "docs",
                is_link: name == "link",
                size: 42,
                modified: Some(17),
            })
            .collect();
        app.select(0);
        app.split = Some(2);
        app
    }

    fn review(app: &App) -> Review {
        Review::new(app, 1, vec!["a.log".into()]).unwrap()
    }

    #[test]
    fn split_is_preferred_and_single_file_can_be_renamed() {
        let mut app = workspace(&egui::Context::default());
        let mut r = review(&app);
        assert_eq!(r.destination.destination().connection.session_id, 3);
        assert_eq!(r.folder, "/logs");
        r.folder = "/srv/archive/".into();
        r.name = "測試 01.log".into();
        assert_eq!(
            r.paths(&app).unwrap(),
            vec![(
                "/srv/a.log".into(),
                "/srv/archive/測試 01.log".into(),
                42,
                Some(17)
            )]
        );
        app.tabs[2].state = State::Closed;
        assert!(r.paths(&app).is_err());
        let r = Review::new(&app, 1, vec!["a.log".into(), "b.log".into()]).unwrap();
        assert_eq!(r.paths(&app).unwrap()[1].1, "/b.log");
        app.tabs[1].files.listing = Some(Listing::Refresh);
        assert!(Review::new(&app, 1, vec!["a.log".into()]).is_err());
    }

    #[test]
    fn stale_metadata_and_known_conflicts_block_the_entire_batch() {
        let mut app = workspace(&egui::Context::default());
        let r = Review::new(&app, 1, vec!["a.log".into(), "b.log".into()]).unwrap();
        app.tabs[0].files.entries[1].size = 43;
        assert_eq!(r.paths(&app), Err(STALE));
        app.tabs[0].files.entries[1].size = 42;
        app.tabs[0].files.entries[1].modified = None;
        assert_eq!(r.paths(&app), Err(STALE));
        app.tabs[0].files.entries[1].modified = Some(17);
        let conflict = app.tabs[0].files.entries[1].clone();
        app.tabs[2].files.entries.push(conflict);
        assert!(r.paths(&app).is_err());
        app.tabs[2].files.entries.clear();
        app.tabs[0].files.entries[1].is_link = true;
        assert!(r.paths(&app).is_err());
        assert!(app.tabs.iter().all(|t| t.files.jobs.is_empty()));
    }

    #[test]
    fn reject_ambiguous_selections_names_and_targets() {
        let app = workspace(&egui::Context::default());
        for names in [
            vec![],
            vec!["link"],
            vec!["docs"],
            vec!["missing"],
            vec!["a.log", "a.log"],
            vec!["a.log"; 65],
        ] {
            assert!(Review::new(&app, 1, names.into_iter().map(str::to_owned).collect()).is_err());
        }
        let mut r = review(&app);
        for path in [
            "relative",
            "//",
            "/./test",
            "/a//b",
            "/dir/..",
            "/bad\\name",
            "/\u{202e}",
        ] {
            r.folder = path.into();
            assert!(r.paths(&app).is_err());
        }
        r.folder = "/".into();
        for name in [
            "",
            ".",
            "..",
            "other/path",
            "evil\nname",
            "\\escape",
            "\u{2066}x",
        ] {
            r.name = name.into();
            assert!(r.paths(&app).is_err());
        }
    }

    #[test]
    fn tab_switch_folder_round_trip_and_key_changes_revoke_review() {
        let mut app = workspace(&egui::Context::default());
        let r = review(&app);
        app.select(1);
        app.select(0);
        assert_eq!(r.paths(&app), Err(CHANGED));
        let r = review(&app);
        let viewer = app.tabs[2].files.explorer.as_mut().unwrap();
        viewer.browse("/other").unwrap();
        viewer.browse("/logs").unwrap();
        assert_eq!(r.paths(&app), Err(CHANGED));
        let r = review(&app);
        app.work.trust.clear();
        assert_eq!(r.paths(&app), Err(CHANGED));
    }

    #[test]
    fn keyboard_copy_checks_the_preview_and_escape_cancels() {
        use egui::{Event, RawInput, Rect, vec2};

        let ctx = egui::Context::default();
        let mut app = workspace(&ctx);
        let mut draft = review(&app);
        draft.name = "..".into();
        app.dialog = Some(crate::Dialog::Relay(Box::new(draft)));
        let frame = |app: &mut App, key, modifiers| {
            let events = match key {
                None => Vec::new(),
                Some(key) => vec![Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    physical_key: None,
                }],
            };
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(860., 560.))),
                    events,
                    modifiers,
                    ..Default::default()
                },
                |ctx| app.dialogs(ctx),
            )
        };
        for _ in 0..4 {
            frame(&mut app, None, Modifiers::NONE);
        }
        let output = frame(&mut app, Some(Key::Enter), Modifiers::COMMAND);
        let Some(crate::Dialog::Relay(r)) = &app.dialog else {
            panic!("invalid selection submitted")
        };
        assert!(r.error.is_some());
        let visible = output
            .shapes
            .into_iter()
            .filter_map(|s| {
                let egui::Shape::Text(t) = s.shape else {
                    return None;
                };
                let rect = Rect::from_min_size(t.pos, t.galley.size());
                s.clip_rect
                    .expand(1.)
                    .contains_rect(rect)
                    .then(|| t.galley.text().to_owned())
            })
            .collect::<HashSet<_>>();
        for label in ["Copy", "Cancel", "Folder", "Save as", "Copy to server"] {
            assert!(visible.contains(label), "Missing or clipped {label}");
        }
        frame(&mut app, Some(Key::Escape), Modifiers::NONE);
        assert!(app.dialog.is_none());
        assert!(app.tabs.iter().all(|t| t.files.jobs.is_empty()));
    }
}
