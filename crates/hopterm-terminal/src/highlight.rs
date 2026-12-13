//! Highlight only visible rows. A cached byte-to-cell map keeps Unicode and
//! combining marks aligned and avoids regex work on unchanged lines.
use super::{Listener, Terminal};
use alacritty_terminal::{
    Term,
    grid::Dimensions,
    index::{Column, Point},
    term::{cell::Flags, viewport_to_point},
};
use egui::Color32;
use regex::{Regex, RegexBuilder};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Amber,
    Red,
    Green,
    Blue,
}

impl Tint {
    /// Dark and light pairs preserve legibility over arbitrary ANSI colors.
    pub fn colors(self, dark: bool) -> (Color32, Color32) {
        let (bg, fg) = match (self, dark) {
            (Self::Amber, true) => (0x61481c, 0xffecac),
            (Self::Red, true) => (0x722f3f, 0xffdbe1),
            (Self::Green, true) => (0x175237, 0xbefbd9),
            (Self::Blue, true) => (0x1d4772, 0xcce9ff),
            (Self::Amber, false) => (0xffe5a5, 0x573900),
            (Self::Red, false) => (0xffd5db, 0x841f39),
            (Self::Green, false) => (0xb9f0d1, 0x114429),
            (Self::Blue, false) => (0xc4e1ff, 0x173967),
        };
        let rgb = |n: u32| Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8);
        (rgb(bg), rgb(fg))
    }
}

pub struct Highlight {
    regex: Regex,
    tint: Tint,
}

impl Highlight {
    pub fn new(pattern: &str, regex: bool, case: bool, tint: Tint) -> Result<Self, &'static str> {
        if pattern.trim().is_empty() || pattern.len() > 128 || pattern.chars().any(char::is_control)
        {
            return Err("Enter a nonblank pattern up to 128 UTF-8 bytes.");
        }
        let source = if regex {
            pattern.to_owned()
        } else {
            regex::escape(pattern)
        };
        let regex = RegexBuilder::new(&source)
            .case_insensitive(!case)
            .size_limit(256 * 1024)
            .dfa_size_limit(256 * 1024)
            .nest_limit(32)
            .build()
            .map_err(|_| "Invalid or overly complex regular expression.")?;
        if regex.is_match("") {
            return Err("The pattern must not match empty text.");
        }
        Ok(Self { regex, tint })
    }
}

#[derive(Default, PartialEq)]
struct Source {
    text: String,
    // Start and end in UTF-8 bytes for each display column.
    spans: Vec<(usize, usize)>,
}

impl Source {
    fn read(&mut self, term: &Term<Listener>, row: usize, offset: usize) {
        self.text.clear();
        self.spans.clear();
        for col in 0..term.columns() {
            let cell = &term.grid()[viewport_to_point(offset, Point::new(row, Column(col)))];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
                && let Some(span) = self.spans.last().copied()
            {
                self.spans.push(span);
                continue;
            }
            let start = self.text.len();
            if cell
                .flags
                .intersects(Flags::HIDDEN | Flags::LEADING_WIDE_CHAR_SPACER)
                || cell.c.is_control()
            {
                self.text.push(' ');
            } else {
                self.text.push(cell.c);
                if let Some(combining) = cell.zerowidth() {
                    self.text.extend(combining);
                }
            }
            self.spans.push((start, self.text.len()));
        }
    }
}

#[derive(Default)]
struct Row {
    source: Source,
    colors: Vec<Option<Tint>>,
}

impl Row {
    fn update(&mut self, line: &mut Source, rules: &[Highlight]) {
        if self.source == *line {
            return;
        }
        std::mem::swap(&mut self.source, line);
        self.colors.clear();
        self.colors.resize(self.source.spans.len(), None);
        let text = self.source.text.trim_end_matches(' ');
        for rule in rules {
            let mut matches = rule
                .regex
                .find_iter(text)
                .filter(|m| !m.is_empty())
                .peekable();
            for (color, &(start, end)) in self.colors.iter_mut().zip(&self.source.spans) {
                while matches.peek().is_some_and(|m| m.end() <= start) {
                    matches.next();
                }
                let Some(m) = matches.peek() else { break };
                if m.start() < end && color.is_none() {
                    *color = Some(rule.tint);
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Markers {
    rules: Arc<[Highlight]>,
    rows: Vec<Row>,
    scratch: Source,
}

impl Markers {
    pub(super) fn update(&mut self, term: &Term<Listener>) {
        if self.rules.is_empty() {
            return;
        }
        let offset = term.grid().display_offset();
        self.rows.resize_with(term.screen_lines(), Row::default);
        for (i, row) in self.rows.iter_mut().enumerate() {
            self.scratch.read(term, i, offset);
            row.update(&mut self.scratch, &self.rules);
        }
    }

    pub(super) fn get(&self, point: Point, offset: usize) -> Option<Tint> {
        let row = (point.line.0 + offset as i32) as usize;
        self.rows
            .get(row)?
            .colors
            .get(point.column.0)
            .copied()
            .flatten()
    }
}

impl Terminal {
    pub fn set_highlights(&mut self, rules: &Arc<[Highlight]>) {
        if !Arc::ptr_eq(rules, &self.highlight.rules) {
            self.highlight = Markers {
                rules: rules.clone(),
                ..Markers::default()
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_display_cells_and_honors_priority() {
        use Tint::*;
        let mut t = Terminal::new(32, 3);
        t.feed("界e\u{301} a.b AxB 408".as_bytes());
        let rules = Arc::from([
            Highlight::new("界e\u{301}", false, false, Green).unwrap(),
            Highlight::new("A.B", false, false, Red).unwrap(),
            Highlight::new(r"A.B|4\d\d", true, false, Blue).unwrap(),
        ]);
        t.set_highlights(&rules);
        t.highlight.update(&t.term);
        let a = t.highlight.rows[0].colors.clone();
        assert_eq!(a[..3], [Some(Green); 3]);
        assert_eq!(a[3], None);
        assert_eq!(a[4..7], [Some(Red); 3]);
        assert_eq!(a[8..11], [Some(Blue); 3]);
        assert_eq!(a[12..15], [Some(Blue); 3]);
        t.feed(b"\r\x1b[2K");
        t.highlight.update(&t.term);
        assert!(t.highlight.rows[0].colors.iter().all(Option::is_none));
        t.set_highlights(&Arc::default());
        assert!(t.highlight.rows.is_empty());
    }

    #[test]
    fn rejects_invalid_expensive_or_empty_patterns() {
        for pattern in ["a*", "[unclosed", "x{9999999}", "\t", ""] {
            assert!(Highlight::new(pattern, true, false, Tint::Blue).is_err());
        }
    }
}
