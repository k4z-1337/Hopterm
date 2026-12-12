use super::Terminal;
use alacritty_terminal::{
    term::cell::Flags,
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use egui::{Align2, Color32, Painter, Pos2, Rect, StrokeKind, Ui, pos2, vec2};

const DARK: [u32; 16] = [
    0x202632, 0xf98085, 0x68daaa, 0xf1c773, 0x83b7ff, 0xcfa2ff, 0x6ed9e9, 0xd3dae4, 0x8793a7,
    0xffa0a1, 0x90efbd, 0xf9da94, 0xa2ccff, 0xe0bbff, 0x95e9f3, 0xffffff,
];
const LIGHT: [u32; 16] = [
    0x111b2b, 0xb32336, 0x007147, 0x92620b, 0x1559b5, 0x7e399f, 0x096f80, 0xc1c8d0, 0x53617a,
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
        257 if dark => 0x0e1219,
        257 => 0xfafbfd,
        258 if dark => 0x87e4c0,
        258 => 0x14664e,
        259..=266 => palette[index - 259],
        267 if dark => 0xffffff,
        268 => 0x8793a7,
        _ if dark => 0xd8e1ed,
        _ => 0x1a2940,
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
    pub(super) fn paint(&self, ui: &Ui, bounds: Rect, viewport: Rect) {
        let bg = color(Color::Named(NamedColor::Background), self.dark);
        ui.painter().rect_filled(bounds, 0.0, bg);
        if !viewport.is_positive() || !ui.is_rect_visible(bounds) {
            return;
        }
        let painter = ui.painter_at(viewport);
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
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut background);
            }
            if flags.contains(Flags::DIM) {
                fg = fg.lerp_to_gamma(background, 0.45);
            }
            if content.selection.is_some_and(|s| s.contains(point)) {
                background = selection;
                fg = color(Color::Named(NamedColor::Foreground), self.dark);
            }
            if point == content.cursor.point && content.cursor.shape != CursorShape::Hidden {
                cursor = Some(rect);
                if self.focused && content.cursor.shape == CursorShape::Block {
                    background = cursor_color;
                    fg = bg;
                }
            }
            if background != bg {
                painter.rect_filled(rect, 0.0, background);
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
