use super::{FileSnapshot, MAX_TEXT_BYTES, TextEncoding, cancel, relay};
use crate::{model::Secret, style::*};
use egui::{
    text::{CCursor, CCursorRange},
    *,
};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Default, Debug)]
enum Endings {
    #[default]
    Lf,
    CrLf,
    Cr,
    Mixed,
}

fn endings(text: &str) -> Endings {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() > crlf;
    let cr = text.matches('\r').count() > crlf;
    match (crlf > 0, lf, cr) {
        (false, _, false) => Endings::Lf,
        (false, false, true) => Endings::Cr,
        (true, false, false) => Endings::CrLf,
        _ => Endings::Mixed,
    }
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn encoding_name(encoding: TextEncoding) -> &'static str {
    match encoding {
        TextEncoding::Utf8 => "UTF-8",
        TextEncoding::Utf8Bom => "UTF-8 BOM",
        TextEncoding::Utf16Le => "UTF-16 LE BOM",
        TextEncoding::Utf16Be => "UTF-16 BE BOM",
        TextEncoding::Latin1 => "ISO-8859-1",
    }
}

#[derive(Default)]
pub(super) struct Editor {
    text: Secret,
    pub(super) encoding: TextEncoding,
    original_encoding: TextEncoding,
    ending: Endings,
    dirty: bool,
    discard: bool,
    paste_rejected: bool,
    pub(super) preview_only: bool,
    searching: bool,
    find: Secret,
    replacement: Secret,
    offset: usize,
    note: Option<String>,
    pub(super) copy_name: Option<String>,
}

fn id(s: &str) -> Id {
    Id::new(("remote-editor", s))
}

impl Editor {
    pub(super) fn load_file(&mut self, file: &FileSnapshot) {
        if let (Some(text), Some(encoding)) = (file.text(), file.encoding()) {
            self.load(text);
            self.encoding = encoding;
            self.original_encoding = encoding;
            self.preview_only = file.preview_only();
        }
    }

    pub(super) fn load(&mut self, text: &str) {
        self.ending = endings(text);
        self.text = Secret::new(normalize(text));
    }

    pub(super) fn clear_history(&self, ctx: &Context) {
        // A subsequent editor must never get another file's undo stack.
        for field in ["body", "name", "query", "replace"] {
            TextEdit::store_state(ctx, id(field), Default::default());
        }
    }

    fn length(&self) -> Result<usize, &'static str> {
        self.encoding
            .encoded_len(&self.text, self.ending == Endings::CrLf)
    }

    fn buffer_limit(&self) -> usize {
        // UTF-16 and Latin-1 can take more space in egui's UTF-8 buffer
        // than they occupy on the server. The actual wire limit stays fixed.
        match self.encoding {
            TextEncoding::Utf8 | TextEncoding::Utf8Bom => MAX_TEXT_BYTES,
            _ => MAX_TEXT_BYTES * 2,
        }
    }

    pub(super) fn encoded(&self) -> Option<Secret> {
        self.length().ok()?;
        Some(Secret::new(match self.ending {
            Endings::Lf => self.text.to_string(),
            Endings::CrLf => self.text.replace('\n', "\r\n"),
            Endings::Cr => self.text.replace('\n', "\r"),
            Endings::Mixed => return None,
        }))
    }

    fn next(&mut self) -> Option<Range<usize>> {
        let query = self.find.as_str();
        if query.is_empty() {
            return None;
        }
        let start = self
            .text
            .get(self.offset..)
            .and_then(|s| s.find(query))
            .map(|n| self.offset + n)
            .or_else(|| self.text.find(query))?;
        self.offset = start + query.len();
        let from = self.text[..start].chars().count();
        Some(from..from + query.chars().count())
    }

    fn replace_all(&mut self) -> &'static str {
        let query = self.find.as_str();
        if query.is_empty() {
            return "Enter text to find.";
        }
        let count = self.text.matches(query).count();
        if count == 0 {
            return "No matches.";
        }
        // Bound the allocation before expanding thousands of short matches.
        let extra = self
            .replacement
            .len()
            .saturating_sub(query.len())
            .saturating_mul(count);
        if self.text.len().saturating_add(extra) > self.buffer_limit() {
            return "Result exceeds 256 KiB.";
        }
        let changed = Secret::new(self.text.replace(query, &self.replacement));
        if let Err(error) = self
            .encoding
            .encoded_len(&changed, self.ending == Endings::CrLf)
        {
            return error;
        }
        self.text = changed;
        self.offset = 0;
        self.dirty = true;
        "Replaced all matches."
    }

    fn search(&mut self, ui: &mut Ui) -> Option<Range<usize>> {
        let mut next = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F3));
        ui.horizontal_wrapped(|ui| {
            let query = ui.add(
                TextEdit::singleline(&mut *self.find)
                    .id(id("query"))
                    .hint_text("Find text")
                    .char_limit(1024)
                    .desired_width(150.),
            );
            if query.changed() {
                self.offset = 0;
                self.note = None;
            }
            next |= query.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            next |= ui
                .add(ActionButton::new("Next").with_icon(Icon::Next))
                .clicked();
            if self.preview_only {
                if let Some(message) = &self.note {
                    ui.weak(message);
                }
                return;
            }
            ui.add(
                TextEdit::singleline(&mut *self.replacement)
                    .id(id("replace"))
                    .hint_text("Replace with")
                    .char_limit(1024)
                    .desired_width(150.),
            );
            if ui
                .add_enabled(!self.find.is_empty(), ActionButton::new("Replace all"))
                .clicked()
            {
                self.note = Some(self.replace_all().into());
            }
            if let Some(message) = &self.note {
                ui.weak(message);
            }
        });
        if next {
            let hit = self.next();
            self.note = hit.is_none().then(|| "No matches.".into());
            hit
        } else {
            None
        }
    }

    fn body(&mut self, ui: &mut Ui, hit: Option<Range<usize>>) {
        let height = (ui.ctx().content_rect().height() - 370.).clamp(125., 535.);
        let body_id = id("body");
        if let Some(hit) = &hit {
            let mut state = TextEdit::load_state(ui.ctx(), body_id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(hit.start),
                CCursor::new(hit.end),
            )));
            TextEdit::store_state(ui.ctx(), body_id, state);
            ui.memory_mut(|m| m.request_focus(body_id));
        }
        if !self.preview_only && ui.memory(|m| m.has_focus(body_id)) {
            // Normalize Windows newlines before egui applies its character
            // limit. Otherwise a truncated CRLF paste could shrink back below
            // the wire limit and become silently saveable.
            ui.input_mut(|i| {
                i.events.retain_mut(|event| {
                    let (Event::Text(text) | Event::Paste(text)) = event else {
                        return true;
                    };
                    if text.len() <= 2 * MAX_TEXT_BYTES && text.contains('\r') {
                        *text = normalize(text);
                    }
                    // Keep unrepresentable characters visible so the user
                    // can correct them or choose UTF-8 for a new copy.
                    if text.len() > self.buffer_limit()
                        || text.contains('\0')
                        || text.chars().count() > MAX_TEXT_BYTES
                    {
                        self.paste_rejected = true;
                        return false;
                    }
                    true
                });
            });
        }
        Frame::new()
            .stroke(Stroke::new(1.0_f32, line(ui)))
            .fill(sunken(ui))
            .corner_radius(3)
            .inner_margin(7)
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("code")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut view;
                        let buffer: &mut dyn TextBuffer = if self.preview_only {
                            view = self.text.as_str();
                            &mut view
                        } else {
                            &mut *self.text
                        };
                        let output = TextEdit::multiline(buffer)
                            .code_editor()
                            .id(body_id)
                            // One character beyond the wire limit leaves a visible
                            // error and prevents saving a silently truncated paste.
                            .char_limit(MAX_TEXT_BYTES + 1)
                            .frame(false)
                            .desired_width(f32::INFINITY)
                            .min_size(vec2(ui.available_width(), height))
                            .show(ui);
                        if !self.preview_only && output.response.changed() {
                            if self.text.contains('\r') {
                                self.text = Secret::new(normalize(&self.text));
                            }
                            self.dirty = true;
                            self.paste_rejected = false;
                            self.offset = 0;
                            self.note = None;
                        }
                        if let Some(hit) = hit {
                            let rect = output.galley.pos_from_cursor(CCursor::new(hit.end));
                            ui.scroll_to_rect(
                                rect.translate(output.galley_pos.to_vec2()),
                                Some(Align::Center),
                            );
                        }
                    });
            });
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        available: bool,
        original: Option<&str>,
    ) -> (bool, bool) {
        let find = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F));
        let mut save = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S));
        let escaped = !Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Escape));
        if find {
            self.searching = true;
            ui.memory_mut(|m| m.request_focus(id("query")));
        }
        let escape_search = escaped && self.searching;
        if escape_search {
            self.searching = false;
        }
        if let Some(name) = &mut self.copy_name {
            ui.horizontal(|ui| {
                ui.strong("File name");
                ui.add(
                    TextEdit::singleline(name)
                        .id(id("name"))
                        .hint_text("New file in the same folder")
                        .desired_width(f32::INFINITY),
                );
            });
        }

        ui.horizontal_wrapped(|ui| {
            let label = if self.preview_only {
                "Find"
            } else {
                "Find & replace"
            };
            if ui
                .add(ActionButton::new(label).selected(self.searching))
                .on_hover_text("Ctrl+F to find · F3 for next match")
                .clicked()
            {
                self.searching = !self.searching;
                if self.searching {
                    ui.memory_mut(|m| m.request_focus(id("query")));
                }
            }
            ui.separator();
            if self.copy_name.is_some() && !self.preview_only {
                ComboBox::from_id_salt("new-file-encoding")
                    .selected_text(encoding_name(self.encoding))
                    .width(135.)
                    .show_ui(ui, |ui| {
                        use TextEncoding::*;
                        for encoding in [Utf8, Utf8Bom, Utf16Le, Utf16Be, Latin1] {
                            if ui
                                .selectable_value(
                                    &mut self.encoding,
                                    encoding,
                                    encoding_name(encoding),
                                )
                                .changed()
                            {
                                self.paste_rejected = false;
                            }
                        }
                    });
            } else {
                ui.weak(encoding_name(self.encoding));
            }
            if self.preview_only {
                ui.colored_label(accent(ui), "Read only");
                return;
            }
            for (choice, label) in [
                (Endings::Lf, "LF"),
                (Endings::CrLf, "CRLF"),
                (Endings::Cr, "CR"),
            ] {
                if ui
                    .add(ActionButton::new(label).selected(self.ending == choice))
                    .clicked()
                    && self.ending != choice
                {
                    self.ending = choice;
                    self.dirty = true;
                }
            }
            if let Ok(length) = self.length() {
                ui.weak(format!(
                    "{} lines   ·   {}",
                    self.text.matches('\n').count() + 1,
                    size(length as u64)
                ));
            }
            if self.dirty {
                ui.colored_label(accent(ui), "Modified");
            }
        });
        let hit = if self.searching {
            self.search(ui)
        } else {
            None
        };
        self.body(ui, hit);
        if self.preview_only {
            ui.weak(
                "Windows OpenSSH reports inconsistent permissions. You can find and copy text.",
            );
            return (
                ui.add(ActionButton::new("Close")).clicked() || (escaped && !escape_search),
                false,
            );
        }

        let name_ok = self.copy_name.as_ref().is_none_or(|s| {
            !s.trim().is_empty()
                && relay::valid_name(s)
                && Some(s.as_str()) != original
                && !(s.starts_with(".hopterm-") && s.ends_with(".part"))
        });
        let length = self.length();
        if self.paste_rejected {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Paste skipped. Use text up to 256 KiB without NUL bytes.",
                );
                if ui.add(ActionButton::new("Dismiss")).clicked() {
                    self.paste_rejected = false;
                }
            });
        } else if let Err(error) = length {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        } else if self.ending == Endings::Mixed {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Mixed line endings. Choose LF, CRLF or CR before saving.",
            );
        } else if !name_ok {
            ui.weak("Enter a new file name without a folder path.");
        } else if self.copy_name.is_some() {
            ui.weak("Create a private file. An existing name stops the save.");
        } else {
            ui.weak(
                "Save replaces this file after checking its original contents and access mode.",
            );
        }
        if self.discard {
            return ui
                .horizontal_wrapped(|ui| {
                    ui.strong("Discard unsaved changes?");
                    if danger(ui, "Discard").clicked() {
                        return (true, false);
                    }
                    if cancel(ui, "Keep editing") {
                        self.discard = false;
                    }
                    (false, false)
                })
                .inner;
        }

        let can_save = available
            && name_ok
            && length.is_ok()
            && !self.paste_rejected
            && self.ending != Endings::Mixed
            && (self.dirty || self.copy_name.is_some());
        ui.horizontal_wrapped(|ui| {
            let label = if self.copy_name.is_some() {
                "Create file"
            } else {
                "Save"
            };
            save |= ui
                .add_enabled(can_save, ActionButton::primary(label).with_icon(Icon::Save))
                .on_hover_text("Save on server · Ctrl+S")
                .clicked();
            if let Some(name) = original {
                if self.copy_name.is_none() {
                    if action_button(ui, "Save a copy…", Icon::Copy).clicked() {
                        self.copy_name = Some(format!("{name}.copy"));
                        ui.memory_mut(|m| m.request_focus(id("name")));
                        return (false, false);
                    }
                } else if ui.add(ActionButton::new("Back to original")).clicked() {
                    self.copy_name = None;
                    self.encoding = self.original_encoding;
                    self.paste_rejected = false;
                    return (false, false);
                }
            }
            if ui.add(ActionButton::new("Close")).clicked() || (escaped && !escape_search) {
                self.discard = self.dirty;
                return (!self.dirty, false);
            }
            (false, save && can_save)
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newline_conversion_preserves_final_break_and_requires_explicit_mixed_choice() {
        let mut editor = Editor::default();
        for original in ["hello\nworld\n", "one\r\ntwo", "three\rfour\r", "", "αβ"] {
            editor.load(original);
            assert_eq!(editor.encoded().unwrap().as_str(), original);
        }
        editor.load("α\r\nβ\rγ\n");
        assert_eq!(editor.ending, Endings::Mixed);
        assert!(editor.encoded().is_none());
        editor.ending = Endings::CrLf;
        assert_eq!(editor.encoded().unwrap().as_str(), "α\r\nβ\r\nγ\r\n");
        editor.load(&"\n".repeat(MAX_TEXT_BYTES));
        editor.ending = Endings::CrLf;
        assert!(editor.encoded().is_none());
    }

    #[test]
    fn search_uses_character_ranges_and_limits_replacement_expansion() {
        let mut editor = Editor::default();
        editor.load("文β\nβ");
        editor.find.push('β');
        assert_eq!(editor.next(), Some(1..2));
        assert_eq!(editor.next(), Some(3..4));
        assert_eq!(editor.next(), Some(1..2));
        editor.replacement.push('a');
        editor.replace_all();
        assert_eq!(editor.text.as_str(), "文a\na");
        assert!(editor.dirty);
        editor.load(&"β".repeat(1024));
        editor.replacement = "abc".repeat(100).into();
        assert_eq!(editor.replace_all(), "Result exceeds 256 KiB.");
        assert_eq!(editor.text.len(), 2048);
    }

    #[test]
    fn windows_preview_blocks_typing_replace_and_save() {
        let mut editor = Editor {
            preview_only: true,
            searching: true,
            ..Default::default()
        };
        editor.load("immutable\r\n");
        let ctx = Context::default();
        for events in [
            vec![],
            vec![
                Event::Paste("ignored".into()),
                Event::Key {
                    key: Key::S,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::COMMAND,
                },
            ],
        ] {
            ctx.memory_mut(|m| m.request_focus(id("body")));
            let _ = ctx.run(
                RawInput {
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        assert_eq!(editor.show(ui, true, Some("test.txt")), (false, false));
                    });
                },
            );
        }
        assert_eq!(editor.text.as_str(), "immutable\n");
        assert!(!editor.dirty);
    }

    #[test]
    fn minimum_window_keeps_editor_footer_and_draft_confirmation_visible() {
        let mut editor = Editor::default();
        editor.load("Line one\nLine two\n");
        editor.dirty = true;
        editor.searching = true;
        editor.copy_name = Some("copy.txt".into());
        let ctx = Context::default();
        crate::style::install_fonts(&ctx);
        crate::style::style(&ctx, crate::model::Theme::Midnight);
        for dimensions in [vec2(860., 560.), vec2(1280., 784.)] {
            for discard in [false, true] {
                editor.discard = discard;
                let mut visible = false;
                for _ in 0..4 {
                    let input = RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, dimensions)),
                        ..Default::default()
                    };
                    let output = ctx.run(input, |ctx| {
                        Modal::new(Id::new("test-editor"))
                            .frame(Frame::window(&ctx.style()).inner_margin(16))
                            .show(ctx, |ui| {
                                ui.set_width((dimensions.x - 96.).min(910.));
                                let height = dimensions.y - 72.;
                                ui.set_max_height(height);
                                ui.spacing_mut().item_spacing.y =
                                    if dimensions.y < 650. { 5. } else { 8. };
                                ScrollArea::vertical().max_height(height).show(ui, |ui| {
                                    ui.heading("Edit remote file");
                                    ui.monospace("/srv/app/report.txt");
                                    rule(ui);
                                    editor.show(ui, true, Some("report.txt"));
                                });
                            });
                    });
                    visible = output.shapes.iter().any(|s| match &s.shape {
                        Shape::Text(t) => {
                            t.galley.text()
                                == if discard {
                                    "Keep editing"
                                } else {
                                    "Create file"
                                }
                                && s.clip_rect
                                    .expand(1.)
                                    .contains_rect(Rect::from_min_size(t.pos, t.galley.size()))
                        }
                        _ => false,
                    });
                }
                assert!(visible, "clipped editor footer at {dimensions:?}");
            }
        }
    }
}

#[cfg(test)]
#[path = "native.rs"]
mod native;
