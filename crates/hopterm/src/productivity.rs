//! Terminal tools live on this device. Macros have no stored target or
//! approval, and the app never records keystrokes, host logins or agent input.
mod clipboard;
mod detached;
mod display;
mod macros;
mod transcript;

use crate::{App, Dialog, State, Tab, actions::CommandId, model::Result, style::rule};
use egui::{Context, Key, Popup, Ui};
use hopterm_terminal::Highlight;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Library {
    macros: Vec<macros::Script>,
    display: display::Preferences,
}

const DAMAGED: &str = "Cannot read terminal-tools.json. Check the file before saving.";
/// Holds `{"plain":true}` while Smart colors are off. Older versions ignore it.
const COLORS: &str = "terminal-colors.json";
const FAILED: &str = "Could not save terminal-tools.json. Your previous settings are unchanged.";
const LIMIT: usize = 1024 * 1024;

pub struct Tools {
    library: Library,
    path: Result<PathBuf>,
    rules: Arc<[Highlight]>,
    detached: std::collections::BTreeSet<u64>,
}

impl Library {
    fn read(path: &Path) -> Result<Self> {
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() && m.len() <= LIMIT as u64 => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            _ => return Err(DAMAGED),
        }
        let mut raw = Vec::new();
        fs::File::open(path)
            .and_then(|f| f.take(LIMIT as u64 + 1).read_to_end(&mut raw))
            .map_err(|_| DAMAGED)?;
        if raw.len() > LIMIT {
            return Err(DAMAGED);
        }
        serde_json::from_slice(&raw).map_err(|_| DAMAGED)
    }

    fn validate(&self) -> Result<Arc<[Highlight]>> {
        macros::check_library(&self.macros)?;
        self.display.compile()
    }
}

impl Tools {
    pub fn open(dir: Option<&Path>) -> Self {
        let load = || {
            let path = dir.ok_or(DAMAGED)?.join("terminal-tools.json");
            let mut library = Library::read(&path)?;
            let rules = library.validate().map_err(|_| DAMAGED)?;
            let legacy = library.display.plain;
            library.display.plain |=
                fs::read(path.with_file_name(COLORS)).is_ok_and(|b| b == br#"{"plain":true}"#);
            let mut tools = Self {
                library,
                path: Ok(path),
                detached: Default::default(),
                rules,
            };
            // Move a 1.6.5 choice out of the shared file so 1.6.4 can read it.
            if legacy {
                let _ = tools.commit(tools.library.clone());
            }
            Ok(tools)
        };
        load().unwrap_or_else(|reason| Self {
            library: Library::default(),
            path: Err(reason),
            detached: Default::default(),
            rules: Arc::default(),
        })
    }

    pub fn smart_colors(&self) -> bool {
        self.library.display.smart_colors()
    }

    /// Save the Smart colors choice with the same file and rules as
    /// Highlight & scrolling. Open terminals follow on the next frame.
    pub fn save_smart_colors(&mut self, on: bool) -> Result<()> {
        let mut next = self.library.clone();
        next.display.set_smart_colors(on);
        self.commit(next)
    }

    fn commit(&mut self, library: Library) -> Result<()> {
        let path = self.path.as_ref().map_err(|&e| e)?;
        let rules = library.validate()?;
        let bytes = serde_json::to_vec(&library).map_err(|_| FAILED)?;
        if bytes.len() > LIMIT {
            return Err("Saved macros and rules are limited to 1 MiB.");
        }
        let write = |path: &Path, bytes: &[u8]| -> std::io::Result<()> {
            let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            file.write_all(bytes)?;
            file.as_file().sync_all()?;
            file.persist(path)?;
            Ok(())
        };
        let colors = path.with_file_name(COLORS);
        let save = || -> std::io::Result<()> {
            if library.display.plain {
                write(&colors, br#"{"plain":true}"#)?;
            } else if let Err(e) = fs::remove_file(&colors)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e);
            }
            write(path, &bytes)
        };
        save().map_err(|_| FAILED)?;
        self.library = library;
        self.rules = rules;
        Ok(())
    }
}

pub enum Panel {
    Clipboard(u64),
    Resources(u64),
    Macros(macros::Composer),
    Transcript(transcript::Transcript),
    Highlight(display::Editor),
}

impl App {
    pub fn open_terminal_tools(&mut self, command: CommandId) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.files_only {
            return;
        }
        let panel = match command {
            CommandId::Clipboard => Panel::Clipboard(tab.id),
            CommandId::Macros => Panel::Macros(macros::Composer::new(self, tab)),
            CommandId::Transcript => Panel::Transcript(transcript::Transcript::new(tab.id)),
            CommandId::Highlight => {
                Panel::Highlight(display::Editor::new(&self.productivity.library.display))
            }
            _ => return,
        };
        self.dialog = Some(Dialog::TerminalTools(Box::new(panel)));
    }

    pub fn terminal_tools(&mut self, ui: &mut Ui, panel: &mut Panel) -> bool {
        let cancel = !Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Escape));
        let close = match panel {
            Panel::Clipboard(id) => clipboard::show(ui, self, *id),
            Panel::Resources(id) => self.resource_panel(ui, *id),
            Panel::Macros(view) => view.show(ui, self),
            Panel::Transcript(view) => view.show(ui, self),
            Panel::Highlight(view) => view.show(ui, self),
        };
        close || cancel
    }

    pub fn sync_terminal_tools(&mut self, ctx: &Context) {
        self.draw_detached(ctx);
        let mut notice = None;
        let mut gesture = None;
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if tab.files_only {
                continue;
            }
            if tab.terminal.clipboard_requests() {
                if tab.state != State::Live || (tab.profile.is_some() && !tab.trusted(&self.work)) {
                    tab.terminal.allow_clipboard_requests(false);
                } else if tab.terminal.announce_offer() {
                    notice = Some(format!(
                        "Tab #{} · Review text in Tools → Clipboard requests.",
                        tab.id
                    ));
                }
            }
            let t = &mut tab.terminal;
            t.set_highlights(&self.productivity.rules);
            t.set_smart_colors(self.productivity.library.display.smart_colors());
            let scroll = t.take_user_scroll();
            if self.productivity.library.display.linked
                && scroll != 0
                && !self.productivity.detached.contains(&tab.id)
            {
                gesture = Some((i, scroll));
            }
            if t.has_log() {
                if tab.state != State::Live {
                    t.stop_log();
                }
                if let Some(result) = t.log_result() {
                    let msg = result.err().unwrap_or("Transcript saved.");
                    notice = Some(format!("Tab #{} · {msg}", tab.id));
                } else if !t.is_logging() {
                    ctx.request_repaint_after(Duration::from_millis(80));
                }
            }
        }
        if let Some((source, delta)) = gesture {
            let panes = self.visible_tabs();
            if panes.contains(&source) {
                for target in panes {
                    if target != source
                        && !self.tabs[target].files_only
                        && !self.productivity.detached.contains(&self.tabs[target].id)
                    {
                        self.tabs[target].terminal.follow_scroll(delta);
                    }
                }
                ctx.request_repaint();
            }
        }
        if let Some(text) = notice {
            self.tell(text)
        }
    }
}

const EXISTS: &str = "Choose a new filename. HopTerm never replaces an existing file.";
const WRITE: &str = "Could not write the file. Check the folder and available space.";

pub(crate) fn export(path: &Path, content: &str) -> Result<()> {
    let parent = path.parent().ok_or(WRITE)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| WRITE)?;
    file.write_all(content.as_bytes())
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| WRITE)?;
    file.persist_noclobber(path)
        .map_err(|e| match e.error.kind() {
            std::io::ErrorKind::AlreadyExists => EXISTS,
            _ => WRITE,
        })?;
    Ok(())
}

pub(crate) fn session_text(tab: &Tab) -> String {
    format!("#{}   {}   ·   {}", tab.id, tab.name, tab.title())
}

fn message(ui: &mut Ui, error: Option<&str>) {
    if let Some(reason) = error {
        ui.colored_label(ui.visuals().warn_fg_color, reason);
    }
    rule(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_fit_desktop_at_minimum_window_size() {
        let ctx = Context::default();
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::open(&ctx, Some(temp.path().to_owned()));
        let mut tab = Tab::empty(1, "fixture".into());
        tab.state = State::Live;
        tab.terminal.allow_clipboard_requests(true);
        tab.terminal.feed(b"\x1b]52;c;SGVsbG8=\x07");
        app.add(tab);
        app.productivity.library.display.preset();
        for (command, labels) in [
            (CommandId::Macros, &["Save", "Cancel", "Review input…"][..]),
            (
                CommandId::Transcript,
                &[
                    "Start recording…",
                    "Save scrollback…",
                    "Save selection…",
                    "Done",
                ],
            ),
            (
                CommandId::Highlight,
                &["Remove", "Add rule", "Apply", "Cancel"],
            ),
            (CommandId::Clipboard, &["Copy once", "Discard", "Done"]),
            (
                CommandId::ResourceDetails,
                &["Filesystem", "Network interface", "Export CSV…", "Done"],
            ),
        ] {
            if command == CommandId::ResourceDetails {
                let tab = &mut app.tabs[app.active];
                tab.profile = Some(Default::default());
                tab.samples.push_back(Default::default());
                app.resource_details();
            } else {
                app.open_terminal_tools(command);
            }
            let mut drawn = Vec::new();
            for _ in 0..5 {
                let frame = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(860., 560.),
                        )),
                        ..Default::default()
                    },
                    |ctx| app.dialogs(ctx),
                );
                drawn.clear();
                for shape in frame.shapes {
                    if let egui::Shape::Text(t) = shape.shape {
                        let text = egui::Rect::from_min_size(t.pos, t.galley.size());
                        if shape.clip_rect.expand(1.).contains_rect(text) {
                            drawn.push(t.galley.text().to_owned());
                        }
                    }
                }
            }
            for &label in labels {
                assert!(
                    drawn.iter().any(|s| s == label),
                    "missing or clipped {label}: {drawn:?}"
                );
            }
        }
    }

    #[test]
    fn damaged_library_is_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("terminal-tools.json");
        fs::write(&path, b"{broken").unwrap();
        let mut tools = Tools::open(Some(temp.path()));
        assert_eq!(tools.commit(Library::default()), Err(DAMAGED));
        assert_eq!(fs::read(&path).unwrap(), b"{broken");
    }
}
