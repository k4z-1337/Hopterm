use super::{Scroll, Terminal, TerminalEvent};
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Point, Side},
    selection::{Selection, SelectionType},
    term::{TermMode, viewport_to_point},
};
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton, Pos2, Rect, Response, Ui};
use hopterm_ui::Button;

pub(super) enum Review {
    Confirm(String),
    Reject(&'static str),
}

const MAX_PASTE: usize = 64 * 1024;

fn hidden_control(c: char) -> bool {
    (c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

impl Terminal {
    fn send(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        self.term.selection = None;
        if self.term.grid().display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
        }
        self.events.push(TerminalEvent::Input(bytes));
    }

    /// Queue a user-initiated text paste. Newlines or tabs need confirmation.
    /// OSC clipboard requests never enter this path.
    pub fn paste(&mut self, text: &str) {
        if self.review.is_some() || text.is_empty() {
            return;
        }
        if text.len() > MAX_PASTE {
            self.review = Some(Review::Reject("Paste is larger than 64 KiB."));
        } else if text.chars().any(hidden_control) {
            self.review = Some(Review::Reject(
                "Paste contains unsafe control or direction characters.",
            ));
        } else if text.contains(['\n', '\r', '\t']) {
            let clean = text.replace("\r\n", "\n").replace('\r', "\n");
            self.review = Some(Review::Confirm(clean.trim_end_matches('\n').to_owned()));
        } else {
            self.send_paste(text);
        }
    }

    fn send_paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
            self.send(format!("\x1b[200~{text}\x1b[201~").into_bytes());
        } else {
            self.send(text.replace('\n', "\r").into_bytes());
        }
    }

    pub(super) fn review_paste(&mut self, ui: &Ui, id: egui::Id) {
        let dialog = egui::Modal::new(id.with("paste")).show(ui.ctx(), |ui| {
            ui.set_max_width(440.0);
            ui.heading("Review paste");
            match self.review.as_ref() {
                Some(Review::Confirm(text)) => {
                    ui.label("Newlines can run commands. Trailing line breaks were removed.");
                    egui::ScrollArea::vertical()
                        .max_height(190.0)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(text).monospace()).wrap());
                        });
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(Button::new("Cancel")).clicked() {
                            ui.close();
                        }
                        ui.add(Button::primary("Paste into terminal")).clicked()
                    })
                    .inner
                }
                Some(Review::Reject(reason)) => {
                    ui.label(*reason);
                    if ui.add(Button::new("Dismiss")).clicked() {
                        ui.close();
                    }
                    false
                }
                None => false,
            }
        });
        if dialog.inner || dialog.should_close() {
            if let Some(Review::Confirm(text)) = self.review.take()
                && dialog.inner
            {
                self.send_paste(&text);
            }
            self.request_focus();
            ui.ctx().request_repaint();
        }
    }

    fn copy_or_interrupt(&mut self, ui: &Ui, signal: u8) {
        if let Some(text) = self.selected_text().filter(|s| !s.is_empty()) {
            ui.ctx().copy_text(text);
        } else if !cfg!(target_os = "macos") && !ui.input(|i| i.modifiers.shift) {
            // egui-winit translates Ctrl+C and Ctrl+X into clipboard events.
            self.send(vec![signal]);
        }
    }

    pub(super) fn keyboard(&mut self, ui: &Ui) {
        let (events, mods) = ui.input(|i| (i.events.clone(), i.modifiers));
        for event in events {
            match event {
                Event::Copy => self.copy_or_interrupt(ui, 3),
                Event::Cut => self.copy_or_interrupt(ui, 24),
                Event::Paste(text) => self.paste(&text),
                Event::Ime(ImeEvent::Preedit(text)) => self.preedit = text,
                Event::Ime(ImeEvent::Disabled) => self.preedit.clear(),
                Event::Ime(ImeEvent::Commit(text)) => {
                    self.preedit.clear();
                    if !text.chars().any(char::is_control) {
                        self.send(text.into_bytes());
                    }
                }
                Event::Text(text)
                    if self.preedit.is_empty() && !text.chars().any(char::is_control) =>
                {
                    let mut data = text.into_bytes();
                    if mods.alt && !mods.ctrl && !cfg!(target_os = "macos") {
                        data.insert(0, 0x1b);
                    }
                    self.send(data);
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if self.preedit.is_empty() => {
                    if modifiers.shift && matches!(key, Key::PageUp | Key::PageDown) {
                        let rows = self.size.rows as i32;
                        self.user_scroll = self.user_scroll.saturating_add(if key == Key::PageUp {
                            rows
                        } else {
                            -rows
                        });
                        self.term.scroll_display(if key == Key::PageUp {
                            Scroll::PageUp
                        } else {
                            Scroll::PageDown
                        });
                    } else if modifiers.ctrl && key == Key::C && self.selected_text().is_some() {
                        self.copy_or_interrupt(ui, 3);
                    } else if let Some(bytes) = encode(key, modifiers, *self.term.mode()) {
                        self.send(bytes);
                    }
                }
                _ => {}
            }
            if self.review.is_some() {
                break;
            }
        }
    }

    pub(super) fn location(&self, viewport: Rect, pos: Pos2) -> (Point, Side) {
        let col = ((pos.x - viewport.left()) / self.cell.x).max(0.0);
        let row = ((pos.y - viewport.top()) / self.cell.y).max(0.0);
        let point = Point::new(
            (row as usize).min(self.size.screen_lines() - 1),
            Column((col as usize).min(self.size.columns() - 1)),
        );
        let side = if col.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (
            viewport_to_point(self.term.grid().display_offset(), point),
            side,
        )
    }

    pub(super) fn reports_mouse(&self, ui: &Ui) -> bool {
        let mode = self.term.mode();
        mode.intersects(TermMode::MOUSE_MODE)
            && mode.contains(TermMode::SGR_MOUSE)
            && !ui.input(|i| i.modifiers.shift)
    }

    pub(super) fn pointer(&mut self, ui: &Ui, response: &Response, viewport: Rect) {
        let (shift, scroll, origin, hover) = ui.input(|i| {
            (
                i.modifiers.shift,
                i.smooth_scroll_delta.y,
                i.pointer.press_origin(),
                i.pointer.hover_pos(),
            )
        });
        let mode = *self.term.mode();
        let report = self.reports_mouse(ui);
        if response.hovered() && scroll != 0.0 {
            self.wheel += scroll / self.cell.y;
            let lines = (self.wheel as i32).clamp(-100, 100);
            self.wheel -= lines as f32;
            if lines != 0 {
                if report && let Some(pos) = hover {
                    self.mouse(
                        viewport,
                        pos,
                        if lines > 0 { 64 } else { 65 },
                        false,
                        lines.unsigned_abs() as usize,
                    );
                } else if !shift && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
                {
                    let key = if lines > 0 {
                        Key::ArrowUp
                    } else {
                        Key::ArrowDown
                    };
                    if let Some(bytes) = encode(key, Modifiers::NONE, mode) {
                        self.send(bytes.repeat(lines.unsigned_abs() as usize));
                    }
                } else {
                    self.user_scroll = self.user_scroll.saturating_add(lines);
                    self.term.scroll_display(Scroll::Delta(lines));
                }
            }
        }
        let Some(pos) = response.interact_pointer_pos() else {
            return;
        };
        if report {
            for (button, code) in [(PointerButton::Primary, 0), (PointerButton::Secondary, 2)] {
                let clicked = response.clicked_by(button);
                if clicked || response.drag_started_by(button) {
                    self.mouse(viewport, origin.unwrap_or(pos), code, false, 1);
                }
                if response.dragged_by(button)
                    && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                {
                    self.mouse(viewport, pos, code + 32, false, 1);
                }
                if clicked || response.drag_stopped_by(button) {
                    self.mouse(viewport, pos, code, true, 1);
                }
            }
            return;
        }
        let (point, side) = self.location(viewport, pos);
        if response.triple_clicked() {
            self.term.selection = Some(Selection::new(SelectionType::Lines, point, side));
        } else if response.double_clicked() {
            self.term.selection = Some(Selection::new(SelectionType::Semantic, point, side));
        } else if response.clicked() {
            self.term.selection = None;
        } else if response.drag_started_by(PointerButton::Primary) {
            let (start, edge) = self.location(viewport, origin.unwrap_or(pos));
            self.term.selection = Some(Selection::new(SelectionType::Simple, start, edge));
        }
        if (response.dragged_by(PointerButton::Primary)
            || response.drag_stopped_by(PointerButton::Primary))
            && let Some(selection) = &mut self.term.selection
        {
            selection.update(point, side);
        }
    }

    fn mouse(&mut self, viewport: Rect, pos: Pos2, button: u8, release: bool, count: usize) {
        let (point, _) = self.location(viewport, pos);
        let end = if release { 'm' } else { 'M' };
        let x = point.column.0 + 1;
        let y = point.line.0.max(0) + 1;
        self.send(
            format!("\x1b[<{button};{x};{y}{end}")
                .repeat(count)
                .into_bytes(),
        );
    }
}

fn encode(key: Key, mods: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    use Key::*;
    if mods.mac_cmd {
        return None;
    }
    let modifier = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
    let code = match key {
        Escape => 27,
        Enter => 13,
        Backspace if mods.ctrl => 8,
        Backspace => 127,
        Tab if mods.shift => return Some(b"\x1b[Z".to_vec()),
        Tab => 9,
        ArrowUp | ArrowDown | ArrowRight | ArrowLeft | Home | End | F1 | F2 | F3 | F4 => {
            let suffix = match key {
                ArrowUp => 'A',
                ArrowDown => 'B',
                ArrowRight => 'C',
                ArrowLeft => 'D',
                Home => 'H',
                End => 'F',
                F1 => 'P',
                F2 => 'Q',
                F3 => 'R',
                _ => 'S',
            };
            if modifier > 1 {
                return Some(format!("\x1b[1;{modifier}{suffix}").into_bytes());
            }
            let app = mode.contains(TermMode::APP_CURSOR) || matches!(key, F1 | F2 | F3 | F4);
            return Some(vec![27, if app { b'O' } else { b'[' }, suffix as u8]);
        }
        Insert | Delete | PageUp | PageDown | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12 => {
            let n = match key {
                Insert => 2,
                Delete => 3,
                PageUp => 5,
                PageDown => 6,
                F5 => 15,
                F6 => 17,
                F7 => 18,
                F8 => 19,
                F9 => 20,
                F10 => 21,
                F11 => 23,
                _ => 24,
            };
            let text = if modifier == 1 {
                format!("\x1b[{n}~")
            } else {
                format!("\x1b[{n};{modifier}~")
            };
            return Some(text.into_bytes());
        }
        _ if mods.ctrl && !mods.alt => match key {
            Space | Num2 => 0,
            OpenBracket => 27,
            Backslash => 28,
            CloseBracket => 29,
            Num6 => 30,
            Minus | Slash => 31,
            _ if key.name().len() == 1 && key.name().as_bytes()[0].is_ascii_uppercase() => {
                key.name().as_bytes()[0] & 31
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(if mods.alt { vec![27, code] } else { vec![code] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_review_does_not_turn_enter_into_paste_approval() {
        let ctx = egui::Context::default();
        let mut terminal = Terminal::new(40, 8);
        terminal.paste("first line\nsecond line");
        for key in [None, None, Some(Key::Enter), Some(Key::Escape)] {
            let mut raw = egui::RawInput::default();
            if let Some(key) = key {
                raw.events.push(Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let events = terminal.show(ui);
                    assert!(!events.iter().any(|e| matches!(e, TerminalEvent::Input(_))));
                });
            });
            assert_eq!(terminal.review.is_some(), key != Some(Key::Escape));
            assert!(terminal.drain_events().is_empty());
        }
    }
}
