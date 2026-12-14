use super::{Scheme, Terminal, highlight::Mark};
use alacritty_terminal::{
    term::cell::Flags,
    vte::ansi::{Color, CursorShape, NamedColor},
};
use egui::{Align2, Color32, Painter, Pos2, Rect, StrokeKind, Ui, pos2, vec2};

fn color(value: Color, scheme: &Scheme) -> Color32 {
    let rgb = match value {
        Color::Named(name) => scheme.rgb(name as usize),
        Color::Indexed(index) => scheme.rgb(index.into()),
        Color::Spec(rgb) => rgb,
    };
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

/// Group consecutive ASCII cells into one text shape. Restart at the next
/// grid position after wide or combining characters so fallback fonts cannot
/// shift the rest of the line.
#[derive(Default)]
struct Run {
    text: String,
    origin: Pos2,
    color: Color32,
}

impl Run {
    fn flush(&mut self, painter: &Painter, terminal: &Terminal) {
        let text = self.text.trim_end_matches(' ');
        if !text.is_empty() {
            painter.text(
                self.origin,
                Align2::LEFT_CENTER,
                text,
                terminal.font.clone(),
                self.color,
            );
        }
        self.text.clear();
    }
}

impl Terminal {
    /// The default dark or light fill beneath cells without an explicit
    /// background. Themes may install their own with [Scheme::install].
    pub fn background(dark: bool) -> Color32 {
        Scheme::fallback(dark).background_color()
    }

    pub(super) fn paint(&mut self, ui: &Ui, viewport: Rect) {
        let scheme = self.scheme;
        let bg = scheme.background_color();
        if !viewport.is_positive() || !ui.is_rect_visible(viewport) {
            return;
        }
        let painter = ui.painter_at(viewport);
        self.highlight.update(&self.term);
        let content = self.term.renderable_content();
        let cursor_color = color(Color::Named(NamedColor::Cursor), &scheme);
        let selection = Color32::from_rgb(
            (scheme.selection >> 16) as u8,
            (scheme.selection >> 8) as u8,
            scheme.selection as u8,
        );
        let mut run = Run::default();
        let mut cursor = None;
        for indexed in content.display_iter {
            let point = indexed.point;
            let cell = indexed.cell;
            let flags = cell.flags;
            let x = viewport.left() + point.column.0 as f32 * self.cell.x;
            let y = viewport.top()
                + (point.line.0 + content.display_offset as i32) as f32 * self.cell.y;
            let rect = Rect::from_min_size(pos2(x, y), self.cell);
            let mut fg = if flags.contains(Flags::BOLD)
                && let Color::Named(name) = cell.fg
            {
                color(Color::Named(name.to_bright()), &scheme)
            } else {
                color(cell.fg, &scheme)
            };
            let mut background = color(cell.bg, &scheme);
            let mark = self.highlight.get(point, content.display_offset);
            // Smart colors only touch text the program left in default colors.
            if let Some(Mark::Smart(kind)) = mark
                && cell.fg == Color::Named(NamedColor::Foreground)
                && cell.bg == Color::Named(NamedColor::Background)
                && !flags.contains(Flags::INVERSE)
            {
                fg = kind.color_in(&scheme);
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut background);
            }
            if flags.contains(Flags::DIM) {
                fg = fg.lerp_to_gamma(background, 0.45);
            }
            if let Some(Mark::Tint(tint)) = mark {
                (background, fg) = tint.colors(scheme.dark);
            }
            if content.selection.is_some_and(|s| s.contains(point)) {
                background = selection;
                fg = color(Color::Named(NamedColor::Foreground), &scheme);
            }
            if background != bg {
                painter.rect_filled(rect, 0.0, background);
            }
            if point == content.cursor.point && content.cursor.shape != CursorShape::Hidden {
                let inset = (self.cell.y - self.font.size * 1.2).max(0.0) / 2.0;
                let caret = rect.shrink2(vec2(0., inset));
                cursor = Some(caret);
                if self.focused && content.cursor.shape == CursorShape::Block {
                    painter.rect_filled(caret, 0., cursor_color);
                    fg = bg;
                }
            }
            if flags.intersects(Flags::ALL_UNDERLINES) {
                painter.hline(rect.x_range(), rect.bottom() - 1.0, (1.0, fg));
            }
            if flags.contains(Flags::STRIKEOUT) {
                painter.hline(rect.x_range(), rect.center().y, (1.0, fg));
            }
            let special = !cell.c.is_ascii() || cell.zerowidth().is_some();
            if point.column.0 == 0 || special || run.color != fg {
                run.flush(&painter, self);
            }
            if run.text.is_empty() {
                run.origin = rect.left_center();
                run.color = fg;
            }
            if flags.intersects(
                Flags::HIDDEN | Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER,
            ) || cell.c.is_control()
            {
                run.text.push(' ');
            } else {
                run.text.push(cell.c);
                if let Some(chars) = cell.zerowidth() {
                    run.text.extend(chars);
                }
            }
            if special {
                run.flush(&painter, self);
            }
        }
        run.flush(&painter, self);

        if let Some(rect) = cursor {
            let shape = if self.focused {
                content.cursor.shape
            } else {
                CursorShape::HollowBlock
            };
            match shape {
                CursorShape::Beam => {
                    painter.vline(rect.left(), rect.y_range(), (2.0, cursor_color));
                }
                CursorShape::Underline => {
                    painter.hline(rect.x_range(), rect.bottom() - 1., (2.0, cursor_color));
                }
                CursorShape::HollowBlock => {
                    painter.rect_stroke(rect, 0., (1., cursor_color), StrokeKind::Inside);
                }
                _ => {}
            }
            if self.focused {
                ui.ctx().output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        rect: viewport,
                        cursor_rect: rect,
                    })
                });
                if !self.preedit.is_empty() {
                    let origin = rect.left_center();
                    let text = painter.layout_no_wrap(
                        self.preedit.clone(),
                        self.font.clone(),
                        cursor_color,
                    );
                    let area =
                        Rect::from_min_size(origin - vec2(0., text.size().y / 2.), text.size());
                    painter.rect_filled(area, 0., bg);
                    painter.galley(area.min, text, cursor_color);
                    painter.hline(area.x_range(), area.bottom(), (1., cursor_color));
                }
            }
        }
    }
}
