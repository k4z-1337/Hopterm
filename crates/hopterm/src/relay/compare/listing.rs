//! Incremental merge and search. A dialog can be dismissed or retargeted
//! between slices without detached work or another copy of both directories.
use super::*;
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    time::{Duration, Instant},
};

const AMBIGUOUS: &str = "Cannot compare ambiguous names. Check both folders.";

// Bound wall time as well as row count. Small folders still finish immediately.
fn slice(mut step: impl FnMut() -> Result<bool>) -> Result<bool> {
    let start = Instant::now();
    for _ in 0..64 {
        for _ in 0..128 {
            if step()? {
                return Ok(true);
            }
        }
        if start.elapsed() >= Duration::from_millis(2) {
            break;
        }
    }
    Ok(false)
}

#[derive(Default)]
pub(super) struct Changes {
    pub source: usize,
    pub target: usize,
    pub dropped: usize,
}

#[derive(Default)]
pub(super) struct Merge {
    pub revision: [u64; 2],
    pairs: BTreeMap<String, [Option<Detail>; 2]>,
    read: usize,
    previous: usize,
    pub items: Vec<Item>,
    pub selected: HashSet<usize>,
    pub changes: Changes,
}

impl Merge {
    pub fn new(revision: [u64; 2]) -> Self {
        Self {
            revision,
            ..Self::default()
        }
    }

    pub fn advance(
        &mut self,
        left: &[Entry],
        right: &[Entry],
        previous: &[Item],
        selected: &HashSet<usize>,
        initial: bool,
    ) -> Result<bool> {
        slice(|| {
            if self.read < left.len() + right.len() {
                let (side, entry) = if self.read < left.len() {
                    (0, &left[self.read])
                } else {
                    (1, &right[self.read - left.len()])
                };
                self.read += 1;
                if !valid_name(&entry.name)
                    || self.pairs.entry(entry.name.clone()).or_default()[side]
                        .replace(entry.into())
                        .is_some()
                {
                    return Err(AMBIGUOUS);
                }
                return Ok(false);
            }

            // Both snapshots are sorted by the original, case-sensitive name.
            // Walk them once so deletions are reported as well as additions.
            let old = previous.get(self.previous);
            let order = match (old, self.pairs.first_key_value()) {
                (Some(item), Some((name, _))) => item.name.cmp(name),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => {
                    self.changes.dropped = selected.len() - self.selected.len();
                    return Ok(true);
                }
            };
            if order == Ordering::Less {
                let removed = old.unwrap();
                self.changes.source += usize::from(removed.from.is_some());
                self.changes.target += usize::from(removed.to.is_some());
                self.previous += 1;
                return Ok(false);
            }
            let (name, [from, to]) = self.pairs.pop_first().unwrap();
            let old = old.filter(|_| order == Ordering::Equal);
            let changed = [
                !initial && old.and_then(|item| item.from) != from,
                !initial && old.and_then(|item| item.to) != to,
            ];
            self.changes.source += usize::from(changed[0]);
            self.changes.target += usize::from(changed[1]);
            let item = Item {
                folded: name.to_lowercase(),
                name,
                from,
                to,
                changed,
            };
            if old.is_some() {
                if selected.contains(&self.previous) && !changed[0] && item.can_copy() {
                    self.selected.insert(self.items.len());
                }
                self.previous += 1;
            }
            self.items.push(item);
            Ok(false)
        })
    }
}

#[derive(Default)]
pub(super) struct Filter {
    needle: String,
    next: usize,
    pub visible: Vec<usize>,
    pub missing: Vec<usize>,
}

impl Filter {
    pub fn reset(&mut self, query: &str) {
        self.needle = query.to_lowercase();
        self.next = 0;
        self.visible.clear();
        self.missing.clear();
    }

    pub fn pending(&self, items: &[Item]) -> bool {
        self.next < items.len()
    }

    pub fn advance(&mut self, items: &[Item], matches: bool, hidden: bool) -> Result<()> {
        slice(|| {
            let Some(item) = items.get(self.next) else {
                return Ok(true);
            };
            if (hidden || !item.name.starts_with('.'))
                && (matches || item.status() != "Same metadata")
                && (self.needle.is_empty() || item.folded.contains(&self.needle))
            {
                self.visible.push(self.next);
                if self.missing.len() < 64 && item.can_copy() {
                    self.missing.push(self.next);
                }
            }
            self.next += 1;
            Ok(false)
        })?;
        Ok(())
    }
}
