use super::{Terminal, highlight::Mark};
use alacritty_terminal::{
    term::cell::Flags,
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use egui::{Align2, Color32, Painter, Pos2, Rect, StrokeKind, Ui, pos2, vec2};

const DARK: [u32; 16] = [
    0x202632, 0xff9394, 0x71f5b4, 0xffca76, 0x89baff, 0xc7a8ff, 0x6ed9e9, 0xe5eaf3, 0xa4b3c8,
    0xffa0a1, 0x90efbd, 0xf9da94, 0xa2ccff, 0xe0bbff, 0x95e9f3, 0xffffff,
];
const LIGHT: [u32; 16] = [
    0x111b2b, 0xb32336, 0x057050, 0xa25309, 0x1e5daa, 0x754eb4, 0x096f80, 0xc1c8d0, 0x52647c,
    0xcb324a, 0x08864b, 0xa36c04, 0x1470d1, 0x9044b9, 0x0a829c, 0xf7f9fb,
];

pub(super) fn rgb(index: usize, dark: bool) -> Rgb {
    let palette = if dark { DARK } else { LIGHT };
    let hex = match index {
        0..=15 => palette[index],
        16..=231 => {
            let channel = |n: usize| [0, 95, 135, 175, 215, 255][n % 6];
            let i = index - 16;
            return Rgb {
                r: channel(i / 36),
                g: channel(i / 6),
                b: channel(i),
            };
        }
        232..=255 => {
            let gray = 8 + (index - 232) as u8 * 10;
            return Rgb {
                r: gray,
                g: gray,
                b: gray,
            };
        }
        257 if dark => 0x0c111a,
        257 => 0xffffff,
        258 if dark => 0x71f5b4,
        258 => 0x057050,
        259..=266 => palette[index - 259],
        267 if dark => 0xffffff,
        268 if dark => 0x93a3bb,
        268 => 0x52647c,
        _ if dark => 0xe5eaf3,
        _ => 0x17253b,
    };
    Rgb {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
    }
}

fn color(value: Color, dark: bool) -> Color32 {
    let rgb = match value {
        Color::Named(name) => rgb(name as usize, dark),
        Color::Indexed(index) => rgb(index.into(), dark),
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
    /// The default fill beneath cells without an explicit background.
    pub fn background(dark: bool) -> Color32 {
        color(Color::Named(NamedColor::Background), dark)
    }

    pub(super) fn paint(&mut self, ui: &Ui, viewport: Rect) {
        let bg = Self::background(self.dark);
        if !viewport.is_positive() || !ui.is_rect_visible(viewport) {
            return;
        }
        let painter = ui.painter_at(viewport);
        self.highlight.update(&self.term);
        let content = self.term.renderable_content();
        let cursor_color = color(Color::Named(NamedColor::Cursor), self.dark);
        let selection = if self.dark {
            Color32::from_rgb(45, 76, 108)
        } else {
            Color32::from_rgb(185, 219, 255)
        };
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
                color(Color::Named(name.to_bright()), self.dark)
            } else {
                color(cell.fg, self.dark)
            };
            let mut background = color(cell.bg, self.dark);
            let mark = self.highlight.get(point, content.display_offset);
            // Smart colors only touch text the program left in default colors.
            if let Some(Mark::Smart(kind)) = mark
                && cell.fg == Color::Named(NamedColor::Foreground)
                && cell.bg == Color::Named(NamedColor::Background)
                && !flags.contains(Flags::INVERSE)
            {
                fg = kind.color(self.dark);
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut background);
            }
            if flags.contains(Flags::DIM) {
                fg = fg.lerp_to_gamma(background, 0.45);
            }
            if let Some(Mark::Tint(tint)) = mark {
                (background, fg) = tint.colors(self.dark);
            }
            if content.selection.is_some_and(|s| s.contains(point)) {
                background = selection;
                fg = color(Color::Named(NamedColor::Foreground), self.dark);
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
