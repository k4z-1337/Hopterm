//! Metadata-only comparison of the two visible folder listings. Selection
//! leads to the existing copy review and never directly starts a transfer.
use super::*;
use crate::style::{check, line, muted, sunken};
use egui::{Align, Frame, Layout, RichText, Sense, Stroke, vec2};
use hopterm_ssh::Entry;
use std::collections::BTreeMap;

pub enum Comparison {
    Stay,
    Close,
    Review(Box<Review>),
}

pub struct Compare {
    source: PendingUpload,
    destination: PendingUpload,
    items: Vec<Item>,
    visible: Vec<usize>,
    selected: HashSet<usize>,
    query: String,
    matches: bool,
    hidden: bool,
    refreshing: bool,
    error: Option<&'static str>,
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

fn compare(left: &[Entry], right: &[Entry]) -> Result<Vec<Item>> {
    let mut pairs = BTreeMap::<&str, [Option<Detail>; 2]>::new();
    for (side, items) in [left, right].into_iter().enumerate() {
        for entry in items {
            if !valid_name(&entry.name)
                || pairs.entry(&entry.name).or_default()[side]
                    .replace(entry.into())
                    .is_some()
            {
                return Err("Cannot compare ambiguous names. Check both folders.");
            }
        }
    }
    Ok(pairs
        .into_iter()
        .map(|(name, [from, to])| Item {
            name: name.to_owned(),
            from,
            to,
        })
        .collect())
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
            visible: Vec::new(),
            selected: HashSet::new(),
            query: String::new(),
            matches: false,
            hidden: false,
            refreshing: false,
            error: None,
        };
        view.update(app)?;
        Ok(view)
    }

    fn update(&mut self, app: &App) -> Result<()> {
        let from = current(app, &self.source)?;
        let to = current(app, &self.destination)?;
        self.items = compare(&from.files.entries, &to.files.entries)?;
        self.filter();
        self.error = None;
        Ok(())
    }

    fn filter(&mut self) {
        self.selected.clear();
        self.visible.clear();
        let query = self.query.to_lowercase();
        self.visible
            .extend(self.items.iter().enumerate().filter_map(|(i, item)| {
                ((self.hidden || !item.name.starts_with('.'))
                    && (self.matches || item.status() != "Same metadata")
                    && (query.is_empty() || item.name.to_lowercase().contains(&query)))
                .then_some(i)
            }));
    }

    fn review(&self, app: &App) -> Result<Review> {
        if !(1..=64).contains(&self.selected.len()) {
            return Err(REGULAR);
        }
        let from = current(app, &self.source)?;
        let to = current(app, &self.destination)?;
        if app
            .tabs
            .get(app.active)
            .is_none_or(|active| active.id != from.id)
            || from.id == to.id
        {
            return Err(CHANGED);
        }
        let mut names = Vec::new();
        for i in &self.visible {
            if !self.selected.contains(i) {
                continue;
            }
            let item = &self.items[*i];
            if !item.can_copy()
                || Some(Detail::from(file(from, &item.name)?)) != item.from
                || to.files.entries.iter().any(|e| e.name == item.name)
            {
                return Err(STALE);
            }
            names.push(item.name.clone());
        }
        if self.selected.len() != names.len() {
            return Err(STALE);
        }
        let mut copy = Review::new(app, from.id, names)?;
        copy.destination = capture(app, to.id)?;
        copy.folder.clone_from(&to.files.path);
        copy.paths(app)?;
        Ok(copy)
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
                let cells =
                    |ui: &mut Ui, name: &str, left: &str, right: &str, status: &str, ink| {
                        ui.add_sized([width - 330., 24.], Label::new(name).truncate())
                            .on_hover_text(name);
                        for size in [left, right] {
                            ui.add_sized(
                                [78., 24.],
                                Label::new(RichText::new(size).monospace()).truncate(),
                            );
                        }
                        ui.add_sized(
                            [114., 24.],
                            Label::new(RichText::new(status).color(ink)).truncate(),
                        );
                    };
                ui.horizontal(|ui| {
                    ui.allocate_space(vec2(24., 24.));
                    cells(ui, "Name", "Source", "Target", "Comparison", muted(ui));
                });
                rule(ui);
                if self.visible.is_empty() {
                    ui.weak("No entries match the current filters.");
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
                    .show_rows(ui, 24., self.visible.len(), |ui, range| {
                        for index in range {
                            let idx = self.visible[index];
                            let item = &self.items[idx];
                            let mut selected = self.selected.contains(&idx);
                            let selectable =
                                item.can_copy() && (selected || self.selected.len() < 64);
                            ui.push_id(idx, |ui| {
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
        let busy = [source, target].into_iter().any(|id| {
            app.tabs
                .iter()
                .any(|tab| tab.id == id && tab.files.listing.is_some())
        });
        if self.refreshing && !busy {
            self.refreshing = false;
            if let Err(e) = self.update(app) {
                self.error = Some(e);
            }
        }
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
                Ok(view) => {
                    self.destination = view;
                    self.selected.clear();
                    self.items.clear();
                    self.visible.clear();
                    if let Err(e) = self.update(app) {
                        self.error = Some(e);
                    }
                }
                Err(e) => self.error = Some(e),
            }
        }
        let ready =
            !busy && current(app, &self.source).is_ok() && current(app, &self.destination).is_ok();
        ui.horizontal_wrapped(|ui| {
            let mut changed = ui
                .add(
                    TextEdit::singleline(&mut self.query)
                        .desired_width(160.)
                        .hint_text("Filter names"),
                )
                .changed();
            changed |= check(ui, &mut self.matches, "Show matches").changed();
            changed |= check(ui, &mut self.hidden, "Hidden").changed();
            if changed {
                self.filter();
            }
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new("Refresh both").with_icon(Icon::Refresh),
                )
                .clicked()
            {
                let target = self.destination.destination().connection.session_id;
                for tab in app
                    .tabs
                    .iter_mut()
                    .filter(|t| t.id == source || t.id == target)
                {
                    tab.refresh();
                }
                self.refreshing = true;
                self.selected.clear();
            }
            if ui
                .add_enabled(
                    ready,
                    ActionButton::new(if self.selected.is_empty() {
                        "Select missing"
                    } else {
                        "Clear selection"
                    }),
                )
                .clicked()
            {
                if self.selected.is_empty() {
                    self.selected.extend(
                        self.visible
                            .iter()
                            .copied()
                            .filter(|i| self.items[*i].can_copy())
                            .take(64),
                    );
                } else {
                    self.selected.clear();
                }
            }
        });
        self.rows(ui);
        if busy || self.refreshing {
            ui.weak("Refreshing both folders…");
        } else if !ready {
            ui.colored_label(ui.visuals().warn_fg_color, CHANGED);
        } else if let Some(error) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        } else {
            ui.weak("Current folder only. Compares names, sizes and times, without reading contents. Select up to 64 missing files.");
        }
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    ready && !self.refreshing && !self.selected.is_empty(),
                    ActionButton::primary(&format!("Review copy ({})…", self.selected.len()))
                        .with_icon(Icon::Copy),
                )
                .clicked()
            {
                match self.review(app) {
                    Ok(copy) => return Comparison::Review(Box::new(copy)),
                    Err(e) => self.error = Some(e),
                }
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
        view.destination = capture(&app, 2).unwrap();
        view.update(&app).unwrap();
        assert!(view.selected.is_empty());
        view.selected.insert(0);
        assert_eq!(
            view.review(&app).unwrap().paths(&app).unwrap()[0].1,
            "/a.log"
        );
    }

    #[test]
    fn filtering_invalidates_selection_and_same_metadata_does_not_imply_byte_equality() {
        let mut app = workspace(&egui::Context::default());
        let a = app.tabs[0].files.entries[0].clone();
        let mut hidden = a.clone();
        hidden.name = ".private".into();
        app.tabs[0].files.entries.push(hidden);
        app.tabs[2].files.entries = vec![a.clone()];
        let mut view = Compare::new(&app, 1).unwrap();
        assert_eq!(view.visible.len(), 3);
        assert_eq!(view.items[1].status(), "Same metadata");
        view.hidden = true;
        view.matches = true;
        view.filter();
        assert_eq!(view.visible.len(), 5);
        view.selected.insert(0);
        view.query = "B.LOG".into();
        view.filter();
        assert_eq!(view.visible, [2]);
        assert!(view.review(&app).is_err());
        app.tabs[2].files.entries.push(a);
        assert!(view.update(&app).is_err());
    }

    #[test]
    fn minimum_window_has_visible_comparison_and_review_controls() {
        use egui::{Context, Pos2, RawInput, Rect, Shape};
        let ctx = Context::default();
        let mut app = workspace(&ctx);
        for index in 0..300 {
            app.tabs[0].files.entries.push(Entry {
                name: format!("report-{index}.txt"),
                size: index,
                is_dir: false,
                is_link: false,
                modified: Some(17),
            });
        }
        let mut compare = Compare::new(&app, 1).unwrap();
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
}
