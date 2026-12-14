use crate::{
    chrome::{bold, icon, keycap, silver},
    model::Result,
    session::{Direction, Files, Listing, State, Tab},
    style::*,
};
use egui::*;
use hopterm_transfers::{Focus, Gesture, Offer, PendingUpload};
use std::path::{Path, PathBuf};

mod keyboard;
mod tool;
use keyboard::{Action, ROW};
pub use tool::{Kind, Tool};

pub struct Review {
    pub tab: u64,
    pub pending: PendingUpload,
    pub paths: Vec<PathBuf>,
}
impl Review {
    pub fn submit(
        self,
        t: &mut Tab,
        replace: bool,
        idle: &std::collections::HashSet<uuid::Uuid>,
    ) -> Result<()> {
        let x = t.files.explorer.as_ref().ok_or("Explorer closed")?;
        let folder = &self.pending.destination().directory;
        let current = &x.destination().directory;
        // A same-path refresh can remove a hovered child or replace it with a link.
        let still_here = current == folder
            || t.files.entries.iter().any(|entry| {
                entry.is_dir && !entry.is_link && t.files.child(&entry.name) == *folder
            });
        if t.id != self.tab
            || t.state != State::Live
            || t.files.listing.is_some()
            || current != &t.files.path
            || !still_here
        {
            return Err("Destination changed. Check the active folder and try again.");
        }
        let plan = self
            .pending
            .finish(x, Focus::Files, Offer::NativeFiles(self.paths))
            .map_err(|_| "Folder changed or invalid files. Review names and try again.")?;
        if plan.items().len() + t.files.count() > 64 {
            return Err("Queue up to 64 transfers at a time.");
        }
        for i in plan.items() {
            t.upload(i.local.clone(), i.remote.clone(), replace, idle);
        }
        Ok(())
    }
}
pub enum Request {
    Upload(Review),
    Notice(String),
    Transfers,
    Manage(Option<String>),
    Tool(Kind, Option<String>),
    Compare,
    Relay(Vec<String>),
}
fn offer(
    t: &Tab,
    gesture: Gesture<'_>,
    read: impl FnOnce() -> Result<Vec<PathBuf>>,
) -> Option<Request> {
    let x = t.files.explorer.as_ref()?;
    let Ok(pending) = x.begin(gesture, Focus::Files) else {
        return Some(Request::Notice("Invalid destination".into()));
    };
    match read() {
        Ok(paths) if paths.is_empty() => None,
        Ok(paths) if paths.len() <= 64 => Some(Request::Upload(Review {
            tab: t.id,
            pending,
            paths,
        })),
        Ok(_) => Some(Request::Notice("Select up to 64 files or folders.".into())),
        Err(reason) => Some(Request::Notice(reason.into())),
    }
}
fn stage(t: &mut Tab, name: &str, drag: bool) -> Option<Request> {
    let remote = t.files.child(name);
    // A second drag can claim a just-finished download once. Explicit copies
    // always download again, as the source may have changed on the server.
    if drag
        && let Some((id, at)) = t.files.staged.take()
        && at.elapsed().as_secs() < 30
        && t.files
            .jobs
            .iter()
            .any(|j| j.id == id && j.remote == remote && j.local.exists())
    {
        t.files.dragging = Some(id);
        return None;
    }
    if t.files.temp.is_none() {
        t.files.temp = tempfile::Builder::new().prefix("hopterm-").tempdir().ok();
    }
    let Some(dir) = t.files.temp.as_ref() else {
        return Some(Request::Notice("Temporary folder unavailable".into()));
    };
    let root = dir.path().join(uuid::Uuid::new_v4().to_string());
    if std::fs::create_dir(&root).is_err() {
        return Some(Request::Notice("Could not stage this file".into()));
    }
    let id = t.transfer(Direction::Stage, root.join(name), remote);
    if drag {
        t.files.dragging = Some(id);
    } else {
        t.files.clipboard = Some(id);
    }
    None
}
pub fn copy_local(path: &Path) -> Option<Request> {
    let result =
        arboard::Clipboard::new().and_then(|mut cb| cb.set().file_list(&[path.to_owned()]));
    Some(Request::Notice(
        if result.is_ok() {
            "Copied. Paste in your file manager before closing this tab."
        } else {
            "Clipboard unavailable. Use Download instead."
        }
        .into(),
    ))
}
#[cfg(any(windows, target_os = "macos"))]
fn preview_icon() -> Vec<u8> {
    static PREVIEW: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    PREVIEW
        .get_or_init(|| {
            let mut buf = std::io::Cursor::new(Vec::new());
            image::load_from_memory(crate::ICON)
                .unwrap()
                .thumbnail(52, 52)
                .write_to(&mut buf, image::ImageFormat::Png)
                .unwrap();
            buf.into_inner()
        })
        .clone()
}
fn drag_ready(
    t: &mut Tab,
    ui: &Ui,
    frame: &impl raw_window_handle::HasWindowHandle,
) -> Option<Request> {
    if let Some(id) = t.files.clipboard
        && let Some(j) = t.files.jobs.iter().find(|j| j.id == id && j.done)
    {
        t.files.clipboard = None;
        if let Some(err) = &j.error {
            return Some(Request::Notice(err.clone()));
        }
        return copy_local(&j.local);
    }
    let id = t.files.dragging?;
    let j = t.files.jobs.iter().find(|j| j.id == id)?;
    if !j.done {
        if !ui.input(|i| i.pointer.primary_down()) {
            t.files.dragging = None;
            t.files.staged = Some((id, std::time::Instant::now()));
            return Some(Request::Notice(
                "Downloading. Drag again once ready, or use Copy file.".into(),
            ));
        }
        return None;
    }
    t.files.dragging = None;
    if let Some(err) = &j.error {
        return Some(Request::Notice(err.clone()));
    }
    #[cfg(any(windows, target_os = "macos"))]
    if ui.input(|i| i.pointer.primary_down()) {
        let result = drag::start_drag(
            frame,
            drag::DragItem::Files(vec![j.local.clone()]),
            drag::Image::Raw(preview_icon()),
            |_, _| {},
            Default::default(),
        );
        if result.is_ok() {
            return None;
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = frame;
        if ui.input(|i| i.pointer.primary_down()) {
            if crate::linux_drag::start(ui.ctx(), &j.local) {
                return None;
            }
            return copy_local(&j.local);
        }
    }
    {
        t.files.staged = Some((id, std::time::Instant::now()));
        Some(Request::Notice(
            "File ready. Drag again or use Copy file.".into(),
        ))
    }
}
fn receive(ui: &Ui, t: &Tab, rect: Rect, folder: Option<&str>, paste: bool) -> Option<Request> {
    if !ui.is_enabled() || t.files.listing.is_some() {
        return None;
    }
    let (hover, files, point) = ui.input(|i| {
        (
            !i.raw.hovered_files.is_empty(),
            i.raw.dropped_files.clone(),
            i.pointer.latest_pos(),
        )
    });
    let inside = point.is_some_and(|pos| rect.contains(pos));
    if hover && (inside || point.is_none()) {
        ui.painter().rect_stroke(
            rect,
            3.,
            Stroke::new(2.0_f32, accent(ui)),
            StrokeKind::Inside,
        );
    }
    if !files.is_empty() && (inside || point.is_none()) {
        return offer(t, Gesture::Drop(folder), move || {
            files
                .into_iter()
                .map(|f| {
                    f.path
                        .ok_or("Only local files and folders can be uploaded.")
                })
                .collect()
        });
    }
    if paste {
        return offer(t, Gesture::Paste, || {
            arboard::Clipboard::new()
                .and_then(|mut cb| cb.get().file_list())
                .map_err(|_| "Copy files from your file manager first. Text paths are ignored.")
        });
    }
    None
}
/// Draw the same native-style controls as the rest of the sidebar.
fn command(ui: &Ui, rect: Rect, glyph: &str, label: &str, enabled: bool) -> Response {
    let enabled = enabled && ui.is_enabled();
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("file-button", glyph)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let rect = face(ui, rect, &response, Face::Normal, enabled);
    let center = rect.center();
    let ink = ui.visuals().text_color();
    let accent = ui.visuals().hyperlink_color;
    if label.is_empty() {
        let arrow = if glyph == "up" { Icon::Up } else { Icon::Next };
        arrow.paint(ui, center, if enabled { accent } else { muted(ui) });
    } else {
        let text = ui.painter().layout_no_wrap(label.into(), bold(13.), ink);
        let start = center.x - (text.size().x + 23.) / 2.;
        let (symbol, tint) = if glyph == "upload" {
            (Icon::Upload, crate::style::accent(ui))
        } else {
            (Icon::Download, accent)
        };
        symbol.paint(
            ui,
            pos2(start + 7., center.y),
            if enabled { tint } else { muted(ui) },
        );
        ui.painter()
            .galley(pos2(start + 23., center.y - text.size().y / 2.), text, ink);
        if glyph == "upload" {
            let c = rect.right_center() - vec2(12., 0.);
            ui.painter().add(Shape::convex_polygon(
                vec![c - vec2(3.5, 1.5), c + vec2(3.5, -1.5), c + vec2(0., 2.5)],
                muted(ui),
                Stroke::NONE,
            ));
        }
    }
    if !enabled {
        ui.painter()
            .rect_filled(rect, 4., ui.visuals().panel_fill.gamma_multiply(0.56));
    }
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            enabled,
            match glyph {
                "up" => "Parent folder",
                "right" => "Go to path or refresh",
                _ => label,
            },
        )
    });
    response
}

fn follow_toggle(ui: &Ui, rect: Rect, following: bool, ready: bool) -> Option<bool> {
    let response = ui.interact(
        rect,
        ui.make_persistent_id("file-follow"),
        if ready {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter();
    let dark = ui.visuals().dark_mode;
    let tick = Rect::from_min_size(rect.min + vec2(3., 2.), vec2(15., 15.));
    checkmark(ui, tick, &response, following, ready);
    if !following {
        p.text(
            rect.right_center() - vec2(3., 1.),
            Align2::RIGHT_CENTER,
            "Pinned",
            FontId::proportional(11.5),
            if dark {
                color(0xf9c47e)
            } else {
                color(0xa25309)
            },
        );
    }
    p.text(
        rect.left_center() + vec2(25., -1.),
        Align2::LEFT_CENTER,
        "Follow terminal",
        FontId::proportional(13.),
        muted(ui),
    );
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ready, following, "Follow terminal")
    });
    response
        .on_hover_text("Opening a folder pins it. Turn this on to follow the terminal again.")
        .clicked()
        .then_some(!following)
}

fn table_header(ui: &Ui, header: Rect) -> Response {
    let p = ui.painter();
    silver(ui, header);
    p.hline(
        header.x_range(),
        header.bottom() - 0.5,
        Stroke::new(1.0f32, line(ui)),
    );
    let response = ui.interact(
        header,
        ui.make_persistent_id("file-options"),
        Sense::click(),
    );
    p.text(
        header.left_center() + vec2(11., -1.),
        Align2::LEFT_CENTER,
        "Name",
        FontId::proportional(12.),
        muted(ui),
    );
    p.text(
        header.right_center() - vec2(12., 1.),
        Align2::RIGHT_CENTER,
        "Size",
        FontId::proportional(12.),
        muted(ui),
    );
    if response.hovered() || response.has_focus() {
        icon(ui, "more", header.right_center() - vec2(52., 0.), muted(ui));
    }
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "Folder options"));
    response.on_hover_text("Folder options  ·  Shift+F10")
}

fn visible(entry: &hopterm_ssh::Entry, hidden: bool, query: &str) -> bool {
    (hidden || !entry.name.starts_with('.'))
        && (query.is_empty() || entry.name.to_lowercase().contains(query))
}

enum Selection {
    One(String, Modifiers),
    All,
}

// Reconcile the selection with the visible, non-link rows. A refresh or filter
// must never put a hidden or disappeared item into the next download.
fn select(f: &mut Files, action: Option<Selection>) {
    if action.is_none() && f.selection.is_empty() {
        return;
    }
    let query = f.search.to_lowercase();
    let names: Vec<_> = f
        .entries
        .iter()
        .filter(|e| !e.is_link && visible(e, f.hidden, &query))
        .map(|e| e.name.as_str())
        .collect();
    match action {
        Some(Selection::All) => {
            f.selection = names.iter().map(|s| (*s).to_owned()).collect();
            f.anchor = names.first().map(|s| (*s).to_owned());
            f.selected = f.anchor.clone();
        }
        Some(Selection::One(name, modifiers)) => {
            let Some(index) = names.iter().position(|s| *s == name) else {
                return;
            };
            if !modifiers.command {
                f.selection.clear();
            }
            if modifiers.shift {
                let anchor = names
                    .iter()
                    .position(|s| Some(*s) == f.anchor.as_deref())
                    .unwrap_or(index);
                f.selection.extend(
                    names[anchor.min(index)..=anchor.max(index)]
                        .iter()
                        .map(|s| (*s).to_owned()),
                );
                f.anchor = Some(names[anchor].to_owned());
            } else {
                if !f.selection.remove(&name) {
                    f.selection.insert(name.clone());
                }
                f.anchor = Some(name.clone());
            }
            f.selected = Some(name);
        }
        None => {
            if names
                .iter()
                .filter(|name| f.selection.contains(**name))
                .count()
                != f.selection.len()
            {
                f.selection = names
                    .into_iter()
                    .filter(|name| f.selection.contains(*name))
                    .map(str::to_owned)
                    .collect();
            }
        }
    }
    if f.selected
        .as_ref()
        .is_none_or(|name| !f.selection.contains(name))
    {
        f.selected = f.selection.first().cloned();
    }
    if f.selection.is_empty() {
        f.anchor = None;
    }
}

fn download_selected(t: &mut Tab) -> Option<Request> {
    let names = &t.files.selection;
    if names.is_empty() {
        return None;
    }
    if names.len() + t.files.count() > 64 {
        return Some(Request::Notice(
            "Queue up to 64 transfers at a time.".into(),
        ));
    }
    let parent = rfd::FileDialog::new()
        .set_title("Download into folder")
        .pick_folder()?;
    for name in names.clone() {
        t.transfer(
            Direction::Download,
            parent.join(&name),
            t.files.child(&name),
        );
    }
    None
}

fn option(ui: &mut Ui, enabled: bool, label: &str, shortcut: &str) -> bool {
    if menu_item(ui, enabled, label, shortcut, "").clicked() {
        ui.close();
        true
    } else {
        false
    }
}

fn footnote(ui: &Ui, rect: Rect, f: &Files) -> Option<Request> {
    let dim = if ui.visuals().dark_mode {
        color(0x9baec4)
    } else {
        color(0x52647c)
    };
    let button = ui.interact(
        rect,
        ui.make_persistent_id("file-transfers"),
        Sense::click(),
    );
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "Transfers"));
    let (text, ink) = if let Some(err) = &f.error {
        (err.clone(), ui.visuals().warn_fg_color)
    } else if f.selection.len() > 1 {
        (
            format!("{} selected. Download to save all.", f.selection.len()),
            dim,
        )
    } else if let Some(job) = f
        .jobs
        .iter()
        .rev()
        .find(|j| !j.done)
        .or_else(|| f.jobs.last())
    {
        let status = if job.error.is_some() {
            "Failed"
        } else if !job.done {
            "Copying"
        } else if job.direction == Direction::Stage {
            "Ready to copy"
        } else {
            "Complete"
        };
        let amount = match (job.done, job.total.filter(|t| *t > 0)) {
            (false, Some(total)) => format!(
                "{}  ·  {:.0}%",
                crate::metrics::used_of(job.bytes as f64, total as f64),
                (job.bytes as f64 * 100. / total as f64).min(100.)
            ),
            _ => size(job.bytes),
        };
        (
            format!("Transfers ({})   ·   {status}   {amount}", f.jobs.len()),
            dim,
        )
    } else {
        (
            "Drop files here to upload. HopTerm asks before replacing a file.".to_owned(),
            dim,
        )
    };
    let ink = if button.hovered() {
        ui.visuals().hyperlink_color
    } else {
        ink
    };
    ui.painter().with_clip_rect(rect).text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        &text,
        FontId::proportional(11.5),
        ink,
    );
    let tooltip = if f.error.is_some() {
        format!("{text}\nView transfers")
    } else {
        "View transfers".into()
    };
    button
        .on_hover_text(tooltip)
        .clicked()
        .then_some(Request::Transfers)
}

pub fn panel(
    ui: &mut Ui,
    t: &mut Tab,
    frame: &impl raw_window_handle::HasWindowHandle,
    focused: &mut bool,
) -> Option<Request> {
    let bounds = ui.available_rect_before_wrap();
    let width = bounds.width();
    let at = |x, y, w, h| Rect::from_min_size(bounds.min + vec2(x, y), vec2(w, h));
    let address = &t.profile.as_ref()?.address;
    let live = t.state == State::Live;
    let f = &mut t.files;
    let ready = live && f.explorer.is_some() && f.listing.is_none();
    let mut request = None;
    let mut go = None;
    let mut refresh = false;
    let mut paste = false;
    let mut download = false;
    let mut stage_file = None;
    let mut selected = None;
    let mut hovered = None;
    let mut reveal = false;
    let list_id = ui.make_persistent_id(("file-list", t.id));
    let path_id = ui.make_persistent_id(("file-path", t.id));
    let filter_id = ui.make_persistent_id(("file-filter", t.id));
    let popup = Popup::is_any_open(ui.ctx());
    let leaving = ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Tab));
    let editing = |id| ui.memory(|m| m.has_focus(id) || (leaving && m.had_focus_last_frame(id)));
    let in_path = editing(path_id);
    let in_filter = f.options && editing(filter_id);
    let accepts_keys = *focused && ui.is_enabled() && !popup;
    let editing = in_path || in_filter;
    let action = if accepts_keys {
        keyboard::read(ui, editing)
    } else {
        None
    };
    let parent = || {
        f.path
            .rsplit_once('/')
            .map(|(p, _)| p)
            .filter(|p| !p.is_empty())
            .unwrap_or("/")
            .to_owned()
    };
    let up = command(ui, at(0., 32., 30., 31.), "up", "", ready)
        .on_hover_text("Parent folder  ·  Alt+Up");
    if ready && (up.clicked() || action == Some(Action::Parent)) {
        go = Some(parent());
    }
    select(f, None);
    if let Some(action) = action {
        match action {
            Action::Refresh if live => refresh = true,
            Action::Escape if in_path => {
                f.edit.clone_from(&f.path);
                ui.memory_mut(|m| m.request_focus(list_id));
            }
            Action::Escape if f.options => {
                f.options = false;
                f.search.clear();
                ui.memory_mut(|m| m.request_focus(list_id));
            }
            Action::Escape => {
                f.anchor = None;
                f.selection.clear();
                f.selected = None;
            }
            Action::Path if ready => keyboard::focus_text(ui, path_id, &f.edit),
            Action::Filter if ready => {
                f.options = true;
                keyboard::focus_text(ui, filter_id, &f.search);
            }
            Action::Cycle(back) if ready => {
                if (!editing && !back) || (in_filter && back) || (!editing && !f.options) {
                    keyboard::focus_text(ui, path_id, &f.edit);
                } else if f.options && ((in_path && !back) || (!editing && back)) {
                    keyboard::focus_text(ui, filter_id, &f.search);
                } else {
                    ui.memory_mut(|m| m.request_focus(list_id));
                }
            }
            Action::Enter if editing => {
                if ready && in_path {
                    go = Some(f.edit.clone());
                }
                ui.memory_mut(|m| m.request_focus(list_id));
            }
            Action::Move(key, extend) if ready => {
                let height = bounds.height() - 243. - if f.options { 30. } else { 0. };
                keyboard::navigate(f, key, extend, height);
                reveal = true;
            }
            Action::SelectAll if ready => select(f, Some(Selection::All)),
            Action::Hidden => {
                f.hidden = !f.hidden;
                select(f, None);
            }
            Action::Compare if ready => request = Some(Request::Compare),
            Action::NewFile if ready => request = Some(Request::Tool(Kind::Create, None)),
            Action::Edit | Action::Delete | Action::Permissions
                if ready && f.selection.len() == 1 =>
            {
                let kind = match action {
                    Action::Edit => Kind::Edit,
                    Action::Delete => Kind::Delete,
                    _ => Kind::Permissions,
                };
                request = Some(Request::Tool(kind, f.selected.clone()));
            }
            Action::NewFolder if ready => request = Some(Request::Manage(None)),
            Action::Rename if ready && f.selection.len() == 1 => {
                request = Some(Request::Manage(f.selected.clone()))
            }
            Action::Download if ready => download = true,
            Action::Relay if ready && !f.selection.is_empty() => {
                request = Some(Request::Relay(f.selection.iter().cloned().collect()));
            }
            Action::Enter | Action::Open if ready => {
                if f.selection.len() == 1
                    && let Some(name) = &f.selected
                    && f.entries
                        .iter()
                        .any(|e| &e.name == name && e.is_dir && !e.is_link)
                {
                    go = Some(f.child(name));
                } else if action == Action::Enter {
                    download = true;
                }
            }
            _ => {}
        }
    }

    let host = at(0., 0., width, 24.);
    let host_response = ui
        .interact(host, ui.make_persistent_id("file-host"), Sense::click())
        .on_hover_text(format!("{}\nFolder options", address.target()));
    host_response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            ui.is_enabled(),
            format!("Folder options for {}", address.target()),
        )
    });
    icon(
        ui,
        "lock",
        host.left_center() + vec2(10.5, 0.),
        if live { accent(ui) } else { muted(ui) },
    );
    ui.painter()
        .with_clip_rect(at(25., 0., width - 84., 24.))
        .text(
            host.left_center() + vec2(25., -1.),
            Align2::LEFT_CENTER,
            format!("{}@{}", address.user, address.host),
            bold(13.),
            ui.visuals().text_color(),
        );
    ui.painter().text(
        host.right_center() - vec2(4., 1.),
        Align2::RIGHT_CENTER,
        "SFTP",
        FontId::proportional(12.),
        muted(ui),
    );
    if host_response.hovered() || host_response.has_focus() {
        icon(ui, "more", host.right_center() - vec2(45., 0.), muted(ui));
    }
    let path = at(33., 32., width - 66., 32.);
    ui.painter().rect_filled(path, 4., sunken(ui));
    let edit = ui.place(
        path,
        TextEdit::singleline(&mut f.edit)
            .id(path_id)
            .font(FontId::monospace(14.))
            .interactive(ready)
            .frame(false)
            .margin(Margin {
                top: 2,
                ..Margin::symmetric(9, 0)
            })
            .vertical_align(Align::Center)
            .desired_width(f32::INFINITY),
    );
    let stroke = if edit.has_focus() {
        ui.visuals().selection.stroke.color
    } else {
        line(ui)
    };
    ui.painter()
        .rect_stroke(path, 4., Stroke::new(1.0f32, stroke), StrokeKind::Inside);
    if edit.has_focus() {
        *focused = true;
    }
    if ready && edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        go = Some(f.edit.clone());
    }
    if command(ui, at(width - 30., 32., 30., 31.), "right", "", live)
        .on_hover_text("Go or refresh")
        .clicked()
    {
        if f.edit != f.path {
            go = Some(f.edit.clone());
        } else {
            refresh = true;
        }
    }
    let mut change = if t.files_only {
        let mut tools = ui.new_child(
            UiBuilder::new()
                .id_salt(("sftp-actions", t.id))
                .max_rect(at(0., 66., width, 32.))
                .layout(Layout::left_to_right(Align::Center)),
        );
        if tools
            .add_enabled(ready, ActionButton::new("New file…").with_icon(Icon::Plus))
            .clicked()
        {
            request = Some(Request::Tool(Kind::Create, None));
        }
        if tools
            .add_enabled(ready, ActionButton::new("Compare…").with_icon(Icon::Folder))
            .on_hover_text("Compare folders on two connected tabs")
            .clicked()
        {
            request = Some(Request::Compare);
        }
        if width >= 365.
            && tools
                .add_enabled(live, ActionButton::new("Refresh").with_icon(Icon::Refresh))
                .clicked()
        {
            refresh = true;
        }
        None
    } else {
        follow_toggle(ui, at(0., 73., width, 20.), f.following(), ready)
    };
    let w = (width - 6.) / 2.;
    let upload = command(ui, at(0., 101., w, 31.), "upload", "Upload", ready);
    if ready {
        if action == Some(Action::Upload) {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&upload));
        }
        Popup::menu(&upload).show(|ui| {
            ui.set_width(192.);
            ui.spacing_mut().item_spacing.y = 1.;
            for (label, folder) in [("Choose files…", false), ("Choose folder…", true)] {
                if menu_item(ui, true, label, "", if folder { "folder" } else { "file" }).clicked()
                {
                    ui.close();
                    request = offer(t, Gesture::Chooser, || {
                        let picker = rfd::FileDialog::new();
                        Ok(if folder {
                            picker.pick_folder().map(|p| vec![p])
                        } else {
                            picker.pick_files()
                        }
                        .unwrap_or_default())
                    });
                }
            }
            if menu_item(ui, true, "Paste files", "Ctrl+V", "upload").clicked() {
                paste = true;
                ui.close();
            }
        });
    }
    let f = &mut t.files;
    let can_download = ready && !f.selection.is_empty();
    if command(
        ui,
        at(w + 6., 101., w, 31.),
        "download",
        "Download",
        can_download,
    )
    .on_hover_text("Save the selection to a local folder")
    .clicked()
    {
        download = true;
    }

    let table = at(0., 140., width, (bounds.height() - 168.).max(75.));
    crate::chrome::rounded_panel(ui.painter(), table, 4, sunken(ui));
    let header = table_header(ui, at(1., 141., width - 2., 29.));
    if action == Some(Action::Options) {
        Popup::open_id(ui.ctx(), Popup::default_response_id(&header));
    }
    ui.painter()
        .rect_stroke(table, 4., Stroke::new(1.0f32, line(ui)), StrokeKind::Inside);
    let tip = Rect::from_min_max(
        pos2(table.left() + 1., table.bottom() - 37.),
        table.max - vec2(1., 1.),
    );
    let hint = ui
        .interact(tip, ui.make_persistent_id("file-paste"), Sense::click())
        .on_hover_text("Paste copied files or folders");
    hint.widget_info(|| {
        WidgetInfo::labeled(WidgetType::Button, ready, "Paste files from clipboard")
    });
    if ready && hint.hovered() {
        ui.painter()
            .rect_filled(tip.shrink(1.), 2., ui.visuals().widgets.hovered.bg_fill);
    }
    ui.painter().hline(
        tip.x_range(),
        tip.top() + 0.5,
        Stroke::new(1.0f32, line(ui)),
    );
    ui.painter().text(
        tip.center() - vec2(28., 0.),
        Align2::CENTER_CENTER,
        "Drop here or paste files",
        FontId::proportional(12.),
        muted(ui),
    );
    keycap(
        ui,
        tip.center() + vec2(65., 0.),
        if cfg!(target_os = "macos") {
            "Cmd V"
        } else {
            "Ctrl V"
        },
    );
    if ready && hint.clicked() {
        *focused = true;
        paste = true;
    }

    // Options open from the host or the table header. The filter takes up
    // space only while explicitly enabled.
    for popup in [
        Popup::menu(&host_response),
        Popup::menu(&header),
        Popup::context_menu(&header).id(header.id.with("context")),
    ] {
        popup.show(|ui| {
            ui.set_width(213.);
            ui.spacing_mut().item_spacing.y = 1.;
            if option(ui, ready, "Edit path", "Ctrl+L") {
                *focused = true;
                keyboard::focus_text(ui, path_id, &f.edit);
            }
            if option(ui, ready, "Parent folder", "Alt+Up") {
                go = Some(
                    f.path
                        .rsplit_once('/')
                        .map(|(p, _)| p)
                        .filter(|p| !p.is_empty())
                        .unwrap_or("/")
                        .to_owned(),
                );
            }
            if option(ui, live, "Refresh", "F5") {
                refresh = true;
            }
            if !t.files_only
                && option(
                    ui,
                    ready,
                    if f.following() {
                        "Pin this folder"
                    } else {
                        "Follow terminal"
                    },
                    "",
                )
            {
                change = Some(!f.following());
            }
            if option(
                ui,
                true,
                if f.hidden {
                    "Hide hidden files"
                } else {
                    "Show hidden files"
                },
                if cfg!(target_os = "macos") {
                    "Cmd+Shift+."
                } else {
                    "Ctrl+H"
                },
            ) {
                f.hidden = !f.hidden;
                select(f, None);
            }
            if option(
                ui,
                true,
                if f.options {
                    "Clear filter"
                } else {
                    "Filter files…"
                },
                if f.options { "Esc" } else { "Ctrl+F" },
            ) {
                f.options = !f.options;
                if f.options {
                    *focused = true;
                    keyboard::focus_text(ui, filter_id, &f.search);
                } else {
                    f.search.clear();
                }
            }
            if option(ui, ready, "Select all", "Ctrl+A") {
                *focused = true;
                select(f, Some(Selection::All));
            }
            ui.separator();
            if option(
                ui,
                ready,
                "Compare folders…",
                if cfg!(target_os = "macos") {
                    "Cmd+Shift+M"
                } else {
                    "Ctrl+Shift+M"
                },
            ) {
                request = Some(Request::Compare);
            }
            if option(ui, ready, "New text file…", "Shift+F4") {
                request = Some(Request::Tool(Kind::Create, None));
            }
            if option(ui, ready, "New folder…", "Ctrl+N") {
                request = Some(Request::Manage(None));
            }
            if ready
                && f.selection.len() == 1
                && let Some(item) = f.entries.iter().find(|e| f.selection.contains(&e.name))
            {
                tool::options(ui, item, &mut request);
            }
            if option(ui, ready && f.selection.len() == 1, "Rename…", "F2") {
                request = Some(Request::Manage(f.selected.clone()));
            }
            if option(ui, ready && f.selection.len() == 1, "Copy file", "Ctrl+C") {
                stage_file = f.selected.clone().map(|name| (name, false));
            }
            if option(ui, ready, "Paste files", "Ctrl+V") {
                paste = true;
            }
            if option(
                ui,
                can_download,
                "Copy to server…",
                if cfg!(target_os = "macos") {
                    "Cmd+Shift+S"
                } else {
                    "Ctrl+Shift+S"
                },
            ) {
                request = Some(Request::Relay(f.selection.iter().cloned().collect()));
            }
            if option(ui, can_download, "Download…", "Ctrl+D") {
                download = true;
            }
            if option(ui, true, "Transfers…", "") {
                request = Some(Request::Transfers);
            }
        });
    }
    let mut body = Rect::from_min_max(
        table.min + vec2(5., 34.),
        tip.left_top() + vec2(width - 6., -4.),
    );
    if f.options {
        let search = Rect::from_min_size(body.min, vec2(body.width(), 26.));
        if ui
            .place(
                search,
                TextEdit::singleline(&mut f.search)
                    .id(filter_id)
                    .hint_text("Filter files")
                    .desired_width(f32::INFINITY),
            )
            .has_focus()
        {
            *focused = true;
        }
        body.min.y += 30.;
    }
    let text_focus = ui.memory(|m| m.has_focus(path_id) || m.has_focus(filter_id));
    let list_focus =
        *focused && ui.is_enabled() && !text_focus && !popup && !Popup::is_any_open(ui.ctx());
    if body.height() > 0. {
        let control = ui.interact(body, list_id, Sense::focusable_noninteractive());
        control.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Panel,
                ready,
                format!("Server files in {}", f.path),
            )
        });
        if list_focus {
            control.request_focus();
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    list_id,
                    EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                        tab: true,
                    },
                )
            });
            ui.painter().rect_stroke(
                table,
                4.,
                Stroke::new(1.0f32, ui.visuals().hyperlink_color),
                StrokeKind::Inside,
            );
        }
        let mut list = ui.new_child(
            UiBuilder::new()
                .max_rect(body)
                .id_salt(("file-rows", t.id))
                .layout(Layout::top_down(Align::Min))
                .accessibility_parent(list_id),
        );
        list.set_clip_rect(ui.clip_rect().intersect(body));
        list.spacing_mut().item_spacing.y = 0.;
        let query = f.search.to_lowercase();
        let items = f
            .entries
            .iter()
            .filter(|e| visible(e, f.hidden, &query))
            .collect::<Vec<_>>();
        ui.ctx().accesskit_node_builder(list_id, |node| {
            node.set_role(accesskit::Role::ListBox);
            node.set_multiselectable();
            node.set_size_of_set(items.len());
            node.set_description("Use arrows to select, Enter to open, Shift+F10 for options or F6 for the terminal.");
        });
        if items.is_empty() {
            list.weak(if f.listing.is_some() {
                "  Reading folder…"
            } else if ready {
                "  No matching files"
            } else {
                "  Waiting for SFTP"
            });
        }
        let salt = ("file-scroll", &f.path);
        let mut scroll = ScrollArea::vertical().id_salt(salt);
        if reveal
            && let Some(index) = items
                .iter()
                .position(|e| Some(&e.name) == f.selected.as_ref())
        {
            let id = list.make_persistent_id(Id::new(salt));
            let offset = scroll_area::State::load(ui.ctx(), id)
                .unwrap_or_default()
                .offset
                .y;
            let top = index as f32 * ROW;
            scroll = scroll.vertical_scroll_offset(offset.min(top).max(top + ROW - body.height()));
        }
        scroll
            .max_height(body.height())
            .auto_shrink([false, true])
            .show_rows(&mut list, ROW, items.len(), |ui, range| {
                for i in range {
                    let e = items[i];
                    let sz = if e.is_link {
                        "Link".into()
                    } else if e.is_dir {
                        "    ".into()
                    } else {
                        size(e.size)
                    };
                    let picked = f.selection.contains(&e.name);
                    let r = row(
                        ui,
                        if e.is_dir { "folder" } else { "file" },
                        &e.name,
                        &sz,
                        picked,
                    );
                    r.widget_info(|| {
                        WidgetInfo::selected(
                            WidgetType::SelectableLabel,
                            ready && !e.is_link,
                            picked,
                            format!(
                                "{} {}, {}",
                                if e.is_dir { "Folder" } else { "File" },
                                e.name,
                                sz.trim()
                            ),
                        )
                    });
                    ui.ctx().accesskit_node_builder(r.id, |node| {
                        node.set_role(accesskit::Role::ListBoxOption);
                        node.clear_toggled();
                        node.set_selected(picked);
                        node.set_position_in_set(i + 1);
                    });
                    if list_focus && f.selected.as_ref() == Some(&e.name) {
                        ui.ctx().accesskit_node_builder(list_id, |node| {
                            node.set_active_descendant(r.id.value().into())
                        });
                        ui.painter().rect_stroke(
                            r.rect.shrink(1.),
                            2.,
                            Stroke::new(1.0f32, ui.visuals().hyperlink_color),
                            StrokeKind::Inside,
                        );
                    }
                    if e.is_link {
                        continue;
                    }
                    if e.is_dir {
                        icon(
                            ui,
                            "chevron",
                            r.rect.right_center() - vec2(14., 0.),
                            muted(ui),
                        );
                    }
                    if e.is_dir && r.contains_pointer() {
                        hovered = Some(e.name.clone());
                        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
                            ui.painter().rect_stroke(
                                r.rect,
                                2.,
                                Stroke::new(1.0f32, accent(ui)),
                                StrokeKind::Inside,
                            );
                        }
                    }
                    if r.clicked() {
                        selected = Some(Selection::One(e.name.clone(), ui.input(|i| i.modifiers)));
                    }
                    if ready && r.double_clicked() {
                        selected = Some(Selection::One(e.name.clone(), Modifiers::NONE));
                        if e.is_dir {
                            go = Some(f.child(&e.name));
                        } else {
                            download = true;
                        }
                    }
                    if ready && r.drag_started() {
                        selected = Some(Selection::One(e.name.clone(), Modifiers::NONE));
                        stage_file = Some((e.name.clone(), true));
                    }
                    if ready {
                        Popup::context_menu(&r)
                            .id(ui.make_persistent_id(("file-item", &f.path, &e.name)))
                            .show(|ui| {
                                ui.set_width(218.);
                                ui.spacing_mut().item_spacing.y = 1.;
                                if menu_item(
                                    ui,
                                    true,
                                    if picked && f.selection.len() > 1 {
                                        "Download selection…"
                                    } else {
                                        "Download…"
                                    },
                                    "",
                                    "download",
                                )
                                .clicked()
                                {
                                    if !picked {
                                        selected =
                                            Some(Selection::One(e.name.clone(), Modifiers::NONE));
                                    }
                                    download = true;
                                    ui.close();
                                }
                                if menu_item(
                                    ui,
                                    !e.is_link && !e.is_dir,
                                    "Copy to server…",
                                    "",
                                    "host",
                                )
                                .clicked()
                                {
                                    let names = if picked {
                                        f.selection.iter().cloned().collect()
                                    } else {
                                        vec![e.name.clone()]
                                    };
                                    request = Some(Request::Relay(names));
                                    ui.close();
                                }
                                if menu_item(ui, true, "Copy file", "", "file").clicked() {
                                    stage_file = Some((e.name.clone(), false));
                                    ui.close();
                                }
                                if option(ui, true, "Copy path", "") {
                                    ui.ctx().copy_text(f.child(&e.name));
                                }
                                ui.separator();
                                tool::options(ui, e, &mut request);
                                if menu_item(ui, true, "Rename…", "F2", "right").clicked() {
                                    request = Some(Request::Manage(Some(e.name.clone())));
                                    ui.close();
                                }
                                ui.separator();
                                if option(ui, true, "New text file…", "Shift+F4") {
                                    request = Some(Request::Tool(Kind::Create, None));
                                }
                                if menu_item(ui, true, "New folder…", "", "folder").clicked() {
                                    request = Some(Request::Manage(None));
                                    ui.close();
                                }
                            });
                    }
                }
            });
    }
    if ui.is_enabled()
        && (selected.is_some()
            || ui.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer.interact_pos().is_some_and(|p| body.contains(p))
            }))
    {
        *focused = true;
        ui.memory_mut(|m| m.stop_text_input());
    }
    if list_focus && !editing && ready {
        paste |= ui.input(|i| {
            i.events.iter().any(|e| match e {
                Event::Paste(_) => true,
                Event::Key {
                    key: Key::V,
                    pressed: false,
                    modifiers,
                    ..
                } => modifiers.command,
                _ => false,
            })
        });
        if ui.input(|i| i.events.contains(&Event::Copy))
            && let Some(n) = f.selected.clone()
        {
            if f.selection.len() == 1 {
                stage_file = Some((n, false));
            } else {
                request = Some(Request::Notice(
                    "Use Download to save multiple items at once.".into(),
                ));
            }
        }
    }
    if selected.is_some() {
        select(f, selected);
    }
    if let Some((name, drag)) = stage_file
        && ready
    {
        request = if f.count() >= 64 {
            Some(Request::Notice(
                "Queue up to 64 transfers at a time.".into(),
            ))
        } else {
            stage(t, &name, drag)
        };
    }
    if download && ready {
        request = download_selected(t);
    }
    if let Some(path) = go {
        t.list(Listing::Browse, path)
    }
    if refresh {
        t.refresh()
    }
    if let Some(value) = change {
        t.toggle_follow(value)
    }
    if ready && request.is_none() {
        request = receive(ui, t, bounds, hovered.as_deref(), paste);
    }
    if request.is_none() && ui.is_enabled() {
        request = drag_ready(t, ui, frame);
    }
    let note = at(0., table.bottom() - bounds.top() + 3., width, 24.);
    let transfers = footnote(ui, note, &t.files);
    request.or(transfers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Files {
        let mut f = Files::default();
        f.entries = ["first", ".hidden", "skip-link", "second", "last"]
            .into_iter()
            .map(|name| hopterm_ssh::Entry {
                name: name.into(),
                is_dir: name == "first",
                is_link: name == "skip-link",
                size: 0,
                modified: None,
            })
            .collect();
        f
    }

    #[test]
    fn ranges_follow_visible_order_and_skip_links() {
        let mut f = files();
        select(&mut f, Some(Selection::One("last".into(), Modifiers::NONE)));
        select(
            &mut f,
            Some(Selection::One("first".into(), Modifiers::SHIFT)),
        );
        assert_eq!(
            f.selection,
            ["first", "second", "last"].map(str::to_owned).into()
        );
        select(
            &mut f,
            Some(Selection::One("first".into(), Modifiers::COMMAND)),
        );
        assert_eq!(f.selection, ["second", "last"].map(str::to_owned).into());
        assert!(f.selection.contains(f.selected.as_ref().unwrap()));
        select(&mut f, Some(Selection::One("last".into(), Modifiers::NONE)));
        assert_eq!(f.selection, ["last"].map(str::to_owned).into());
    }

    #[test]
    fn select_all_cannot_retain_hidden_or_disappeared_items() {
        let mut f = files();
        f.hidden = true;
        select(&mut f, Some(Selection::All));
        assert_eq!(f.selection.len(), 4);
        f.hidden = false;
        f.entries.pop();
        select(&mut f, None);
        assert_eq!(f.selection, ["first", "second"].map(str::to_owned).into());
        f.search = "miss".into();
        select(&mut f, None);
        assert!(f.selection.is_empty());
        assert!(f.anchor.is_none() && f.selected.is_none());
    }
}
