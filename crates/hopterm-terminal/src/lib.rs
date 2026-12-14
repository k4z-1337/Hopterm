//! Terminal state and local shell transport for the HopTerm desktop.

mod highlight;
mod input;
mod log;
mod menu;
mod osc;
mod paint;
mod pty;
mod scheme;
mod search;
#[cfg(test)]
mod tests;

pub use highlight::{Highlight, Kind, Tint};
pub use pty::LocalShell;
pub use scheme::Scheme;

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Point},
    term::{Config, Osc52, viewport_to_point},
    vte::ansi::Processor,
};
use egui::{EventFilter, FontId, Sense, Ui, Vec2, vec2};
use std::{sync::mpsc, time::Instant};

/// Events belong exclusively to the connection that owns this terminal.
#[derive(PartialEq, Eq)]
pub enum TerminalEvent {
    Input(Vec<u8>),
    Resize {
        cols: u16,
        rows: u16,
    },
    /// Untrusted OSC 7 hint. Verify the host and SFTP namespace before use.
    Cwd {
        host: String,
        path: String,
    },
}

struct Listener(mpsc::SyncSender<Event>);
impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if matches!(
            event,
            Event::PtyWrite(_) | Event::TextAreaSizeRequest(_) | Event::ColorRequest(..)
        ) {
            let _ = self.0.try_send(event);
        }
    }
}

fn dimensions(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(2, 512), rows.clamp(1, 256))
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: u16,
    rows: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows.into()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn columns(&self) -> usize {
        self.cols.into()
    }
}

/// A single pane. Use one instance per PTY or SSH shell, including split panes.
pub struct Terminal {
    term: Term<Listener>,
    parser: Processor,
    osc: osc::Framer,
    replies: mpsc::Receiver<Event>,
    events: Vec<TerminalEvent>,
    size: Size,
    font: FontId,
    cell: Vec2,
    scheme: Scheme,
    focus_requested: bool,
    focused: bool,
    wheel: f32,
    preedit: String,
    review: Option<input::Review>,
    menu_id: Option<egui::Id>,
    menu_line: Option<String>,
    search: Option<search::Search>,
    highlight: highlight::Markers,
    log: Option<log::Recording>,
    user_scroll: i32,
}

impl Terminal {
    /// Allocate the grid without opening a connection.
    pub fn new(cols: u16, rows: u16) -> Self {
        let (cols, rows) = dimensions(cols, rows);
        let size = Size { cols, rows };
        let (tx, replies) = mpsc::sync_channel(128);
        let config = Config {
            osc52: Osc52::Disabled,
            scrolling_history: 5000,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &size, Listener(tx)),
            parser: Processor::new(),
            osc: osc::Framer::default(),
            replies,
            events: Vec::new(),
            size,
            font: FontId::monospace(16.0),
            cell: vec2(9.0, 23.52),
            scheme: Scheme::DARK,
            focus_requested: false,
            focused: false,
            wheel: 0.0,
            preedit: String::new(),
            review: None,
            menu_id: None,
            menu_line: None,
            search: None,
            highlight: Default::default(),
            log: None,
            user_scroll: 0,
        }
    }

    /// Feed an arbitrary byte chunk. UTF-8, OSC and CSI sequences can span chunks.
    pub fn feed(&mut self, bytes: &[u8]) {
        let hint = self.osc.feed(bytes, |data| {
            if let Some(log) = self.log.as_mut() {
                log.feed(data);
            }
            self.parser.advance(&mut self.term, data)
        });
        if let Some(log) = self.log.as_mut() {
            log.finish_batch();
        }
        if let Some(hint) = hint {
            self.events
                .retain(|e| !matches!(e, TerminalEvent::Cwd { .. }));
            self.events.push(hint);
        }
    }

    /// Return queued replies and hints even when the pane is hidden.
    pub fn drain_events(&mut self) -> Vec<TerminalEvent> {
        if self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|t| t <= Instant::now())
        {
            self.parser.stop_sync(&mut self.term);
        }
        for reply in self.replies.try_iter() {
            let response = match reply {
                Event::PtyWrite(text) => text,
                Event::TextAreaSizeRequest(format) => format(WindowSize {
                    num_cols: self.size.cols,
                    num_lines: self.size.rows,
                    cell_width: self.cell.x as u16,
                    cell_height: self.cell.y as u16,
                }),
                Event::ColorRequest(index, format) => format(self.scheme.rgb(index)),
                _ => continue,
            };
            self.events
                .push(TerminalEvent::Input(response.into_bytes()));
        }
        std::mem::take(&mut self.events)
    }

    /// Return the visible part of the screen as text, respecting soft wraps.
    pub fn visible_text(&self) -> String {
        let offset = self.term.grid().display_offset();
        self.term.bounds_to_string(
            viewport_to_point(offset, Point::new(0, Column(0))),
            viewport_to_point(
                offset,
                Point::new(self.size.screen_lines() - 1, self.size.last_column()),
            ),
        )
    }

    /// Only mirror explicit scroll gestures, never a remote control sequence.
    pub fn take_user_scroll(&mut self) -> i32 {
        std::mem::take(&mut self.user_scroll)
    }

    pub fn follow_scroll(&mut self, delta: i32) {
        if !self
            .term
            .mode()
            .contains(alacritty_terminal::term::TermMode::ALT_SCREEN)
        {
            self.term.scroll_display(Scroll::Delta(delta));
        }
    }

    /// Return the selection without escape sequences.
    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    /// Focus on the next enabled paint.
    pub fn request_focus(&mut self) {
        self.focus_requested = true;
    }

    /// True if this pane accepted keyboard input on its last paint.
    pub fn has_focus(&self) -> bool {
        self.focused
    }

    /// Set the font size in egui points. The PTY resizes on the next paint.
    pub fn set_font_size(&mut self, size: f32) {
        if size.is_finite() {
            self.font.size = size.clamp(8.0, 40.0);
        }
    }

    fn resize(&mut self, width: f32, height: f32) {
        let (cols, rows) = dimensions((width / self.cell.x) as u16, (height / self.cell.y) as u16);
        let size = Size { cols, rows };
        if size != self.size {
            self.term.resize(size);
            self.size = size;
            self.events.push(TerminalEvent::Resize { cols, rows });
        }
    }

    /// Fill the available rectangle. Give each pane a stable parent UI ID.
    pub fn show(&mut self, ui: &mut Ui) -> Vec<TerminalEvent> {
        ui.painter().rect_filled(
            ui.available_rect_before_wrap(),
            0.0,
            Scheme::current(ui.ctx(), ui.visuals().dark_mode).background_color(),
        );
        self.show_on_background(ui)
    }

    /// Draw only cell contents. The caller must first clear the pane to
    /// [Self::background], for example with the native frame clear operation.
    pub fn show_on_background(&mut self, ui: &mut Ui) -> Vec<TerminalEvent> {
        self.scheme = Scheme::current(ui.ctx(), ui.visuals().dark_mode);
        self.cell = ui.fonts_mut(|f| {
            vec2(
                f.glyph_width(&self.font, 'M'),
                (self.font.size * 1.47).max(f.row_height(&self.font)),
            )
        });
        // The containing pane owns its margins. Keep geometry identical for
        // painting, PTY dimensions, pointer selection and mouse reporting.
        let (viewport, response) =
            ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        if viewport.width() >= self.cell.x * 2.0 && viewport.height() >= self.cell.y {
            self.resize(viewport.width(), viewport.height());
        }
        let menu = self.context_menu(ui, &response);
        if !menu {
            self.search_shortcut(ui, &response);
        }
        if ui.is_enabled()
            && !menu
            && self.search.is_none()
            && (self.focus_requested || response.clicked() || response.drag_started())
        {
            response.request_focus();
            self.focus_requested = false;
        }
        self.focused = ui.is_enabled()
            && response.has_focus()
            && self.review.is_none()
            && self.search.is_none();
        if self.focused && !menu {
            ui.memory_mut(|mem| {
                mem.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            self.keyboard(ui);
        } else {
            self.preedit.clear();
        }
        if ui.is_enabled() && !menu && self.review.is_none() && self.search.is_none() {
            self.pointer(ui, &response, viewport);
        }
        if let Some(deadline) = self.parser.sync_timeout().sync_timeout() {
            ui.ctx()
                .request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
        let events = self.drain_events();
        self.paint(ui, viewport);
        if ui.is_enabled() && self.review.is_some() {
            self.review_paste(ui, response.id);
        } else if ui.is_enabled() && self.search.is_some() {
            self.find_bar(ui, &response);
        }
        events
    }
}
