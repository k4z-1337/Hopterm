//! Themes, accent colors and density beyond the three legacy themes.
//!
//! `workspace.json` rejects unknown fields and theme names, so older HopTerm
//! versions, sync and backups only ever see `Settings.theme` as Dark, Light or
//! Classic blue. The richer choice lives in `appearance.json` beside it. That
//! file tolerates unknown and missing fields, and records the legacy theme it
//! was saved with: if an older version changed the theme in the meantime, the
//! workspace wins.
use crate::model::Theme;
use hopterm_terminal::Scheme;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

const FILE: &str = "appearance.json";
const SAVE_FAILED: &str = "Could not save appearance.json. The new look lasts until you quit.";

/// Colors as `0xRRGGBB`. Faces are button `[top, bottom, rim]` colors.
pub struct Palette {
    pub panel: u32,
    pub bg: u32,
    pub base: u32,
    pub hover: u32,
    pub sel: u32,
    pub border: u32,
    pub ink: u32,
    pub dim: u32,
    pub link: u32,
    pub good: u32,
    pub normal: [u32; 3],
    pub selected: [u32; 3],
    pub primary: [u32; 3],
}

pub struct ThemeDef {
    /// Stable identifier stored in appearance.json. Never rename one.
    pub id: &'static str,
    pub name: &'static str,
    /// The value written to workspace.json for older versions and sync.
    pub legacy: Theme,
    pub dark: bool,
    pub palette: Palette,
    /// Terminal colors. Dark and Light keep the 1.6.10 terminal exactly.
    pub terminal: Scheme,
}

const DARK_NORMAL: [u32; 3] = [0x364456, 0x242f3e, 0x526279];
const DARK_SELECTED: [u32; 3] = [0x1c3859, 0x285484, 0x689fdc];
const LIGHT_NORMAL: [u32; 3] = [0xffffff, 0xdde4ee, 0x98a6b8];
const LIGHT_SELECTED: [u32; 3] = [0xb2d1f7, 0xe1eeff, 0x4478b7];
const BLUE_PRIMARY: [u32; 3] = [0x3377c7, 0x1a5297, 0x76aff4];

/// The first three entries are the legacy themes with their 1.6.4 colors.
pub static THEMES: [ThemeDef; 10] = [
    ThemeDef {
        id: "dark",
        name: "Dark",
        legacy: Theme::Midnight,
        dark: true,
        palette: Palette {
            panel: 0x191f29,
            bg: 0x10151d,
            base: 0x242e3b,
            hover: 0x293546,
            sel: 0x203f60,
            border: 0x364255,
            ink: 0xe7ecf4,
            dim: 0xb7c4d5,
            link: 0x87bbff,
            good: 0x67e9b0,
            normal: DARK_NORMAL,
            selected: DARK_SELECTED,
            primary: BLUE_PRIMARY,
        },
        terminal: Scheme::DARK,
    },
    ThemeDef {
        id: "light",
        name: "Light",
        legacy: Theme::Paper,
        dark: false,
        palette: Palette {
            panel: 0xebeff4,
            bg: 0xffffff,
            base: 0xf8fbff,
            hover: 0xe3effe,
            sel: 0xdbeafe,
            border: 0xb9c3d1,
            ink: 0x17253b,
            dim: 0x384960,
            link: 0x1e5daa,
            good: 0x057050,
            normal: LIGHT_NORMAL,
            selected: LIGHT_SELECTED,
            primary: BLUE_PRIMARY,
        },
        terminal: Scheme::LIGHT,
    },
    ThemeDef {
        id: "classic",
        name: "Classic blue",
        legacy: Theme::Classic,
        dark: true,
        palette: Palette {
            panel: 0x17263b,
            bg: 0x101c30,
            base: 0x203857,
            hover: 0x305285,
            sel: 0x254b7c,
            border: 0x3b5882,
            ink: 0xf2f5ff,
            dim: 0xb7cae8,
            link: 0x76afff,
            good: 0x67e9b0,
            normal: DARK_NORMAL,
            selected: DARK_SELECTED,
            primary: BLUE_PRIMARY,
        },
        terminal: Scheme {
            dark: true,
            background: 0x0b1628,
            foreground: 0xeef2ff,
            bright_foreground: 0xffffff,
            dim_foreground: 0x9fb2d3,
            cursor: 0x76afff,
            selection: 0x254b7c,
            ansi: [
                0x22324c, 0xff9394, 0x71f5b4, 0xffca76, 0x89baff, 0xc7a8ff, 0x6ed9e9, 0xe5eaf3,
                0xa4b3c8, 0xffa0a1, 0x90efbd, 0xf9da94, 0xa2ccff, 0xe0bbff, 0x95e9f3, 0xffffff,
            ],
        },
    },
    ThemeDef {
        id: "graphite",
        name: "Graphite",
        legacy: Theme::Midnight,
        dark: true,
        palette: Palette {
            panel: 0x1f2023,
            bg: 0x151618,
            base: 0x2a2c30,
            hover: 0x34373c,
            sel: 0x3a4250,
            border: 0x44474d,
            ink: 0xe9eaec,
            dim: 0xb5b8be,
            link: 0x9ec3f5,
            good: 0x7fd8a0,
            normal: [0x3a3d42, 0x2a2c30, 0x56595f],
            selected: [0x2e3644, 0x3b4659, 0x7fa6d8],
            primary: [0x4a6fa5, 0x34537f, 0x8fb4e8],
        },
        terminal: Scheme {
            dark: true,
            background: 0x121314,
            foreground: 0xe9eaec,
            bright_foreground: 0xffffff,
            dim_foreground: 0x9a9da3,
            cursor: 0x9ec3f5,
            selection: 0x3a4250,
            ansi: [
                0x2a2c30, 0xf28b82, 0x8fd19e, 0xf2cc7a, 0x8ab4f8, 0xc5a3f0, 0x7fd3d9, 0xdcdde0,
                0x8a8d93, 0xf6a59e, 0xa8e0b4, 0xf7da9a, 0xa8c7fa, 0xd7bdf5, 0x9fe0e5, 0xffffff,
            ],
        },
    },
    ThemeDef {
        id: "polar",
        name: "Polar",
        legacy: Theme::Midnight,
        dark: true,
        palette: Palette {
            panel: 0x2e3440,
            bg: 0x242933,
            base: 0x3b4252,
            hover: 0x434c5e,
            sel: 0x3d5168,
            border: 0x4c566a,
            ink: 0xeceff4,
            dim: 0xb8c2d3,
            link: 0x88c0d0,
            good: 0xa3be8c,
            normal: [0x4a5366, 0x3b4252, 0x5e6a80],
            selected: [0x35506a, 0x426486, 0x88c0d0],
            primary: [0x4c7a99, 0x355a75, 0x8fc7d8],
        },
        terminal: Scheme {
            dark: true,
            background: 0x242933,
            foreground: 0xd8dee9,
            bright_foreground: 0xeceff4,
            dim_foreground: 0x9aa5b8,
            cursor: 0x88c0d0,
            selection: 0x3d5168,
            ansi: [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x616e88, 0xd57780, 0xb4d09c, 0xf0d79e, 0x94b4d4, 0xc5a0be, 0x8fbcbb, 0xeceff4,
            ],
        },
    },
    ThemeDef {
        id: "solarized-dark",
        name: "Solarized dark",
        legacy: Theme::Midnight,
        dark: true,
        palette: Palette {
            panel: 0x073642,
            bg: 0x002b36,
            base: 0x0b4250,
            hover: 0x11505f,
            sel: 0x14596b,
            border: 0x2b5d6b,
            ink: 0xeee8d5,
            dim: 0x9db0b0,
            link: 0x5aaee8,
            good: 0xa2b83a,
            normal: [0x155060, 0x0b4250, 0x35707f],
            selected: [0x0f5470, 0x17698a, 0x5aaee8],
            primary: [0x2678b8, 0x1a5a8c, 0x6cb6ea],
        },
        terminal: Scheme {
            dark: true,
            background: 0x002b36,
            foreground: 0xbcc5c2,
            bright_foreground: 0xeee8d5,
            dim_foreground: 0x657b83,
            cursor: 0x93a1a1,
            selection: 0x0f4a5a,
            ansi: [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x657b83, 0xcb4b16, 0x9eb31a, 0xd3a40a, 0x4aa3e8, 0x6c71c4, 0x3cc0b4, 0xfdf6e3,
            ],
        },
    },
    ThemeDef {
        id: "solarized-light",
        name: "Solarized light",
        legacy: Theme::Paper,
        dark: false,
        palette: Palette {
            panel: 0xeee8d5,
            bg: 0xfdf6e3,
            base: 0xfbf4e0,
            hover: 0xe8e0c6,
            sel: 0xd8e4e6,
            border: 0xc5bc9f,
            ink: 0x073642,
            dim: 0x4f666e,
            link: 0x1d6aa5,
            good: 0x5f7300,
            normal: [0xfdf6e3, 0xe6dec6, 0xb3aa8e],
            selected: [0xc9dde6, 0xe3eef0, 0x3f7fae],
            primary: [0x2a7ab8, 0x1d5e91, 0x6aa7d6],
        },
        terminal: Scheme {
            dark: false,
            background: 0xfdf6e3,
            foreground: 0x3e545c,
            bright_foreground: 0x073642,
            dim_foreground: 0x839496,
            cursor: 0x073642,
            selection: 0xd8e4e6,
            ansi: [
                0x073642, 0xc72a27, 0x667500, 0x8f6c00, 0x1f72b3, 0xb82a70, 0x1a8178, 0xa9a28c,
                0x657b83, 0xb5410f, 0x748500, 0x9c7600, 0x2a80c4, 0x5f63b8, 0x1f8f86, 0xeee8d5,
            ],
        },
    },
    ThemeDef {
        id: "ember",
        name: "Ember",
        legacy: Theme::Midnight,
        dark: true,
        palette: Palette {
            panel: 0x241d1b,
            bg: 0x181312,
            base: 0x312725,
            hover: 0x3c2f2b,
            sel: 0x5b3626,
            border: 0x4c3c37,
            ink: 0xf4ebe6,
            dim: 0xcbb7ad,
            link: 0xffaa70,
            good: 0x9fd68e,
            normal: [0x463733, 0x312725, 0x64514a],
            selected: [0x4d2e22, 0x6a3f2c, 0xe8925a],
            primary: [0xb8582a, 0x8c3f1c, 0xf09a65],
        },
        terminal: Scheme {
            dark: true,
            background: 0x140f0e,
            foreground: 0xf0e4dc,
            bright_foreground: 0xfff7f2,
            dim_foreground: 0xb3a096,
            cursor: 0xffaa70,
            selection: 0x5b3626,
            ansi: [
                0x3a2e2a, 0xff7a6b, 0xb5d98a, 0xffc46b, 0x8fb8e0, 0xe0a0c8, 0x8fd6c8, 0xe8dcd4,
                0x9c8578, 0xff9a8c, 0xc8e6a2, 0xffd690, 0xa9cbec, 0xeebbd9, 0xa8e3d7, 0xfff7f2,
            ],
        },
    },
    ThemeDef {
        id: "forest",
        name: "Forest",
        legacy: Theme::Midnight,
        dark: true,
        palette: Palette {
            panel: 0x1a2420,
            bg: 0x111915,
            base: 0x24312b,
            hover: 0x2c3b34,
            sel: 0x22503b,
            border: 0x384a41,
            ink: 0xe6f0ea,
            dim: 0xb2c6ba,
            link: 0x82d8a8,
            good: 0x9be3b0,
            normal: [0x334339, 0x24312b, 0x4c6156],
            selected: [0x1f4a37, 0x2a6249, 0x6ec796],
            primary: [0x2f7d57, 0x1f5d40, 0x75cfa0],
        },
        terminal: Scheme {
            dark: true,
            background: 0x0e1512,
            foreground: 0xe2eee6,
            bright_foreground: 0xf7fbf8,
            dim_foreground: 0x9fb4a8,
            cursor: 0x82d8a8,
            selection: 0x22503b,
            ansi: [
                0x24312b, 0xf08a7e, 0x82d8a8, 0xe8cf7a, 0x86b8e0, 0xc4a6e0, 0x7fd3c4, 0xdbe6df,
                0x7f958a, 0xf5a398, 0x9be3b0, 0xf0dc98, 0xa3cbec, 0xd4bcec, 0x9de0d4, 0xf7fbf8,
            ],
        },
    },
    ThemeDef {
        id: "high-contrast",
        name: "High contrast",
        legacy: Theme::Midnight,
        dark: true,
        palette: Palette {
            panel: 0x000000,
            bg: 0x000000,
            base: 0x121212,
            hover: 0x262626,
            sel: 0x1c4f8f,
            border: 0xd0d0d0,
            ink: 0xffffff,
            dim: 0xe6e6e6,
            link: 0xffdf4d,
            good: 0x4dff9f,
            normal: [0x262626, 0x121212, 0xd0d0d0],
            selected: [0x1c4f8f, 0x2563b0, 0xffdf4d],
            primary: [0x1f5fbf, 0x154a99, 0xffffff],
        },
        terminal: Scheme {
            dark: true,
            background: 0x000000,
            foreground: 0xffffff,
            bright_foreground: 0xffffff,
            dim_foreground: 0xc0c0c0,
            cursor: 0xffdf4d,
            selection: 0x1c4f8f,
            ansi: [
                0x4d4d4d, 0xff6b6b, 0x4dff9f, 0xffdf4d, 0x6cb4ff, 0xff8cff, 0x5ff5ff, 0xe6e6e6,
                0x9a9a9a, 0xff9a9a, 0x8cffc0, 0xffef99, 0xa3d0ff, 0xffb3ff, 0x9ffaff, 0xffffff,
            ],
        },
    },
];

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Accent {
    #[default]
    Theme,
    Blue,
    Teal,
    Green,
    Purple,
    Orange,
    Pink,
}

impl Accent {
    pub const ALL: [Self; 7] = [
        Self::Theme,
        Self::Blue,
        Self::Teal,
        Self::Green,
        Self::Purple,
        Self::Orange,
        Self::Pink,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Blue => "blue",
            Self::Teal => "teal",
            Self::Green => "green",
            Self::Purple => "purple",
            Self::Orange => "orange",
            Self::Pink => "pink",
        }
    }

    fn parse(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|a| a.id() == id)
            .unwrap_or_default()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Theme => "Theme default",
            Self::Blue => "Blue",
            Self::Teal => "Teal",
            Self::Green => "Green",
            Self::Purple => "Purple",
            Self::Orange => "Orange",
            Self::Pink => "Pink",
        }
    }

    /// The color this accent gives links in the theme.
    pub fn swatch(self, theme: &ThemeDef) -> u32 {
        match self.colors() {
            Some((dark, _, _)) if theme.dark => dark,
            Some((_, light, _)) => light,
            None => theme.palette.link,
        }
    }

    /// Link color for dark and light themes, and the primary button face.
    fn colors(self) -> Option<(u32, u32, [u32; 3])> {
        Some(match self {
            Self::Theme => return None,
            Self::Blue => (0x87bbff, 0x1e5daa, BLUE_PRIMARY),
            Self::Teal => (0x5fd4d0, 0x0b6e78, [0x1f8a8a, 0x146666, 0x6fd6d2]),
            Self::Green => (0x6fe0a0, 0x0b6e3f, [0x2a8a55, 0x1b6a3e, 0x74d8a0]),
            Self::Purple => (0xc2a5ff, 0x6a43b0, [0x7350c0, 0x55389a, 0xb79cf5]),
            Self::Orange => (0xffaa66, 0xa4500a, [0xc0621f, 0x934614, 0xf3a267]),
            Self::Pink => (0xff9ec8, 0xa8336d, [0xb8457e, 0x8f2f5f, 0xf29cc4]),
        })
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Density {
    fn id(self) -> &'static str {
        match self {
            Self::Comfortable => "comfortable",
            Self::Compact => "compact",
        }
    }
    fn parse(id: &str) -> Self {
        if id == Self::Compact.id() {
            Self::Compact
        } else {
            Self::Comfortable
        }
    }
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xff) as f32, ((b >> shift) & 0xff) as f32);
        ((x + (y - x) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The resolved colors for one theme and accent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Colors {
    pub dark: bool,
    pub panel: u32,
    pub bg: u32,
    pub base: u32,
    pub hover: u32,
    pub sel: u32,
    pub border: u32,
    pub ink: u32,
    pub dim: u32,
    pub link: u32,
    pub good: u32,
    pub normal: [u32; 3],
    pub selected: [u32; 3],
    pub primary: [u32; 3],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Look {
    theme: usize,
    pub accent: Accent,
    pub density: Density,
}

impl Look {
    /// Exactly what HopTerm 1.6.4 showed for this theme.
    pub fn legacy(theme: Theme) -> Self {
        Self {
            theme: match theme {
                Theme::Midnight => 0,
                Theme::Paper => 1,
                Theme::Classic => 2,
            },
            accent: Accent::Theme,
            density: Density::Comfortable,
        }
    }

    pub fn theme(&self) -> &'static ThemeDef {
        &THEMES[self.theme.min(THEMES.len() - 1)]
    }

    pub fn with_theme(self, index: usize) -> Self {
        Self {
            theme: index.min(THEMES.len() - 1),
            ..self
        }
    }

    pub fn theme_index(&self) -> usize {
        self.theme
    }

    /// True when the 1.6.4 visuals apply unchanged.
    pub fn is_legacy(&self) -> bool {
        self.theme < 3 && self.accent == Accent::Theme && self.density == Density::Comfortable
    }

    pub fn colors(&self) -> Colors {
        let t = self.theme();
        let p = &t.palette;
        let mut c = Colors {
            dark: t.dark,
            panel: p.panel,
            bg: p.bg,
            base: p.base,
            hover: p.hover,
            sel: p.sel,
            border: p.border,
            ink: p.ink,
            dim: p.dim,
            link: p.link,
            good: p.good,
            normal: p.normal,
            selected: p.selected,
            primary: p.primary,
        };
        if let Some((dark, light, primary)) = self.accent.colors() {
            c.link = if t.dark { dark } else { light };
            c.primary = primary;
            c.sel = mix(p.panel, c.link, if t.dark { 0.28 } else { 0.2 });
            c.selected = if t.dark {
                [mix(p.base, c.link, 0.18), mix(p.base, c.link, 0.32), c.link]
            } else {
                [
                    mix(0xffffff, c.link, 0.25),
                    mix(0xffffff, c.link, 0.12),
                    c.link,
                ]
            };
        }
        c
    }
}

/// Fields are strings so a newer theme or accent cannot break loading.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    theme: String,
    accent: String,
    density: String,
    /// The `Settings.theme` value written together with this file.
    base: String,
}

fn legacy_name(theme: Theme) -> &'static str {
    match theme {
        Theme::Midnight => "Midnight",
        Theme::Paper => "Paper",
        Theme::Classic => "Classic",
    }
}

fn resolve(saved: &Saved, legacy: Theme) -> Look {
    let mut look = Look::legacy(legacy);
    look.accent = Accent::parse(&saved.accent);
    look.density = Density::parse(&saved.density);
    if saved.base == legacy_name(legacy)
        && let Some(index) = THEMES
            .iter()
            .position(|t| t.id == saved.theme && t.legacy == legacy)
    {
        look.theme = index;
    }
    look
}

#[derive(Default)]
pub struct Appearance {
    path: Option<PathBuf>,
    pub look: Look,
}

impl Default for Look {
    fn default() -> Self {
        Self::legacy(Theme::Midnight)
    }
}

impl Appearance {
    pub fn open(root: Option<&Path>, legacy: Theme) -> Self {
        let path = root.map(|r| r.join(FILE));
        let saved = path
            .as_deref()
            .and_then(|p| load(p).ok())
            .unwrap_or_default();
        Self {
            look: resolve(&saved, legacy),
            path,
        }
    }

    /// Follow a theme that changed outside this file: the theme command, a
    /// restored backup or an older version. Keeps the accent and density.
    pub fn follow(&mut self, legacy: Theme) -> bool {
        if self.look.theme().legacy == legacy {
            return false;
        }
        let keep = self.look;
        self.look = Look {
            accent: keep.accent,
            density: keep.density,
            ..Look::legacy(legacy)
        };
        true
    }

    pub fn save(&self) -> Result<(), &'static str> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        let saved = Saved {
            theme: self.look.theme().id.into(),
            accent: self.look.accent.id().into(),
            density: self.look.density.id().into(),
            base: legacy_name(self.look.theme().legacy).into(),
        };
        write(path, &saved).map_err(|_| SAVE_FAILED)
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() <= 4096 => Ok(serde_json::from_slice(&fs::read(path)?)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn write(path: &Path, saved: &Saved) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::NotFound)?)?;
    file.write_all(&serde_json::to_vec_pretty(saved)?)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

impl crate::App {
    /// Reapply the look after `Settings.theme` changed, keeping a richer
    /// theme only while it still matches the workspace.
    pub(crate) fn restyle(&mut self, ctx: &egui::Context) {
        self.appearance.follow(self.work.settings.theme);
        crate::style::apply(ctx, self.appearance.look);
    }

    /// Apply a choice from Settings. Writes workspace.json only when the
    /// legacy theme changes, so older versions and sync stay in step.
    pub(crate) fn set_look(&mut self, ctx: &egui::Context, look: Look) {
        let legacy = look.theme().legacy;
        if legacy != self.work.settings.theme {
            let previous = self.work.settings.clone();
            self.work.settings.theme = legacy;
            if let Err(e) = self.persist() {
                self.work.settings = previous;
                self.tell(e);
                return;
            }
        }
        self.appearance.look = look;
        if let Err(e) = self.appearance.save() {
            self.tell(e);
        }
        crate::style::apply(ctx, look);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Settings, Workspace};

    /// The 1.6.4 definition, copied so a change to the live type cannot hide
    /// a downgrade break.
    #[allow(dead_code)]
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct OldSettings {
        theme: OldTheme,
        font: f32,
    }
    #[derive(Deserialize, PartialEq, Debug)]
    enum OldTheme {
        Midnight,
        Paper,
        Classic,
    }

    fn appearance_in(dir: &Path, legacy: Theme) -> Appearance {
        Appearance::open(Some(dir), legacy)
    }

    fn contrast(a: u32, b: u32) -> f32 {
        let lum = |c: u32| {
            let ch = |s: u32| {
                let v = ((c >> s) & 0xff) as f32 / 255.;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn terminal_colors_follow_the_theme_and_stay_legible() {
        assert_eq!(THEMES[0].terminal, Scheme::DARK);
        assert_eq!(THEMES[1].terminal, Scheme::LIGHT);
        for t in &THEMES {
            let s = &t.terminal;
            assert_eq!(s.dark, t.dark, "{}", t.id);
            assert!(contrast(s.foreground, s.background) >= 7., "{} text", t.id);
            assert!(
                contrast(s.foreground, s.selection) >= 4.5,
                "{} selection",
                t.id
            );
            assert!(contrast(s.cursor, s.background) >= 3., "{} cursor", t.id);
            // Red, green, yellow, blue, magenta and cyan carry Smart colors
            // and most program output. Bright ones are for dark themes only.
            for i in 1..=6 {
                assert!(
                    contrast(s.ansi[i], s.background) >= 3.,
                    "{} color {i}: {:.2}",
                    t.id,
                    contrast(s.ansi[i], s.background)
                );
                if t.dark {
                    assert!(
                        contrast(s.ansi[i + 8], s.background) >= 3.,
                        "{} bright {i}",
                        t.id
                    );
                }
            }
            if t.id != "dark" && t.id != "light" {
                assert_ne!(
                    s.background,
                    Scheme::fallback(t.dark).background,
                    "{}",
                    t.id
                );
            }
        }
    }

    #[test]
    fn applying_a_look_installs_its_terminal_colors() {
        let ctx = egui::Context::default();
        let ember = THEMES.iter().position(|t| t.id == "ember").unwrap();
        crate::style::apply(&ctx, Look::legacy(Theme::Midnight).with_theme(ember));
        assert_eq!(Scheme::current(&ctx, true), THEMES[ember].terminal);
        crate::style::style(&ctx, Theme::Paper);
        assert_eq!(Scheme::current(&ctx, false), Scheme::LIGHT);
    }

    #[test]
    fn missing_file_shows_exactly_the_legacy_theme() {
        let dir = tempfile::tempdir().unwrap();
        for theme in [Theme::Midnight, Theme::Paper, Theme::Classic] {
            let a = appearance_in(dir.path(), theme);
            assert_eq!(a.look, Look::legacy(theme));
            assert!(a.look.is_legacy());
            assert!(a.look.theme().legacy == theme);
        }
    }

    #[test]
    fn old_workspace_settings_load_unchanged() {
        let old = r#"{"theme":"Classic","font":19.0}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert!(settings.theme == Theme::Classic && settings.font == 19.);
    }

    #[test]
    fn every_new_theme_saves_a_workspace_that_1_6_4_can_read() {
        let dir = tempfile::tempdir().unwrap();
        for (index, def) in THEMES.iter().enumerate() {
            let mut a = appearance_in(dir.path(), Theme::Midnight);
            a.look = a.look.with_theme(index);
            a.save().unwrap();
            let mut work = Workspace::default();
            work.settings.theme = def.legacy;
            let json = serde_json::to_value(&work).unwrap();
            let old: OldSettings = serde_json::from_value(json["settings"].clone()).unwrap();
            let expected = match def.legacy {
                Theme::Midnight => OldTheme::Midnight,
                Theme::Paper => OldTheme::Paper,
                Theme::Classic => OldTheme::Classic,
            };
            assert_eq!(old.theme, expected, "{}", def.id);
            let back = appearance_in(dir.path(), def.legacy);
            assert_eq!(back.look.theme().id, def.id);
        }
    }

    #[test]
    fn theme_changed_by_an_older_version_wins() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = appearance_in(dir.path(), Theme::Midnight);
        let polar = THEMES.iter().position(|t| t.id == "polar").unwrap();
        a.look = a.look.with_theme(polar);
        a.look.accent = Accent::Purple;
        a.look.density = Density::Compact;
        a.save().unwrap();
        // 1.6.4 switched to Light after a downgrade.
        let b = appearance_in(dir.path(), Theme::Paper);
        assert_eq!(b.look.theme().id, "light");
        assert_eq!(b.look.accent, Accent::Purple);
        assert_eq!(b.look.density, Density::Compact);
        // Switching back to Dark there restores the richer dark theme.
        let c = appearance_in(dir.path(), Theme::Midnight);
        assert_eq!(c.look.theme().id, "polar");
    }

    #[test]
    fn unknown_ids_and_fields_fall_back_gracefully() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(FILE),
            r#"{"theme":"aurora-2030","accent":"gold","density":"cozy","base":"Midnight","future":1}"#,
        )
        .unwrap();
        let a = appearance_in(dir.path(), Theme::Midnight);
        assert_eq!(a.look, Look::legacy(Theme::Midnight));
        fs::write(dir.path().join(FILE), b"not json").unwrap();
        let b = appearance_in(dir.path(), Theme::Classic);
        assert_eq!(b.look, Look::legacy(Theme::Classic));
        // A theme whose legacy base differs from the workspace is ignored.
        fs::write(
            dir.path().join(FILE),
            r#"{"theme":"solarized-light","base":"Midnight"}"#,
        )
        .unwrap();
        let c = appearance_in(dir.path(), Theme::Midnight);
        assert_eq!(c.look.theme().id, "dark");
    }

    #[test]
    fn follow_keeps_accent_and_density() {
        let mut a = Appearance::default();
        a.look = a.look.with_theme(7);
        a.look.accent = Accent::Teal;
        assert!(a.follow(Theme::Paper));
        assert_eq!(a.look.theme().id, "light");
        assert_eq!(a.look.accent, Accent::Teal);
        assert!(!a.follow(Theme::Paper));
    }

    #[test]
    fn theme_ids_are_unique_and_legacy_themes_come_first() {
        for (i, t) in THEMES.iter().enumerate() {
            assert!(
                THEMES[i + 1..]
                    .iter()
                    .all(|o| o.id != t.id && o.name != t.name)
            );
            assert_eq!(t.dark, t.legacy != Theme::Paper, "{}", t.id);
        }
        for theme in [Theme::Midnight, Theme::Paper, Theme::Classic] {
            assert!(Look::legacy(theme).theme().legacy == theme);
        }
    }

    #[test]
    fn accents_keep_primary_text_readable() {
        // White label text on the primary face needs a dark enough fill.
        fn luminance(c: u32) -> f32 {
            let f = |s: u32| {
                let v = ((c >> s) & 0xff) as f32 / 255.;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
        }
        for accent in Accent::ALL {
            for index in 0..THEMES.len() {
                let look = Look {
                    theme: index,
                    accent,
                    density: Density::Comfortable,
                };
                let c = look.colors();
                let contrast = 1.05 / (luminance(c.primary[1]) + 0.05);
                assert!(contrast >= 4.5, "{accent:?} {index} {contrast}");
                // Body text on the panel stays readable in every theme.
                let (a, b) = (luminance(c.ink), luminance(c.panel));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 7., "{index} {ratio}");
            }
        }
    }
}
