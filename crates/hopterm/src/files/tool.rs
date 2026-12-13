//! One inspected item and one pinned SFTP destination for the entire dialog.
//! Responses are delivered privately, including when the editor is offscreen.
use super::{Request, option};
use crate::{App, model::Result, relay, session::Tab, style::*};
use egui::*;
use hopterm_ssh::{Entry, FileAction, FileReply, FileSnapshot, MAX_TEXT_BYTES, TextEncoding};
use hopterm_transfers::PendingUpload;
use std::{sync::mpsc, time::Duration};

mod text;
use text::Editor;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Create,
    Edit,
    Permissions,
    Delete,
}

impl Kind {
    fn editing(self) -> bool {
        matches!(self, Self::Create | Self::Edit)
    }
}

pub(super) fn options(ui: &mut Ui, entry: &Entry, request: &mut Option<Request>) {
    for (kind, label, shortcut) in [
        (Kind::Edit, "Edit text…", "F4"),
        (Kind::Permissions, "Permissions…", "Alt+Enter"),
        (Kind::Delete, "Delete…", "Del"),
    ] {
        let enabled = !entry.is_link && (kind != Kind::Edit || !entry.is_dir);
        if option(ui, enabled, label, shortcut) {
            *request = Some(Request::Tool(kind, Some(entry.name.clone())));
        }
    }
}

pub struct Tool {
    kind: Kind,
    bound: PendingUpload,
    entry: Option<Entry>,
    file: Option<FileSnapshot>,
    pending: Option<mpsc::Receiver<Result<FileReply>>>,
    editor: Editor,
    mode: u32,
    error: Option<&'static str>,
}

impl Tool {
    pub fn open(app: &App, id: u64, kind: Kind, name: Option<String>) -> Result<Self> {
        let bound = relay::capture(app, id)?;
        let tab = relay::current(app, &bound)?;
        let mut tool = Self {
            kind,
            bound,
            entry: None,
            file: None,
            pending: None,
            editor: Editor::default(),
            mode: 0,
            error: None,
        };
        if kind == Kind::Create {
            tool.editor.copy_name = Some(String::new());
            return Ok(tool);
        }
        let name = name.ok_or("Choose a single item.")?;
        let mut items = tab.files.entries.iter().filter(|e| e.name == name);
        let entry = items.next().ok_or("Refresh the folder and try again.")?;
        if items.next().is_some() || entry.is_link || !relay::valid_name(&name) {
            return Err("Select a regular file or a folder without links.");
        }
        if kind == Kind::Edit && (entry.is_dir || entry.size > MAX_TEXT_BYTES as u64) {
            return Err("Choose a text file up to 256 KiB.");
        }
        tool.entry = Some(entry.clone());
        tool.submit(
            tab,
            FileAction::Inspect {
                parent: tab.files.path.clone(),
                entry: entry.clone(),
                read_text: kind == Kind::Edit,
            },
        );
        Ok(tool)
    }

    pub fn width(&self, ctx: &Context) -> f32 {
        if self.kind.editing() {
            (ctx.content_rect().width() - 96.).clamp(440., 910.)
        } else {
            454.
        }
    }

    fn submit(&mut self, tab: &Tab, action: FileAction) {
        let (cmd, reply) = action.request();
        self.pending = Some(reply);
        self.error = None;
        tab.send(cmd);
    }

    fn poll(&mut self, ui: &Ui, app: &mut App) -> bool {
        let Some(reply) = &self.pending else {
            return false;
        };
        let result = reply.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            ui.ctx().request_repaint_after(Duration::from_millis(65));
            return false;
        }
        self.pending = None;
        let id = self.bound.destination().connection.session_id;
        match result {
            Ok(Ok(FileReply::Inspected(snapshot))) => {
                self.mode = snapshot.permissions();
                self.editor.load_file(&snapshot);
                self.file = Some(snapshot);
            }
            Ok(Ok(FileReply::Changed)) => {
                if let Some(tab) = app.tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.refresh();
                }
                app.tell(match self.kind {
                    Kind::Edit | Kind::Create => "Saved on server.",
                    Kind::Permissions => "Permissions updated.",
                    Kind::Delete => "Removed from server.",
                });
                return true;
            }
            Ok(Err(error)) => self.error = Some(error),
            Err(_) => {
                self.error = Some("Connection closed. Verify the server item before retrying.")
            }
        }
        false
    }

    pub fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let close = self.poll(ui, app) || self.contents(ui, app);
        if close {
            self.editor.clear_history(ui.ctx());
        }
        close
    }

    fn contents(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let d = self.bound.destination();
        let c = &d.connection;
        let tab = relay::current(app, &self.bound).ok().filter(|tab| {
            app.tabs
                .get(app.active)
                .is_some_and(|active| active.id == tab.id)
        });
        let available = tab.is_some() && self.pending.is_none();
        let heading = match self.kind {
            Kind::Edit if self.editor.preview_only => "View remote file",
            Kind::Edit => "Edit remote file",
            Kind::Create => "New remote text file",
            Kind::Permissions => "Permissions",
            Kind::Delete => "Delete from server?",
        };
        ui.horizontal_wrapped(|ui| {
            ui.heading(heading);
            ui.weak(format!(
                "{}@{}:{}   ·   tab #{}",
                c.account, c.host, c.port, c.session_id
            ));
        });
        let path = match &self.entry {
            Some(entry) => format!("{}/{}", d.directory.trim_end_matches('/'), entry.name),
            None => d.directory.clone(),
        };
        ui.add(Label::new(RichText::new(path).monospace()).wrap());
        rule(ui);

        if let Some(error) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        } else if tab.is_none() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "The connection or folder changed. Copy any edits before closing.",
            );
        }
        if self.pending.is_some() || (self.file.is_none() && self.kind != Kind::Create) {
            let reading = self.file.is_none() && self.kind != Kind::Create;
            if self.pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if reading {
                        "Reading from server…"
                    } else {
                        "Waiting for the server to confirm…"
                    });
                });
            }
            if reading {
                return cancel(ui, "Close");
            }
            return false;
        }

        if self.kind.editing() {
            if let Some(file) = &mut self.file
                && file.encoding() == Some(TextEncoding::Latin1)
                && file.text().is_none()
            {
                ui.label("This file isn’t valid UTF-8. Only open it as ISO-8859-1 if you know it uses that encoding.");
                return ui
                    .horizontal_wrapped(|ui| {
                        if ui
                            .add(ActionButton::primary("Open as ISO-8859-1"))
                            .clicked()
                        {
                            file.open_latin1();
                            self.editor.load_file(file);
                            ui.ctx().request_repaint();
                        }
                        cancel(ui, "Close")
                    })
                    .inner;
            }
            let original = self.entry.as_ref().map(|e| e.name.as_str());
            let (close, save) = self.editor.show(ui, available, original);
            if close {
                return true;
            }
            if save && let Some(tab) = tab {
                let Some(text) = self.editor.encoded() else {
                    self.error = Some("Check the encoding, size and line endings before saving.");
                    return false;
                };
                let action = if let Some(name) = &self.editor.copy_name {
                    FileAction::Create {
                        parent: d.directory.clone(),
                        name: name.clone(),
                        text,
                        encoding: self.editor.encoding,
                    }
                } else if let Some(file) = &self.file {
                    FileAction::Save {
                        file: file.clone(),
                        text,
                    }
                } else {
                    return false;
                };
                self.submit(tab, action);
                ui.ctx().request_repaint();
            }
            return false;
        }

        let (Some(file), Some(entry)) = (&self.file, &self.entry) else {
            return true;
        };
        let identity = |n: Option<u32>| n.map(|id| id.to_string()).unwrap_or_else(|| "—".into());
        let item = if entry.is_dir {
            "Folder".into()
        } else {
            size(entry.size)
        };
        ui.weak(format!(
            "{item}   ·   UID {}   ·   GID {}   ·   Mode {:04o}",
            identity(file.uid()),
            identity(file.gid()),
            file.permissions()
        ));
        let change = if self.kind == Kind::Delete {
            ui.label(if entry.is_dir {
                "Only an empty folder can be deleted. This cannot be undone."
            } else {
                "The file will be permanently removed from this server. There is no recycle bin."
            });
            FileAction::Delete(file.clone())
        } else {
            permissions(ui, &mut self.mode);
            if file.permissions() > 0o777 {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "This item has special mode bits. Changing them here is disabled.",
                );
            } else if self.mode & 0o400 == 0 || (entry.is_dir && self.mode & 0o100 == 0) {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "The owner may lose access to this item.",
                );
            }
            FileAction::Permissions {
                file: file.clone(),
                mode: self.mode,
            }
        };
        let is_dir = entry.is_dir;
        let old_mode = file.permissions();
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            let clicked = ui
                .add_enabled_ui(available, |ui| {
                    if self.kind == Kind::Delete {
                        danger(
                            ui,
                            if is_dir {
                                "Delete empty folder"
                            } else {
                                "Delete file"
                            },
                        )
                        .clicked()
                    } else {
                        ui.add_enabled(
                            self.mode != old_mode && old_mode <= 0o777,
                            ActionButton::primary(&format!("Apply {:03o}", self.mode))
                                .with_icon(Icon::Check),
                        )
                        .clicked()
                    }
                })
                .inner;
            if clicked && let Some(tab) = tab {
                self.submit(tab, change);
                ui.ctx().request_repaint();
                return false;
            }
            cancel(ui, "Cancel")
        })
        .inner
    }
}

fn cancel(ui: &mut Ui, label: &str) -> bool {
    ui.add(ActionButton::new(label)).clicked() || ui.input(|i| i.key_pressed(Key::Escape))
}

fn permissions(ui: &mut Ui, mode: &mut u32) {
    Grid::new("remote-permissions")
        .spacing(vec2(20., 7.))
        .show(ui, |ui| {
            for label in ["", "Read", "Write", "Execute"] {
                ui.weak(label);
            }
            ui.end_row();
            for (who, shift) in [("Owner", 6), ("Group", 3), ("Others", 0)] {
                ui.strong(who);
                for (op, bit) in [("read", 4), ("write", 2), ("execute", 1)] {
                    let mask = bit << shift;
                    let mut on = *mode & mask != 0;
                    ui.push_id((who, op), |ui| {
                        if check(ui, &mut on, "")
                            .on_hover_text(format!("{who} · {op}"))
                            .changed()
                        {
                            *mode ^= mask;
                        }
                    });
                }
                ui.end_row();
            }
        });
    ui.horizontal_wrapped(|ui| {
        ui.weak("Presets");
        for p in [0o600, 0o644, 0o700, 0o755] {
            if ui
                .add(ActionButton::new(&format!("{p:o}")).selected(*mode == p))
                .clicked()
            {
                *mode = p;
            }
        }
    });
}
