//! The focused tab also owns keyboard input, the explorer and the resource strip.
//! Keep its physical slot stable when focus changes inside a grid.
use crate::App;
use egui::{Context, Rect, pos2};

pub(super) fn valid(slots: &[usize; 4], active: usize, count: usize) -> bool {
    slots.contains(&active)
        && slots
            .iter()
            .enumerate()
            .all(|(n, i)| *i < count && !slots[..n].contains(i))
}

pub(super) fn area(r: Rect, index: usize, count: usize, stacked: bool) -> Rect {
    let cols = if count == 4 || count == 2 && !stacked {
        2
    } else {
        1
    };
    let rows = count / cols;
    let x = index % cols;
    let y = index / cols;
    let edge_x = |i: usize| r.left() + (r.width() * i as f32 / cols as f32).floor();
    let edge_y = |i: usize| r.top() + (r.height() * i as f32 / rows as f32).floor();
    Rect::from_min_max(
        pos2(edge_x(x) + f32::from(x != 0), edge_y(y) + f32::from(y != 0)),
        pos2(edge_x(x + 1), edge_y(y + 1)),
    )
}

impl App {
    pub fn visible_tabs(&self) -> Vec<usize> {
        if let Some(slots) = self.grid {
            return slots.to_vec();
        }
        match self.split {
            Some(i) if self.other_first => vec![i, self.active],
            Some(i) => vec![self.active, i],
            None => vec![self.active],
        }
    }

    pub fn stack_panes(&mut self, ctx: &Context) {
        if self.stacked {
            self.toggle_split(ctx);
            return;
        }
        self.grid = None;
        if self.split.is_none() {
            self.toggle_split(ctx);
        }
        self.stacked = true;
    }

    pub fn four_panes(&mut self, ctx: &Context) {
        self.stacked = false;
        self.split = None;
        if self.grid.take().is_some() {
            return;
        }
        let current = self.active;
        while self.tabs.len() < 4 {
            self.local(ctx);
        }
        self.select(current);
        let start = (current / 4 * 4).min(self.tabs.len() - 4);
        self.grid = Some(std::array::from_fn(|i| start + i));
    }

    pub(super) fn focus_slot(&mut self, next: usize) {
        if let Some(slots) = &mut self.grid
            && !slots.contains(&next)
            && let Some(old) = slots.iter_mut().find(|i| **i == self.active)
        {
            *old = next;
        }
    }

    pub(super) fn remove_slot(&mut self, index: usize) -> Option<usize> {
        let slots = self.grid.as_mut()?;
        let old = slots.iter().position(|i| *i == index);
        let replacement = (0..self.tabs.len()).find(|i| !slots.contains(i));
        let mut next = None;
        if let Some(pos) = old {
            if let Some(other) = replacement {
                slots[pos] = other;
                next = Some(other);
            } else {
                let survivor = slots[pos ^ 1];
                self.grid = None;
                return Some(survivor);
            }
        }
        for slot in slots {
            if *slot > index {
                *slot -= 1;
            }
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn odd_sizes_and_small_windows_do_not_overlap() {
        let full = Rect::from_min_max(pos2(200., 100.), pos2(857., 421.));
        for (n, stacked) in [(1, false), (2, true), (2, false), (4, false)] {
            for i in 0..n {
                let pane = area(full, i, n, stacked);
                assert!(full.contains_rect(pane) && pane.width() >= 327. && pane.height() >= 159.);
                for j in 0..i {
                    assert!(!area(full, j, n, stacked).intersects(pane));
                }
            }
        }
    }
    #[test]
    fn reject_stale_and_duplicate_slots() {
        assert!(valid(&[2, 1, 0, 3], 2, 4));
        assert!(!valid(&[2, 2, 1, 0], 2, 4));
        assert!(!valid(&[0, 1, 2, 4], 2, 4));
        assert!(!valid(&[0, 1, 2, 3], 4, 5));
    }
}
