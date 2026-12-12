//! Per-pane, literal search. Reuse the emulator's grid iterator so soft wraps,
//! wide cells and scrollback share the same coordinates as the selection.
use super::Terminal;
use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Boundary, Column, Direction, Point, Side},
    selection::{Selection, SelectionType},
    term::search::RegexSearch,
};
use egui::{
    Align, Align2, Area, Frame, Key, Margin, Modifiers, Order, Response, TextEdit, Ui, vec2,
};
use hopterm_ui::{Button, Icon};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Search {
    query: String,
    focus: bool,
    missing: bool,
    pending: Option<Instant>,
}

impl Terminal {
    /// Open Find in this pane and focus its field on the next enabled paint.
    pub fn open_search(&mut self) {
        if self.review.is_none() {
            self.search.get_or_insert_default().focus = true;
        }
    }

    pub(super) fn search_shortcut(&mut self, ui: &Ui, response: &Response) {
        if !ui.is_enabled() || self.review.is_some() {
            return;
        }
        if response.has_focus()
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::F)
                    || i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::F)
            })
        {
            self.open_search();
        }
        if let Some(search) = &mut self.search {
            search.focus |= self.focus_requested;
            self.focus_requested = false;
        }
    }

    pub(super) fn find_bar(&mut self, ui: &Ui, response: &Response) {
        let Some(mut search) = self.search.take() else {
            return;
        };
        let id = response.id.with("find");
        let field = id.with("query");
        // Close after keyboard dispatch, so a click into the terminal cannot
        // forward the final search keystroke to a shell in the same frame.
        let mut close = response.clicked_by(egui::PointerButton::Primary)
            || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut step = None;
        if ui.memory(|m| m.has_focus(field)) {
            step = ui.input_mut(|i| {
                if i.consume_key(Modifiers::SHIFT, Key::Enter) {
                    Some(Direction::Right)
                } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                    Some(Direction::Left)
                } else {
                    None
                }
            });
        }
        Area::new(id)
            .order(Order::Foreground)
            .fixed_pos(response.rect.right_top())
            .pivot(Align2::RIGHT_TOP)
            .constrain_to(response.rect)
            .show(ui.ctx(), |ui| {
                let popup = Frame::popup(ui.style());
                let width = (response.rect.width() - popup.total_margin().sum().x).clamp(36., 332.);
                popup.show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(4., 4.);
                    // In a narrow split put the controls below the field.
                    // Account for the input's own margins separately.
                    let controls = 3. * (26. + ui.spacing().item_spacing.x) + 2.; // pixel rounding
                    let field_width = if width >= controls + 120. {
                        width - controls
                    } else {
                        width
                    };
                    let margin = Margin::symmetric(6, 4);
                    ui.horizontal_wrapped(|ui| {
                        if search.focus && ui.is_enabled() && !ui.is_sizing_pass() {
                            ui.memory_mut(|m| m.request_focus(field));
                            search.focus = false;
                        }
                        let edit = ui.add(
                            TextEdit::singleline(&mut search.query)
                                .id(field)
                                .margin(margin)
                                .min_size(vec2(0., 26.))
                                .vertical_align(Align::Center)
                                .desired_width(field_width - margin.sum().x)
                                .char_limit(128)
                                .hint_text("Find in terminal"),
                        );
                        if edit.changed() {
                            self.term.selection = None;
                            search.missing = false;
                            search.pending = Some(Instant::now() + Duration::from_millis(100));
                        }
                        if ui
                            .add(Button::icon(Icon::Up, "Previous match"))
                            .on_hover_text("Previous match (Enter)")
                            .clicked()
                        {
                            step = Some(Direction::Left);
                        }
                        if ui
                            .add(Button::icon(Icon::Down, "Next match"))
                            .on_hover_text("Next match (Shift+Enter)")
                            .clicked()
                        {
                            step = Some(Direction::Right);
                        }
                        close |= ui
                            .add(Button::icon(Icon::Close, "Close search"))
                            .on_hover_text("Close (Esc)")
                            .clicked();
                        if step.is_some() {
                            edit.request_focus();
                        }
                    });
                    if search.missing {
                        ui.weak("No match");
                    }
                });
            });
        if close {
            self.request_focus();
            ui.ctx().request_repaint();
            return;
        }
        if let Some(deadline) = search.pending {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                step.get_or_insert(Direction::Left);
            } else {
                ui.ctx().request_repaint_after(wait);
            }
        }
        if let Some(direction) = step {
            search.pending = None;
            search.missing = !search.query.is_empty() && !self.find(&search.query, direction);
            ui.ctx().request_repaint();
        }
        self.search = Some(search);
    }

    fn find(&mut self, query: &str, direction: Direction) -> bool {
        let mut literal = String::with_capacity(query.len());
        for c in query.chars() {
            if r"\.^$|?*+()[]{}".contains(c) {
                literal.push('\\');
            }
            literal.push(c);
        }
        let Ok(mut regex) = RegexSearch::new(&literal) else {
            return false;
        };
        let selection = self
            .term
            .selection
            .as_ref()
            .and_then(|s| s.to_range(&self.term));
        let origin = match (direction, selection) {
            (Direction::Left, Some(s)) => s.start.sub(&self.term, Boundary::None, 1),
            (Direction::Right, Some(s)) => s.end.add(&self.term, Boundary::None, 1),
            (Direction::Left, None) => {
                Point::new(self.term.bottommost_line(), self.term.last_column())
            }
            (Direction::Right, None) => Point::new(self.term.topmost_line(), Column(0)),
        };
        let side = if direction == Direction::Left {
            Side::Right
        } else {
            Side::Left
        };
        let Some(hit) = self
            .term
            .search_next(&mut regex, origin, direction, side, None)
        else {
            return false;
        };
        let center = self.term.screen_lines() as i32 / 2;
        let row = hit.start().line.0 + self.term.grid().display_offset() as i32;
        self.term.scroll_display(Scroll::Delta(center - row));
        let mut selection = Selection::new(SelectionType::Simple, *hit.start(), Side::Left);
        selection.update(*hit.end(), Side::Right);
        self.term.selection = Some(selection);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{CentralPanel, Context, Id, Rect, Sense};

    #[test]
    fn find_controls_wrap_inside_narrow_splits_and_unwrap_on_resize() {
        let ctx = Context::default();
        let mut term = Terminal::new(40, 8);
        term.open_search();
        for (width, stacked) in [(384., false), (158., true), (256., false)] {
            let mut pane = Rect::NOTHING;
            let mut id = Id::NULL;
            // Let the foreground area settle after the pane changes size.
            for _ in 0..3 {
                let _ = ctx.run(Default::default(), |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let (_, response) =
                            ui.allocate_exact_size(vec2(width, 120.), Sense::click());
                        id = response.id.with("find");
                        pane = response.rect;
                        term.find_bar(ui, &response);
                    });
                });
            }
            let bar = ctx.memory(|m| m.area_rect(id)).unwrap();
            assert!(
                pane.expand(1.).contains_rect(bar),
                "{bar:?} outside {pane:?}"
            );
            assert_eq!(bar.height() > 54., stacked, "unexpected layout {bar:?}");
        }
    }
}
