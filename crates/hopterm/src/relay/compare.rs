//! Metadata-only comparison of the two visible folder listings. Selection
//! leads to the existing copy review and never directly starts a transfer.
use super::*;
use crate::style::{check, line, muted, sunken};
use egui::{Align, Frame, Layout, RichText, Sense, Stroke, vec2};
use hopterm_ssh::Entry;
mod listing;
use listing::{Changes, Filter, Merge};

pub enum Comparison {
    Stay,
    Close,
    Review(Box<Review>),
}

pub struct Compare {
    source: PendingUpload,
    destination: PendingUpload,
    items: Vec<Item>,
    filter: Filter,
    merge: Option<Merge>,
    loaded: Option<[u64; 2]>,
    changes: Changes,
    checking: Option<Check>,
    invalid: bool,
    selected: HashSet<usize>,
    query: String,
    matches: bool,
    hidden: bool,
    error: Option<&'static str>,
}

struct Check {
    before: [u64; 2],
    count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Detail {
    size: u64,
    modified: Option<u64>,
    folder: bool,
    link: bool,
}

impl From<&Entry> for Detail {
    fn from(e: &Entry) -> Self {
        Self {
            size: e.size,
            modified: e.modified,
            folder: e.is_dir,
            link: e.is_link,
        }
    }
}

struct Item {
    name: String,
    folded: String,
    changed: [bool; 2],
    from: Option<Detail>,
    to: Option<Detail>,
}

impl Item {
    fn status(&self) -> &'static str {
        match (self.from, self.to) {
            (Some(a), _) if a.link => "Link",
            (_, Some(b)) if b.link => "Link",
            (Some(a), Some(b)) if a.folder != b.folder => "Type differs",
            (Some(a), Some(_)) if a.folder => "Both folders",
            (Some(a), Some(b)) if a.size != b.size => "Size differs",
            (Some(a), Some(b)) if a.modified.is_none() || b.modified.is_none() => "Time unknown",
            (Some(a), Some(b)) if a.modified != b.modified => "Time differs",
            (Some(_), Some(_)) => "Same metadata",
            (Some(_), None) => "Source only",
            _ => "Target only",
        }
    }

    fn can_copy(&self) -> bool {
        self.to.is_none() && self.from.is_some_and(|item| !item.folder && !item.link)
    }
}

impl Compare {
    pub fn new(app: &App, source: u64) -> Result<Self> {
        let target = app
            .split
            .and_then(|i| app.tabs.get(i))
            .into_iter()
            .chain(&app.tabs)
            .find(|t| t.id != source && available(app, t))
            .ok_or(NO_TARGET)?;
        let source = capture(app, source)?;
        let destination = capture(app, target.id)?;
        let mut view = Self {
            source,
            destination,
            items: Vec::new(),
            filter: Filter::default(),
            merge: None,
            loaded: None,
            changes: Changes::default(),
            checking: None,
            invalid: false,
            selected: HashSet::new(),
            query: String::new(),
            matches: false,
            hidden: false,
            error: None,
        };
        view.update(app)?;
        Ok(view)
    }

    fn update(&mut self, app: &App) -> Result<()> {
        self.merge = Some(Merge::new(revisions(
            current(app, &self.source)?,
            current(app, &self.destination)?,
        )));
        self.invalid = false;
        self.error = None;
        self.advance(app)
    }

    fn advance(&mut self, app: &App) -> Result<()> {
        let from = current(app, &self.source)?;
        let to = current(app, &self.destination)?;
        if let Some(merge) = &mut self.merge {
            if !merge.advance(
                &from.files.entries,
                &to.files.entries,
                &self.items,
                &self.selected,
                self.loaded.is_none(),
            )? {
                return Ok(());
            }
            let result = self.merge.take().unwrap();
            self.items = result.items;
            self.selected = result.selected;
            self.changes = result.changes;
            self.loaded = Some(revisions(from, to));
            self.filter.reset(&self.query);
        }
        self.filter.advance(&self.items, self.matches, self.hidden)
    }

    fn filter(&mut self) {
        self.filter.reset(&self.query);
        if !self.invalid {
            self.error = None;
        }
        self.checking = None;
    }

    fn set_target(&mut self, destination: PendingUpload) {
        self.destination = destination;
        self.selected.clear();
        self.items.clear();
        self.filter();
        self.loaded = None;
        self.merge = None;
    }

    fn pending(&self) -> bool {
        self.merge.is_some() || self.filter.pending(&self.items)
    }

    fn hidden_selection(&self) -> usize {
        self.selected
            .iter()
            .filter(|i| self.filter.visible.binary_search(i).is_err())
            .count()
    }

    fn review(&self, app: &App) -> Result<Review> {
        if self.pending()
            || self.invalid
            || self.hidden_selection() != 0
            || !(1..=64).contains(&self.selected.len())
        {
            return Err(REGULAR);
        }
        let from = current(app, &self.source)?;
        let to = current(app, &self.destination)?;
        if self.loaded != Some(revisions(from, to)) {
            return Err(CHANGED);
        }
        let mut selected = self.selected.iter().copied().collect::<Vec<_>>();
        selected.sort_unstable();
        let files = selected
            .into_iter()
            .map(|i| {
                let item = &self.items[i];
                let detail = item.from.filter(|_| item.can_copy()).ok_or(STALE)?;
                Ok(File {
                    name: item.name.clone(),
                    size: detail.size,
                    modified: detail.modified,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let copy = Review {
            source: capture(app, from.id)?,
            destination: capture(app, to.id)?,
            name: files[0].name.clone(),
            folder: to.files.path.clone(),
            files,
            error: None,
            revisions: revisions(from, to),
            notice: Some(format!(
                "Both folders checked   ·   Source changes {}   ·   Target changes {}   ·   Selection unchanged",
                self.changes.source, self.changes.target,
            )),
        };
        copy.paths(app)?;
        Ok(copy)
    }

    fn refresh(&mut self, app: &mut App, check: bool) {
        self.checking = if check {
            self.loaded.map(|before| Check {
                before,
                count: self.selected.len(),
            })
        } else {
            None
        };
        self.error = None;
        for id in [&self.source, &self.destination].map(|p| p.destination().connection.session_id) {
            if let Some(tab) = app.tabs.iter_mut().find(|t| t.id == id) {
                tab.refresh();
            }
        }
    }

    fn sync(&mut self, app: &App) -> Result<Option<Review>> {
        let now = revisions(
            current(app, &self.source)?,
            current(app, &self.destination)?,
        );
        let reading = self.merge.as_ref().map(|m| m.revision).or(self.loaded);
        if reading != Some(now) {
            // A listing can finish between frames, including during a long merge.
            self.update(app)?;
        } else if self.pending() {
            self.advance(app)?;
        }
        if !self.pending()
            && let Some(Check { before, count }) = self.checking.take()
        {
            if before[0] == now[0] || before[1] == now[1] {
                self.error = Some("Both folders must refresh before review. Try again.");
            } else if self.selected.len() == count {
                return self.review(app).map(Some);
            }
        }
        Ok(None)
    }

    fn rows(&mut self, ui: &mut Ui) {
        let height = (ui.ctx().content_rect().height() - 352.).clamp(125., 385.);
        Frame::new()
            .fill(sunken(ui))
            .stroke(Stroke::new(1.0_f32, line(ui)))
            .inner_margin(6)
            .corner_radius(4)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.;
                let width = ui.available_width() - 20.;
                let cells = |ui: &mut Ui,
                             name: &str,
                             left: &str,
                             right: &str,
                             status: &str,
                             ink,
                             changes: [bool; 2]| {
                    ui.add_sized([width - 330., 24.], Label::new(name).truncate())
                        .on_hover_text(name);
                    for (value, changed) in [left, right].into_iter().zip(changes) {
                        let mut text = RichText::new(value).monospace();
                        if changed {
                            text = text.color(ui.visuals().warn_fg_color).underline();
                        }
                        ui.add_sized([78., 24.], Label::new(text).truncate());
                    }
                    ui.add_sized(
                        [114., 24.],
                        Label::new(RichText::new(status).color(ink)).truncate(),
                    );
                };
                ui.horizontal(|ui| {
                    ui.allocate_space(vec2(24., 24.));
                    cells(
                        ui,
                        "Name",
                        "Source",
                        "Target",
                        "Comparison",
                        muted(ui),
                        [false; 2],
                    );
                });
                rule(ui);
                // Keep the dialog and search field in place as the match count changes.
                ui.set_min_height(height + 30.);
                if self.filter.visible.is_empty() {
                    if !self.pending() {
                        ui.weak("No entries match the current filters.");
                    }
                    return;
                }
                let describe = |item: Option<Detail>| match item {
                    Some(info) if info.link => "Link".into(),
                    Some(info) if info.folder => "Folder".into(),
                    Some(info) => size(info.size),
                    None => "—".into(),
                };
                ScrollArea::vertical()
                    .id_salt("compare-rows")
                    .max_height(height)
                    .show_rows(ui, 24., self.filter.visible.len(), |ui, range| {
                        for index in range {
                            let idx = self.filter.visible[index];
                            let item = &self.items[idx];
                            let mut selected = self.selected.contains(&idx);
                            let selectable =
                                item.can_copy() && (selected || self.selected.len() < 64);
                            ui.push_id(&item.name, |ui| {
                                ui.allocate_ui_with_layout(
                                    vec2(width, 24.),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        let response = ui
                                            .add_enabled_ui(selectable, |ui| {
                                                check(ui, &mut selected, "")
                                            })
                                            .inner;
                                        response.widget_info(|| {
                                            egui::WidgetInfo::selected(
                                                egui::WidgetType::Checkbox,
                                                selectable,
                                                selected,
                                                &item.name,
                                            )
                                        });
                                        let toggle = response.changed();
                                        let inner = ui.horizontal(|ui| {
                                            cells(
                                                ui,
                                                &item.name,
                                                &describe(item.from),
                                                &describe(item.to),
                                                item.status(),
                                                if item.can_copy() {
                                                    accent(ui)
                                                } else {
                                                    muted(ui)
                                                },
                                                item.changed,
                                            )
                                        });
                                        let click = selectable
                                            && inner.response.interact(Sense::click()).clicked();
                                        if (toggle || click) && !self.selected.remove(&idx) {
                                            self.selected.insert(idx);
                                        }
                                    },
                                );
                            });
                        }
                    });
            });
    }

    pub fn show(&mut self, ui: &mut Ui, app: &mut App) -> Comparison {
        let source = self.source.destination().connection.session_id;
        let target = self.destination.destination().connection.session_id;
        ui.heading("Compare folders");
        let title = |view: &PendingUpload| {
            format!(
                "{}   ·   {}",
                bound_label(app, view),
                view.destination().directory
            )
        };
        let mut next = target;
        ui.horizontal(|ui| {
            ui.strong("Source");
            let label = title(&self.source);
            ui.add(Label::new(&label).truncate()).on_hover_text(label);
        });
        ui.horizontal(|ui| {
            ui.strong("Target");
            let selected = title(&self.destination);
            ComboBox::from_id_salt("compare-target")
                .selected_text(&selected)
                .width(ui.available_width() - 2.)
                .truncate()
                .show_ui(ui, |ui| {
                    for tab in app
                        .tabs
                        .iter()
                        .filter(|t| t.id != source && available(app, t))
                    {
                        ui.selectable_value(
                            &mut next,
                            tab.id,
                            format!("{}   ·   {}", label(tab), tab.files.path),
                        );
                    }
                })
                .response
                .on_hover_text(selected);
        });
        if next != target {
            match capture(app, next) {
                Ok(view) => self.set_target(view),
                Err(e) => self.error = Some(e),
            }
        }
        let busy = app
            .tabs
            .iter()
            .any(|tab| (tab.id == source || tab.id == next) && tab.files.listing.is_some());
        let ready =
            !busy && current(app, &self.source).is_ok() && current(app, &self.destination).is_ok();
        if ready {
            match self.sync(app) {
                Ok(Some(copy)) => return Comparison::Review(Box::new(copy)),
                Ok(None) => (),
                Err(reason) => {
                    self.loaded = self.merge.take().map(|m| m.revision).or(self.loaded);
                    self.error = Some(reason);
                    self.invalid = true;
                    self.checking = None;
                }
            }
        } else if !busy {
            self.checking = None;
        }
        ui.horizontal_wrapped(|ui| {
            let mut changed = ui
                .add(
                    TextEdit::singleline(&mut self.query)
                        .desired_width(160.)
                        .hint_text("Filter names")
                        .char_limit(1024),
                )
                .changed();
            changed |= check(ui, &mut self.matches, "Show matches").changed();
            changed |= check(ui, &mut self.hidden, "Hidden").changed();
            if changed {
                self.filter();
            }
            if ui
                .add_enabled(
                    ready && self.merge.is_none(),
                    ActionButton::new("Refresh both").with_icon(Icon::Refresh),
                )
                .clicked()
            {
                self.refresh(app, false);
            }
            if ui
                .add_enabled(
                    ready
                        && !self.pending()
                        && !self.invalid
                        && (!self.selected.is_empty() || !self.filter.missing.is_empty()),
                    ActionButton::new(if self.selected.is_empty() {
                        "Select missing"
                    } else {
                        "Clear selection"
                    }),
                )
                .clicked()
            {
                if self.selected.is_empty() {
                    self.selected.extend(self.filter.missing.iter().copied());
                } else {
                    self.selected.clear();
                }
            }
        });
        let enabled = ready && !self.pending() && !self.invalid;
        ui.add_enabled_ui(enabled, |ui| self.rows(ui));
        let hidden = self.hidden_selection();
        if busy {
            ui.weak(if self.checking.is_some() {
                "Checking both folders before review…"
            } else {
                "Refreshing folders…"
            });
        } else if !ready {
            ui.colored_label(ui.visuals().warn_fg_color, CHANGED);
        } else if let Some(error) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        } else if self.pending() {
            ui.weak(if self.merge.is_some() {
                "Comparing folders…"
            } else {
                "Filtering names…"
            });
        } else if hidden != 0 {
            ui.horizontal(|ui| {
                ui.weak(format!("{hidden} selected files hidden by filters."));
                if ui.add(ActionButton::new("Show selection")).clicked() {
                    self.hidden = true;
                    self.query.clear();
                    self.filter();
                }
            });
        } else if self.changes.source + self.changes.target > 0 {
            let changes = &self.changes;
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "Changed since refresh   ·   Source {}   ·   Target {}   ·   {} deselected",
                    changes.source, changes.target, changes.dropped
                ),
            )
            .on_hover_text("Underlined values changed. Counts include removed and filtered files.");
        } else {
            ui.weak(format!(
                "{} shown   ·   Names, sizes and times only   ·   Select up to 64 missing files.",
                self.filter.visible.len()
            ));
        }
        if ready && self.pending() {
            ui.ctx().request_repaint();
        }
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    enabled && hidden == 0 && !self.selected.is_empty(),
                    ActionButton::primary(&format!("Review copy ({})…", self.selected.len()))
                        .with_icon(Icon::Copy),
                )
                .on_hover_text("Refresh both folders and verify the selected files before review.")
                .clicked()
            {
                self.refresh(app, true);
            }
            if ui.add(ActionButton::new("Close")).clicked()
                || !Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Escape))
            {
                Comparison::Close
            } else {
                Comparison::Stay
            }
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::tests::workspace;

    #[test]
    fn comparison_only_offers_missing_regular_files_and_uses_the_selected_tab() {
        let mut app = workspace(&egui::Context::default());
        let mut entries = app.tabs[0].files.entries.clone();
        entries[0].name = "remote-only".into();
        entries[1].modified = Some(18);
        app.tabs[2].files.entries = entries;
        let mut view = Compare::new(&app, 1).unwrap();
        assert_eq!(view.destination.destination().connection.session_id, 3);
        let mut statuses = Vec::new();
        for (i, item) in view.items.iter().enumerate() {
            if item.can_copy() {
                view.selected.insert(i);
            }
            statuses.push((item.name.as_str(), item.status()));
        }
        assert_eq!(
            statuses,
            [
                ("a.log", "Source only"),
                ("b.log", "Time differs"),
                ("docs", "Both folders"),
                ("link", "Link"),
                ("remote-only", "Target only"),
            ]
        );
        let review = view.review(&app).unwrap();
        let paths = review.paths(&app).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].1, "/logs/a.log");
        assert!(app.tabs.iter().all(|t| t.files.jobs.is_empty()));
        view.set_target(capture(&app, 2).unwrap());
        view.update(&app).unwrap();
        assert!(view.selected.is_empty());
        view.selected.insert(0);
        assert_eq!(
            view.review(&app).unwrap().paths(&app).unwrap()[0].1,
            "/a.log"
        );
    }

    #[test]
    fn hidden_selections_survive_filters_but_cannot_be_copied_unseen() {
        let mut app = workspace(&egui::Context::default());
        let a = app.tabs[0].files.entries[0].clone();
        let mut hidden = a.clone();
        hidden.name = ".private".into();
        app.tabs[0].files.entries.push(hidden);
        app.tabs[2].files.entries = vec![a.clone()];
        let mut view = Compare::new(&app, 1).unwrap();
        assert_eq!(view.filter.visible.len(), 3);
        assert_eq!(view.items[1].status(), "Same metadata");
        view.hidden = true;
        view.matches = true;
        view.filter();
        view.sync(&app).unwrap();
        assert_eq!(view.filter.visible.len(), 5);
        view.selected.insert(0);
        view.query = "B.LOG".into();
        view.filter();
        view.sync(&app).unwrap();
        assert_eq!(view.filter.visible, [2]);
        assert!(view.selected.contains(&0));
        assert!(view.review(&app).is_err());
        view.query.clear();
        view.filter();
        view.sync(&app).unwrap();
        assert_eq!(view.review(&app).unwrap().files[0].name, ".private");
        app.tabs[2].files.entries.push(a);
        assert!(view.update(&app).is_err());
    }

    #[test]
    fn minimum_window_has_visible_comparison_and_review_controls() {
        use egui::{Context, Pos2, RawInput, Rect, Shape};
        let ctx = Context::default();
        let mut app = workspace(&ctx);
        for index in 0..5_000 {
            app.tabs[0].files.entries.push(Entry {
                name: format!("report-{index}.txt"),
                size: index,
                is_dir: false,
                is_link: false,
                modified: Some(17),
            });
        }
        // Force more work than a single slice can handle. The UI disables
        // selection until the initial merge and filtering are complete.
        let mut compare = Compare::new(&app, 1).unwrap();
        assert!(compare.pending());
        while compare.pending() {
            compare.sync(&app).unwrap();
        }
        assert_eq!(compare.filter.visible.len(), 5_004);
        assert_eq!(compare.items[0].name, "a.log");
        compare.selected.insert(0);
        app.dialog = Some(crate::Dialog::Compare(Box::new(compare)));
        let mut visible = Vec::new();
        for _ in 0..5 {
            let output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(860., 560.))),
                    ..Default::default()
                },
                |ctx| app.dialogs(ctx),
            );
            visible.clear();
            for shape in output.shapes {
                if let Shape::Text(t) = shape.shape
                    && shape
                        .clip_rect
                        .expand(1.)
                        .contains_rect(Rect::from_min_size(t.pos, t.galley.size()))
                {
                    visible.push(t.galley.text().to_owned());
                }
            }
        }
        for label in [
            "Compare folders",
            "Refresh both",
            "a.log",
            "Source only",
            "Review copy (1)…",
            "Close",
        ] {
            assert!(
                visible.iter().any(|s| s == label),
                "Missing {label} in {visible:?}"
            );
        }
        assert!(app.tabs.iter().all(|t| t.files.jobs.is_empty()));
    }

    #[test]
    fn target_conflicts_changed_attributes_or_revoked_trust_block_the_review() {
        let mut app = workspace(&egui::Context::default());
        let mut view = Compare::new(&app, 1).unwrap();
        view.selected.insert(0);
        assert!(view.review(&app).is_ok());
        let conflict = app.tabs[0].files.entries[0].clone();
        app.tabs[2].files.entries.push(conflict);
        assert!(view.review(&app).is_err());
        app.tabs[2].files.entries.clear();
        app.tabs[0].files.entries[0].size += 1;
        assert!(view.review(&app).is_err());
        app.tabs[0].files.entries[0].size -= 1;
        app.work.trust.clear();
        assert!(view.review(&app).is_err());
        assert!(app.tabs.iter().all(|t| t.files.jobs.is_empty()));
    }

    #[test]
    fn refreshed_selection_tracks_names_and_drops_changes_before_review() {
        let mut app = workspace(&egui::Context::default());
        let mut view = Compare::new(&app, 1).unwrap();
        view.selected.extend([0, 1]);
        view.refresh(&mut app, true);
        let mut first = app.tabs[0].files.entries[0].clone();
        first.name = "0.log".into();
        app.tabs[0].files.entries.push(first);
        app.tabs[0].files.entries[1].modified = Some(18);
        app.tabs[0].files.listing_revision += 1;
        app.tabs[2].files.listing_revision += 1;
        assert!(view.sync(&app).unwrap().is_none());
        assert_eq!(view.changes.source, 2);
        assert_eq!(view.changes.dropped, 1);
        assert_eq!(view.selected, HashSet::from([1]));
        assert_eq!(view.items[1].name, "a.log");
        assert_eq!(view.items[2].changed, [true, false]);

        view.refresh(&mut app, true);
        let conflict = app.tabs[0].files.entries[0].clone();
        app.tabs[2].files.entries.push(conflict);
        app.tabs[0].files.entries.pop();
        app.tabs[0].files.listing_revision += 1;
        app.tabs[2].files.listing_revision += 1;
        assert!(view.sync(&app).unwrap().is_none());
        assert!(view.selected.is_empty());
        assert_eq!(view.changes.source, 1);
        assert_eq!(view.changes.target, 1);
        assert_eq!(view.items[0].changed, [false, true]);
        assert!(app.tabs.iter().all(|t| t.files.jobs.is_empty()));
    }

    #[test]
    fn both_listings_must_refresh_and_review_still_revalidates() {
        let mut app = workspace(&egui::Context::default());
        let mut view = Compare::new(&app, 1).unwrap();
        view.selected.insert(0);
        view.refresh(&mut app, true);
        app.tabs[0].files.listing_revision += 1;
        assert!(view.sync(&app).unwrap().is_none());
        assert!(view.error.is_some());
        view.refresh(&mut app, true);
        app.tabs[0].files.listing_revision += 1;
        app.tabs[2].files.listing_revision += 1;
        let mut copy = view.sync(&app).unwrap().unwrap();
        assert_eq!(copy.paths(&app).unwrap()[0].0, "/srv/a.log");
        let conflict = app.tabs[0].files.entries[0].clone();
        app.tabs[2].files.entries.push(conflict);
        app.tabs[2].files.listing_revision += 1;
        assert!(copy.validate_refresh(&app));
        assert_eq!(copy.error, Some(OCCUPIED));
        assert_eq!(copy.submit(&mut app), Err(OCCUPIED));
        app.tabs[0].files.entries[0].size += 1;
        app.tabs[0].files.listing_revision += 1;
        assert!(copy.validate_refresh(&app));
        assert_eq!(copy.error, Some(STALE));
        assert_eq!(copy.submit(&mut app), Err(STALE));
        assert!(app.tabs.iter().all(|t| t.files.jobs.is_empty()));
    }

    #[test]
    fn maximum_listings_yield_between_frames_and_supersede_outdated_work() {
        let mut app = workspace(&egui::Context::default());
        for (index, prefix) in [(0, "A"), (2, "B")] {
            app.tabs[index].files.entries = (0..50_000)
                .map(|i| Entry {
                    name: format!("{prefix}-{i:05}"),
                    size: i,
                    is_dir: false,
                    is_link: false,
                    modified: Some(17),
                })
                .collect();
        }
        let mut view = Compare::new(&app, 1).unwrap();
        assert!(view.pending());
        app.tabs[0].files.entries[0].name = "newest".into();
        app.tabs[0].files.listing_revision += 1;
        while view.pending() {
            view.sync(&app).unwrap();
        }
        assert_eq!(view.items.len(), 100_000);
        assert_eq!(view.filter.missing.len(), 64);
        assert_eq!(view.items.last().unwrap().name, "newest");
        view.query = "A-".into();
        view.filter();
        view.sync(&app).unwrap();
        assert!(view.pending());
        assert!(!view.filter.visible.is_empty());
        view.query = "NEWEST".into();
        view.filter();
        while view.pending() {
            view.sync(&app).unwrap();
        }
        assert_eq!(view.filter.visible, [99_999]);
        assert_eq!(view.filter.missing, [99_999]);
        view.selected.insert(99_999);
        assert_eq!(view.review(&app).unwrap().files[0].name, "newest");
    }
}
