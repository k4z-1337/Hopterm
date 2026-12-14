//! Highlight only visible rows. A cached byte-to-cell map keeps Unicode and
//! combining marks aligned and avoids regex work on unchanged lines.
//!
//! Two layers share the cache: the user's rules, which tint the cell
//! background, and the built-in smart colors, which only recolor plain text.
use super::{Listener, Terminal};
use alacritty_terminal::{
    Term,
    grid::Dimensions,
    index::{Column, Point},
    term::{TermMode, cell::Flags, viewport_to_point},
};
use egui::Color32;
use regex::{Regex, RegexBuilder, RegexSet};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, LazyLock},
};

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

/// Built-in categories for smart colors. They change only the foreground of
/// text that the remote program left in the default color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Error,
    Warning,
    Success,
    Link,
    Address,
    Time,
}

impl Kind {
    /// Taken from the default dark or light ANSI palette.
    pub fn color(self, dark: bool) -> Color32 {
        self.color_in(&super::Scheme::fallback(dark))
    }

    /// Taken from the theme's own ANSI palette so contrast matches the theme.
    pub fn color_in(self, scheme: &super::Scheme) -> Color32 {
        let index = match self {
            Self::Error => 1,
            Self::Success => 2,
            Self::Warning => 3,
            Self::Link => 4,
            Self::Time => 5,
            Self::Address => 6,
        };
        scheme.color(index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Tint(Tint),
    Smart(Kind),
}

type Check = fn(&str, usize, usize) -> bool;

struct Smart {
    // One pass decides which patterns can match, so most rows run none.
    set: RegexSet,
    patterns: Vec<(Regex, Kind, Option<Check>)>,
}

fn boundary(c: Option<char>) -> bool {
    !c.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'))
}

/// Accept IPv6 candidates that parse, contain a digit and stand alone, so
/// `Foo::bar` paths and `u8::MAX` stay plain.
fn ipv6(text: &str, start: usize, end: usize) -> bool {
    let found = &text[start..end];
    let address = found.split('/').next().unwrap_or(found);
    boundary(text[..start].chars().next_back())
        && boundary(text[end..].chars().next())
        && address.bytes().any(|b| b.is_ascii_digit())
        && address.parse::<std::net::Ipv6Addr>().is_ok()
}

const OCTET: &str = r"(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])";

fn smart_patterns() -> Vec<(String, Kind, Option<Check>)> {
    use Kind::*;
    let words = |list: &str| format!(r"(?i)\b(?:{list})\b");
    vec![
        (
            r#"(?i)\b(?:https?|ftp|sftp|ssh|file)://[^\s"'<>()\[\]{}`]*[^\s"'<>()\[\]{}`.,;:!?]"#
                .into(),
            Link,
            None,
        ),
        (
            format!(r"\b{OCTET}(?:\.{OCTET}){{3}}(?:/(?:3[0-2]|[12]?[0-9]))?(?::[0-9]{{1,5}})?\b"),
            Address,
            None,
        ),
        (
            r"\b[0-9A-Fa-f]{2}(?:[:-][0-9A-Fa-f]{2}){5}\b".into(),
            Address,
            None,
        ),
        (
            r"(?:[0-9A-Fa-f:]*::[0-9A-Fa-f:]*|(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4})(?:/[0-9]{1,3})?"
                .into(),
            Address,
            Some(ipv6),
        ),
        (
            concat!(
                r"\b[0-9]{4}[-/](?:0[1-9]|1[0-2])[-/](?:0[1-9]|[12][0-9]|3[01])",
                r"(?:[T ](?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9](?:[.,][0-9]+)?)?",
                r"(?:Z|[+-][0-9]{2}:?[0-9]{2})?)?\b",
            )
            .into(),
            Time,
            None,
        ),
        (
            r"\b(?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9](?:[.,][0-9]+)?)?\b".into(),
            Time,
            None,
        ),
        (
            r"\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) {1,2}[0-9]{1,2}\b".into(),
            Time,
            None,
        ),
        (
            words(concat!(
                "errors?|fail|fails|failed|failing|failures?|fatal|panic|panicked|critical|",
                "denied|refused|unreachable|timed out|timeout|exceptions?|traceback|segfault|",
                "segmentation fault|killed|abort|aborted|invalid|cannot|can't|unable to|",
                "not found|no such file or directory|forbidden|unauthorized|corrupt|corrupted"
            )),
            Error,
            None,
        ),
        (
            words(concat!(
                "warn|warns|warning|warnings|deprecated|caution|retry|retrying|degraded|",
                "skipped|skipping|insecure|expired|inactive|disabled|stopped|offline|",
                "disconnected|dead"
            )),
            Warning,
            None,
        ),
        (
            words(concat!(
                "ok|okay|success|successful|successfully|succeeded|passed|done|active|",
                "running|enabled|online|connected|complete|completed|ready|accepted|healthy|",
                "listening|established|up to date"
            )),
            Success,
            None,
        ),
    ]
}

static SMART: LazyLock<Smart> = LazyLock::new(|| {
    let list = smart_patterns();
    let build = |source: &str| {
        RegexBuilder::new(source)
            .size_limit(1 << 20)
            .dfa_size_limit(1 << 20)
            .build()
            .expect("built-in smart color pattern")
    };
    Smart {
        set: RegexSet::new(list.iter().map(|(source, ..)| source)).expect("smart color set"),
        patterns: list
            .iter()
            .map(|(source, kind, check)| (build(source), *kind, *check))
            .collect(),
    }
});

#[derive(Clone, Debug, Default, PartialEq)]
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
    colors: Vec<Option<Mark>>,
}

/// Mark every cell overlapped by a match that is still unmarked. Earlier
/// layers and rules win.
fn paint_matches(
    colors: &mut [Option<Mark>],
    spans: &[(usize, usize)],
    matches: impl Iterator<Item = (usize, usize)>,
    mark: Mark,
) {
    let mut matches = matches.filter(|(s, e)| s < e).peekable();
    for (color, &(start, end)) in colors.iter_mut().zip(spans) {
        while matches.peek().is_some_and(|&(_, e)| e <= start) {
            matches.next();
        }
        let Some(&(s, _)) = matches.peek() else { break };
        if s < end && color.is_none() {
            *color = Some(mark);
        }
    }
}

impl Row {
    fn update(&mut self, line: &mut Source, rules: &[Highlight], smart: bool) {
        if self.source == *line {
            return;
        }
        std::mem::swap(&mut self.source, line);
        self.colors.clear();
        self.colors.resize(self.source.spans.len(), None);
        let text = self.source.text.trim_end_matches(' ');
        if text.is_empty() {
            return;
        }
        for rule in rules {
            let found = rule.regex.find_iter(text).map(|m| (m.start(), m.end()));
            paint_matches(
                &mut self.colors,
                &self.source.spans,
                found,
                Mark::Tint(rule.tint),
            );
        }
        if !smart {
            return;
        }
        let smart = &*SMART;
        for index in smart.set.matches(text).iter() {
            let (regex, kind, check) = &smart.patterns[index];
            let found = regex
                .find_iter(text)
                .map(|m| (m.start(), m.end()))
                .filter(|&(s, e)| check.is_none_or(|check| check(text, s, e)));
            paint_matches(
                &mut self.colors,
                &self.source.spans,
                found,
                Mark::Smart(*kind),
            );
        }
    }
}

pub(super) struct Markers {
    rules: Arc<[Highlight]>,
    /// The user's choice. Full-screen programs suspend it.
    smart: bool,
    active: bool,
    rows: Vec<Row>,
    scratch: Source,
    // Row text hash to row index, rebuilt only on frames where a row changed.
    index: HashMap<u64, usize>,
}

impl Default for Markers {
    fn default() -> Self {
        Self {
            rules: Arc::default(),
            smart: true,
            active: false,
            rows: Vec::new(),
            scratch: Source::default(),
            index: HashMap::new(),
        }
    }
}

fn digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl Markers {
    pub(super) fn update(&mut self, term: &Term<Listener>) {
        let smart = self.smart && !term.mode().contains(TermMode::ALT_SCREEN);
        if smart != self.active {
            self.active = smart;
            self.rows.clear();
        }
        if self.rules.is_empty() && !smart {
            return;
        }
        let offset = term.grid().display_offset();
        let lines = term.screen_lines();
        self.rows.resize_with(lines, Row::default);
        let mut indexed = false;
        for i in 0..lines {
            self.scratch.read(term, i, offset);
            if self.rows[i].source == self.scratch {
                continue;
            }
            // New output scrolls rows up. Reuse the marks of a row further
            // down, which this pass has not overwritten yet, instead of
            // matching the same text again.
            if !indexed {
                self.index.clear();
                for (j, row) in self.rows.iter().enumerate().rev() {
                    self.index.insert(digest(&row.source.text), j);
                }
                indexed = true;
            }
            if let Some(&j) = self.index.get(&digest(&self.scratch.text))
                && j > i
                && self.rows[j].source == self.scratch
            {
                let (above, below) = self.rows.split_at_mut(j);
                above[i].source.clone_from(&below[0].source);
                above[i].colors.clone_from(&below[0].colors);
                continue;
            }
            self.rows[i].update(&mut self.scratch, &self.rules, smart);
        }
    }

    pub(super) fn get(&self, point: Point, offset: usize) -> Option<Mark> {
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
                smart: self.highlight.smart,
                ..Markers::default()
            };
        }
    }

    /// Recolor errors, warnings, success words, links, addresses and times in
    /// plain output. On by default. Full-screen programs are never recolored.
    pub fn set_smart_colors(&mut self, on: bool) {
        if on != self.highlight.smart {
            self.highlight.smart = on;
            self.highlight.rows.clear();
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
        let tint = |t| Some(Mark::Tint(t));
        assert_eq!(a[..3], [tint(Green); 3]);
        assert_eq!(a[3], None);
        assert_eq!(a[4..7], [tint(Red); 3]);
        assert_eq!(a[8..11], [tint(Blue); 3]);
        assert_eq!(a[12..15], [tint(Blue); 3]);
        t.feed(b"\r\x1b[2K");
        t.highlight.update(&t.term);
        assert!(t.highlight.rows[0].colors.iter().all(Option::is_none));
        t.set_highlights(&Arc::default());
        assert!(t.highlight.rows.is_empty());
    }

    fn smart_line(text: &str) -> Vec<Option<Mark>> {
        let mut t = Terminal::new(120, 2);
        t.feed(text.as_bytes());
        t.highlight.update(&t.term);
        t.highlight.rows[0].colors.clone()
    }

    /// Return each marked word with its kind.
    fn smart_words(text: &str) -> Vec<(String, Kind)> {
        let colors = smart_line(text);
        let mut out: Vec<(String, Kind)> = Vec::new();
        let mut last = None;
        for (c, mark) in text.chars().zip(colors) {
            match mark {
                Some(Mark::Smart(kind)) if last == Some(kind) => out.last_mut().unwrap().0.push(c),
                Some(Mark::Smart(kind)) => out.push((c.to_string(), kind)),
                _ => (),
            }
            last = match mark {
                Some(Mark::Smart(kind)) => Some(kind),
                _ => None,
            };
        }
        out
    }

    #[test]
    fn smart_colors_mark_keywords_addresses_links_and_times() {
        use Kind::*;
        let w = |s: &str, k| (s.to_owned(), k);
        assert_eq!(
            smart_words("ERROR: connect failed, retrying. Warning ok"),
            [
                w("ERROR", Error),
                w("failed", Error),
                w("retrying", Warning),
                w("Warning", Warning),
                w("ok", Success)
            ]
        );
        assert_eq!(
            smart_words("from 10.0.0.12:22 via 192.168.1.0/24 mac 0a:1b:2c:3d:4e:5f"),
            [
                w("10.0.0.12:22", Address),
                w("192.168.1.0/24", Address),
                w("0a:1b:2c:3d:4e:5f", Address)
            ]
        );
        assert_eq!(
            smart_words("ping fe80::1ff:fe23:4567:890a and ::1 but not std::fs or u8::MAX"),
            [w("fe80::1ff:fe23:4567:890a", Address), w("::1", Address)]
        );
        assert_eq!(
            smart_words("see https://example.com/a?b=error, then 2026-12-13 23:36:07 Dec 13"),
            [
                w("https://example.com/a?b=error", Link),
                w("2026-12-13 23:36:07", Time),
                w("Dec 13", Time)
            ]
        );
        assert!(smart_words("terrorist inactive-ish okay").contains(&w("inactive", Warning)));
        assert!(smart_words("terrors bookkeeping").is_empty());
    }

    #[test]
    fn smart_colors_yield_to_rules_and_full_screen_programs() {
        let mut t = Terminal::new(40, 2);
        t.feed(b"error here");
        let rules = Arc::from([Highlight::new("err", false, false, Tint::Blue).unwrap()]);
        t.set_highlights(&rules);
        t.highlight.update(&t.term);
        let a = &t.highlight.rows[0].colors;
        assert_eq!(a[0], Some(Mark::Tint(Tint::Blue)));
        assert_eq!(a[3], Some(Mark::Smart(Kind::Error)));
        // Alternate screen, as used by vim, htop and less.
        t.feed(b"\x1b[?1049h\x1b[Herror");
        t.highlight.update(&t.term);
        assert_eq!(t.highlight.rows[0].colors[3], None);
        t.feed(b"\x1b[?1049l");
        t.set_highlights(&Arc::default());
        t.set_smart_colors(false);
        t.highlight.update(&t.term);
        assert!(
            t.highlight
                .get(Point::new(0.into(), Column(0)), 0)
                .is_none()
        );
        t.set_smart_colors(true);
        t.highlight.update(&t.term);
        assert_eq!(
            t.highlight.rows[0].colors[0],
            Some(Mark::Smart(Kind::Error))
        );
    }

    #[test]
    fn scrolled_rows_reuse_marks_without_drift() {
        let mut t = Terminal::new(60, 4);
        let mut transcript = String::new();
        for i in 0..12 {
            let line = ["error a", "ok at 10.0.0.1", "plain", "warning 12:00"][i % 4];
            let line = format!("{line} {}\r\n", "x".repeat(i % 3));
            transcript.push_str(&line);
            t.feed(line.as_bytes());
            t.highlight.update(&t.term);
            let mut fresh = Terminal::new(60, 4);
            fresh.feed(transcript.as_bytes());
            fresh.highlight.update(&fresh.term);
            for (row, expected) in t.highlight.rows.iter().zip(&fresh.highlight.rows) {
                assert_eq!(row.source, expected.source);
                assert_eq!(row.colors, expected.colors);
            }
        }
    }

    #[test]
    fn rejects_invalid_expensive_or_empty_patterns() {
        for pattern in ["a*", "[unclosed", "x{9999999}", "\t", ""] {
            assert!(Highlight::new(pattern, true, false, Tint::Blue).is_err());
        }
    }
}
