//! Bridge Wayland's data device to the same file review used by winit on X11.
//! Keep the worker in the app so it stops before the native window is destroyed.
use egui::{Context, DroppedFile, Event, HoveredFile, Id, Pos2, RawInput, pos2};
use guth_wayland_dnd::{DndEvent, DragIcon, DropAction, FileDnd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

struct Wayland {
    device: FileDnd,
    icon: Option<DragIcon>,
}

#[derive(Default)]
pub struct Desktop {
    initialized: bool,
    // arboard shares an X11 selection server until the last handle is dropped.
    _clipboard: Option<arboard::Clipboard>,
    wayland: Option<Arc<Wayland>>,
    hover: Option<Pos2>,
    notice: Option<&'static str>,
}

fn key() -> Id {
    Id::new("hopterm-wayland-files")
}

impl Desktop {
    pub fn update(&mut self, ctx: &Context, frame: &eframe::Frame) -> Option<&'static str> {
        if !self.initialized {
            self.initialized = true;
            self._clipboard = arboard::Clipboard::new().ok();
            let wake = ctx.clone();
            if let Some(device) = FileDnd::attach(frame, move || wake.request_repaint()) {
                device.set_incoming_drop_policy(false, DropAction::Copy);
                device.set_outgoing_drag_action(Some(DropAction::Copy));
                let icon = image::load_from_memory(crate::ICON).ok().and_then(|image| {
                    let pixels = image.thumbnail(48, 48).into_rgba8();
                    DragIcon::new(
                        pixels.width() as u16,
                        pixels.height() as u16,
                        pixels.into_raw(),
                    )
                });
                let handle = Arc::new(Wayland { device, icon });
                // The worker's repaint callback already owns a Context. Avoid a cycle.
                ctx.data_mut(|data| data.insert_temp(key(), Arc::downgrade(&handle)));
                self.wayland = Some(handle);
            }
        }
        self.notice.take()
    }

    pub fn input(&mut self, ctx: &Context, input: &mut RawInput) {
        let Some(handle) = &self.wayland else { return };
        let mut drop_at = None;
        for event in handle.device.poll() {
            match event {
                DndEvent::Hovered { x, y } => self.hover = Some(pos2(x, y)),
                DndEvent::Left => self.hover = None,
                DndEvent::Dropped {
                    paths,
                    x,
                    y,
                    action,
                    completion_id,
                    ..
                } => {
                    self.hover = None;
                    // Never acknowledge a Move or Ask as successful. HopTerm copies only.
                    if let Some(id) = completion_id {
                        handle.device.complete_drop(id, false);
                    }
                    if action == DropAction::Copy
                        && completion_id.is_none()
                        && append_drop(input, pos2(x, y), paths)
                    {
                        drop_at = Some(pos2(x, y));
                    } else {
                        self.notice = Some("Drop up to 64 local files or folders to copy.");
                    }
                }
                DndEvent::DropFailed { .. } => {
                    self.hover = None;
                    self.notice = Some("Could not read these files. Use Upload instead.");
                }
                DndEvent::DragStartFailed { .. } => {
                    self.notice =
                        Some("Drag again while holding the mouse button, or use Copy file.");
                }
                DndEvent::WorkerUnavailable { .. } => {
                    self.wayland = None;
                    self.hover = None;
                    self.notice =
                        Some("Wayland file dragging unavailable. Use Upload or Download.");
                    break;
                }
                _ => {}
            }
        }
        if self.hover.is_some() {
            input.hovered_files.push(HoveredFile::default());
        }
        if let Some(point) = drop_at.or(self.hover) {
            // Surface coordinates already account for compositor scaling.
            input
                .events
                .push(Event::PointerMoved(point / ctx.zoom_factor()));
        }
    }
}

fn append_drop(input: &mut RawInput, point: Pos2, paths: Vec<PathBuf>) -> bool {
    if !input.dropped_files.is_empty()
        || !point.is_finite()
        || !(1..=64).contains(&paths.len())
        || paths.iter().any(|path| !path.is_absolute())
    {
        return false;
    }
    input
        .dropped_files
        .extend(paths.into_iter().map(|path| DroppedFile {
            path: Some(path),
            ..Default::default()
        }));
    true
}

/// Call only during the original held primary-button gesture, after staging succeeds.
pub fn start(ctx: &Context, path: &Path) -> bool {
    let Some(handle) = ctx.data(|data| data.get_temp::<Weak<Wayland>>(key())?.upgrade()) else {
        return false;
    };
    let paths = vec![path.to_owned()];
    if let Some(icon) = handle.icon.clone() {
        handle.device.start_drag_with_icon(paths, icon);
    } else {
        handle.device.start_drag(paths);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_paths_are_an_atomic_offer_and_never_merge() {
        let mut input = RawInput::default();
        let at = pos2(22.0, 40.0);
        let file = PathBuf::from("/tmp/a b");
        assert!(!append_drop(
            &mut input,
            at,
            vec![file.clone(), "relative".into()]
        ));
        assert!(!append_drop(&mut input, at, vec![file.clone(); 65]));
        assert!(input.dropped_files.is_empty());
        assert!(append_drop(&mut input, at, vec![file.clone()]));
        assert!(!append_drop(&mut input, at, vec!["/tmp/other".into()]));
        assert_eq!(input.dropped_files.len(), 1);
        assert_eq!(input.dropped_files[0].path.as_ref(), Some(&file));
    }

    #[test]
    fn no_wayland_worker_means_the_caller_can_offer_copy() {
        assert!(!start(&Context::default(), Path::new("/tmp/a")));
    }
}
