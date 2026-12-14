//! Terminal colors for one app theme.
//!
//! The desktop installs the scheme for its current theme into the egui
//! context with [Scheme::install]. Every pane, the native frame clear and
//! Smart colors then read the same values through [Scheme::current]. A scheme
//! whose brightness disagrees with the active visuals is ignored, so a caller
//! that switches only the egui style still gets a legible default.
use alacritty_terminal::vte::ansi::Rgb;
use egui::{Color32, Context, Id};

/// Colors as `0xRRGGBB`. `ansi` holds the 16 standard and bright colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub dark: bool,
    pub background: u32,
    pub foreground: u32,
    pub bright_foreground: u32,
    pub dim_foreground: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
}

impl Scheme {
    /// The dark terminal colors every dark theme used up to 1.6.10.
    pub const DARK: Self = Self {
        dark: true,
        background: 0x0c111a,
        foreground: 0xe5eaf3,
        bright_foreground: 0xffffff,
        dim_foreground: 0x93a3bb,
        cursor: 0x71f5b4,
        selection: 0x2d4c6c,
        ansi: [
            0x202632, 0xff9394, 0x71f5b4, 0xffca76, 0x89baff, 0xc7a8ff, 0x6ed9e9, 0xe5eaf3,
            0xa4b3c8, 0xffa0a1, 0x90efbd, 0xf9da94, 0xa2ccff, 0xe0bbff, 0x95e9f3, 0xffffff,
        ],
    };

    /// The light terminal colors every light theme used up to 1.6.10.
    pub const LIGHT: Self = Self {
        dark: false,
        background: 0xffffff,
        foreground: 0x17253b,
        bright_foreground: 0x17253b,
        dim_foreground: 0x52647c,
        cursor: 0x057050,
        selection: 0xb9dbff,
        ansi: [
            0x111b2b, 0xb32336, 0x057050, 0xa25309, 0x1e5daa, 0x754eb4, 0x096f80, 0xc1c8d0,
            0x52647c, 0xcb324a, 0x08864b, 0xa36c04, 0x1470d1, 0x9044b9, 0x0a829c, 0xf7f9fb,
        ],
    };

    pub fn fallback(dark: bool) -> Self {
        if dark { Self::DARK } else { Self::LIGHT }
    }

    fn id() -> Id {
        Id::new("hopterm-terminal-scheme")
    }

    /// Use these colors for every terminal drawn with this context.
    pub fn install(self, ctx: &Context) {
        ctx.data_mut(|d| d.insert_temp(Self::id(), self));
    }

    /// The installed scheme when it matches `dark`, otherwise the default.
    pub fn current(ctx: &Context, dark: bool) -> Self {
        ctx.data(|d| d.get_temp::<Self>(Self::id()))
            .filter(|s| s.dark == dark)
            .unwrap_or(Self::fallback(dark))
    }

    /// Resolve an alacritty color index, including the 256-color cube,
    /// grayscale ramp and the named foreground, background and dim colors.
    pub(super) fn rgb(&self, index: usize) -> Rgb {
        let hex = match index {
            0..=15 => self.ansi[index],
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
            257 => self.background,
            258 => self.cursor,
            259..=266 => self.ansi[index - 259],
            267 => self.bright_foreground,
            268 => self.dim_foreground,
            _ => self.foreground,
        };
        Rgb {
            r: (hex >> 16) as u8,
            g: (hex >> 8) as u8,
            b: hex as u8,
        }
    }

    pub fn color(&self, index: usize) -> Color32 {
        let rgb = self.rgb(index);
        Color32::from_rgb(rgb.r, rgb.g, rgb.b)
    }

    pub fn background_color(&self) -> Color32 {
        self.color(257)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_colors_resolve_from_the_scheme() {
        let s = Scheme::DARK;
        assert_eq!(s.color(256), Color32::from_rgb(0xe5, 0xea, 0xf3));
        assert_eq!(s.background_color(), Color32::from_rgb(0x0c, 0x11, 0x1a));
        assert_eq!(s.color(260), s.color(1));
        // The light scheme keeps 1.6.10's bright foreground, the plain text color.
        assert_eq!(Scheme::LIGHT.color(267), Scheme::LIGHT.color(256));
        assert_eq!(s.color(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(s.color(255), Color32::from_rgb(238, 238, 238));
    }

    #[test]
    fn a_scheme_for_the_other_brightness_is_ignored() {
        let ctx = Context::default();
        assert_eq!(Scheme::current(&ctx, true), Scheme::DARK);
        let warm = Scheme {
            background: 0x140f0e,
            ..Scheme::DARK
        };
        warm.install(&ctx);
        assert_eq!(Scheme::current(&ctx, true), warm);
        assert_eq!(Scheme::current(&ctx, false), Scheme::LIGHT);
    }
}
