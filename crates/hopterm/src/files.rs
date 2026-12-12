use crate::{
    model::Result,
    session::{Direction, Listing, State, Tab},
    style::*,
};
use egui::*;
use hopterm_transfers::{Focus, Gesture, Offer, PendingUpload};
use std::path::{Path, PathBuf};

pub struct Review {
    pub tab: u64,
    pub pending: PendingUpload,
    pub paths: Vec<PathBuf>,
}
impl Review {
    pub fn submit(self, t: &mut Tab) -> Result<()> {
        let x = t.files.explorer.as_ref().ok_or("Explorer closed")?;
        if t.id != self.tab || t.state != State::Live || t.files.listing.is_some() {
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
            t.transfer(Direction::Upload, i.local.clone(), i.remote.clone());
        }
        Ok(())
    }
}
pub enum Request {
    Upload(Review),
    Notice(String),
    Transfers,
    Manage(Option<String>),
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
fn drag_ready(t: &mut Tab, ui: &Ui, frame: &eframe::Frame) -> Option<Request> {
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
pub fn panel(
    ui: &mut Ui,
    t: &mut Tab,
    frame: &eframe::Frame,
    focused: &mut bool,
) -> Option<Request> {
    let bounds = ui.available_rect_before_wrap();
    let mut request = None;
    let f = &mut t.files;
    ui.horizontal(|ui| {
        ui.add(
            Label::new(RichText::new(t.profile.as_ref().unwrap().address.target()).strong())
                .truncate(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.colored_label(accent(ui), "SFTP");
        });
    });
    let ready = t.state == State::Live && f.explorer.is_some() && f.listing.is_none();
    let mut go = None;
    let mut refresh = false;
    let mut change = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(ready, Button::new("Up"))
            .on_hover_text("Parent folder")
            .clicked()
        {
            go = Some(
                f.path
                    .rsplit_once('/')
                    .map(|(p, _)| if p.is_empty() { "/" } else { p })
                    .unwrap_or("/")
                    .to_string(),
            );
        }
        let edit = ui.add_enabled(
            ready,
            TextEdit::singleline(&mut f.edit)
                .font(TextStyle::Monospace)
                .desired_width((ui.available_width() - 55.).max(60.)),
        );
        if edit.has_focus() {
            *focused = false;
        }
        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            go = Some(f.edit.clone());
        }
        if ui
            .add_enabled(
                t.state == State::Live,
                Button::new(if f.edit != f.path { "Go" } else { "↻" }),
            )
            .on_hover_text("Go or refresh")
            .clicked()
        {
            if f.edit != f.path {
                go = Some(f.edit.clone())
            } else {
                refresh = true
            }
        }
    });
    ui.horizontal(|ui| {
        let mut follow = f.following();
        if ui
            .add_enabled(ready, Checkbox::new(&mut follow, "Follow terminal"))
            .on_hover_text(
                "Opening a folder manually pins it. Re-enable to follow the next shell prompt.",
            )
            .changed()
        {
            change = Some(follow)
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if small(ui, "…").on_hover_text("Folder options").clicked() {
                f.options = !f.options;
            }
        });
    });
    if f.options {
        ui.checkbox(&mut f.hidden, "Show hidden files");
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, Button::new("New folder")).clicked() {
                request = Some(Request::Manage(None));
            }
            if ui
                .add_enabled(ready && f.selected.is_some(), Button::new("Rename"))
                .clicked()
            {
                request = Some(Request::Manage(f.selected.clone()));
            }
        });
        if ui
            .add(
                TextEdit::singleline(&mut f.search)
                    .hint_text("Filter files")
                    .desired_width(f32::INFINITY),
            )
            .has_focus()
        {
            *focused = false
        }
    }
    let selected = f.selected.clone();
    let mut download = false;
    let mut paste = false;
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 12.) / 3.;
        ui.add_enabled_ui(ready, |ui| {
            ui.spacing_mut().button_padding.x = 6.;
            ui.spacing_mut().interact_size.x = w;
            ui.menu_button("Upload", |ui| {
                for (name, is_dir) in [("Choose files…", false), ("Choose folder…", true)] {
                    if ui.button(name).clicked() {
                        ui.close();
                        request = offer(t, Gesture::Chooser, || {
                            Ok(if is_dir {
                                rfd::FileDialog::new().pick_folder().map(|p| vec![p])
                            } else {
                                rfd::FileDialog::new().pick_files()
                            }
                            .unwrap_or_default())
                        });
                    }
                }
            });
            if ui
                .add_sized([w, 26.], Button::new("Paste"))
                .on_hover_text("Paste copied files")
                .clicked()
            {
                paste = true;
            }
            if ui
                .add_enabled(
                    selected.is_some(),
                    Button::new("Download").min_size(vec2(w, 26.)),
                )
                .clicked()
            {
                download = true;
            }
        });
    });
    let f = &mut t.files;
    if let Some(err) = &f.error {
        ui.colored_label(ui.visuals().warn_fg_color, err);
    }
    let mut hovered = None;
    let mut stage_file = None;
    let mut pick = None;
    let mut did_click = false;
    let h = (ui.available_height() - 75.).max(68.);
    let list = Frame::new()
        .fill(sunken(ui))
        .stroke(Stroke::new(
            1.0f32,
            if *focused {
                ui.visuals().selection.stroke.color
            } else {
                line(ui)
            },
        ))
        .corner_radius(3.)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(h);
            ui.horizontal(|ui| {
                ui.weak("  Name");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.weak("Size  ");
                });
            });
            rule(ui);
            ui.spacing_mut().item_spacing.y = 0.;
            let query = f.search.to_lowercase();
            let items = f
                .entries
                .iter()
                .filter(|e| {
                    (f.hidden || !e.name.starts_with('.'))
                        && (query.is_empty() || e.name.to_lowercase().contains(&query))
                })
                .collect::<Vec<_>>();
            if items.is_empty() {
                ui.weak(if f.listing.is_some() {
                    "  Reading folder…"
                } else if ready {
                    "  No matching files"
                } else {
                    "  Waiting for SFTP"
                });
            }
            ScrollArea::vertical()
                .max_height((h - 42.).max(25.))
                .auto_shrink([false, true])
                .show_rows(ui, 27., items.len(), |ui, range| {
                    for i in range {
                        let e = items[i];
                        let sz = if e.is_link {
                            "Link".into()
                        } else if e.is_dir {
                            "›".into()
                        } else {
                            size(e.size)
                        };
                        let r = row(
                            ui,
                            if e.is_dir { "folder" } else { "file" },
                            &e.name,
                            &sz,
                            f.selected.as_ref() == Some(&e.name),
                        );
                        if e.is_link {
                            continue;
                        }
                        if e.is_dir && r.contains_pointer() {
                            hovered = Some(e.name.clone());
                        }
                        if r.clicked() || r.drag_started() {
                            pick = Some(e.name.clone());
                            did_click = true;
                        }
                        if ready && r.double_clicked() {
                            if e.is_dir {
                                go = Some(f.child(&e.name))
                            } else {
                                download = true;
                            }
                        }
                        if ready && r.drag_started() {
                            stage_file = Some((e.name.clone(), true));
                        }
                        r.context_menu(|ui| {
                            if ui.button("Download…").clicked() {
                                pick = Some(e.name.clone());
                                download = true;
                                ui.close();
                            }
                            if ui.button("Copy file").clicked() {
                                stage_file = Some((e.name.clone(), false));
                                ui.close();
                            }
                            if ui.button("Rename…").clicked() {
                                request = Some(Request::Manage(Some(e.name.clone())));
                                ui.close();
                            }
                        });
                    }
                });
        });
    if list.response.contains_pointer() && ui.input(|i| i.pointer.any_pressed()) || did_click {
        *focused = true;
        ui.memory_mut(|m| m.stop_text_input());
    }
    if let Some(name) = pick {
        f.selected = Some(name);
    }
    if *focused && ui.is_enabled() {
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
            stage_file = Some((n, false));
        }
    }
    if let Some((name, drag)) = stage_file
        && ready
    {
        request = stage(t, &name, drag);
    }
    if download
        && ready
        && let Some(name) = t.files.selected.clone()
        && let Some(parent) = rfd::FileDialog::new()
            .set_title("Download into folder")
            .pick_folder()
    {
        t.transfer(
            Direction::Download,
            parent.join(&name),
            t.files.child(&name),
        );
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
    let f = &t.files;
    if let Some(j) = f.jobs.last() {
        let text = if j.error.is_some() {
            "Failed"
        } else if !j.done {
            "Copying"
        } else if j.direction == Direction::Stage {
            "Ready to copy"
        } else {
            "Complete"
        };
        if ui
            .add_sized(
                [ui.available_width(), 26.],
                Button::new(format!(
                    "Transfers ({})   ·   {}   {}",
                    f.jobs.len(),
                    text,
                    size(j.bytes)
                ))
                .truncate(),
            )
            .clicked()
        {
            request = Some(Request::Transfers);
        }
        if j.direction == Direction::Stage
            && j.done
            && j.error.is_none()
            && ui.button("Copy file to clipboard").clicked()
        {
            request = copy_local(&j.local);
        }
    } else {
        ui.vertical_centered(|ui| {
            ui.weak("Drop files here   ·   Ctrl / Cmd + V to paste");
        });
    }
    request
}
