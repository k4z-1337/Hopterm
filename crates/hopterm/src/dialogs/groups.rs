//! Review a fixed set of saved hosts. The sidebar filter determines the
//! initial checkboxes, never an implicit action on hidden matches.
use crate::{
    App, Dialog, State, Tab,
    dialogs::Editor,
    model::{Profile, Result},
    style::{ActionButton, Icon, accent, checkmark, confirm, menu_item, rule},
};
use egui::{Key, Popup, Response, ScrollArea, TextEdit, Ui};
use uuid::Uuid;

const TAB_LIMIT: usize = 32;
const CHANGED: &str = "Saved hosts changed. Open the group again to review the current list.";

#[derive(Clone, Copy)]
pub(crate) enum Task {
    Open,
    Move,
}

pub(crate) fn matches(p: &Profile, query: &str) -> bool {
    let a = &p.address;
    query.is_empty()
        || format!("{} {} {}", a.name, a.target(), a.group)
            .to_lowercase()
            .contains(query)
}

pub(crate) fn menu(row: &Response, more: &Response) -> Option<Task> {
    let mut action = None;
    let mut entries = |ui: &mut Ui| {
        ui.set_width(224.);
        for (label, glyph, task) in [
            ("Open group in tabs…", "terminal", Task::Open),
            ("Move or rename group…", "folder", Task::Move),
        ] {
            if menu_item(ui, true, label, "", glyph).clicked() {
                action = Some(task);
                ui.close();
            }
        }
    };
    Popup::context_menu(row).show(&mut entries);
    let mut menu = Popup::menu(more);
    if more.secondary_clicked() {
        menu = menu.open_memory(egui::SetOpenCommand::Bool(true));
    }
    menu.show(entries);
    action
}

struct Row {
    index: usize,
    id: Uuid,
    name: String,
    target: String,
    via: Option<String>,
    checked: bool,
}

pub(crate) struct Review {
    rows: Vec<Row>,
    group: String,
    destination: Option<String>,
    generation: Option<u64>,
    error: Option<&'static str>,
}

impl Review {
    fn new(app: &App, group: String, filter: &str, task: Task) -> Self {
        let mut rows = app
            .work
            .hosts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.address.group == group)
            .map(|(index, p)| Row {
                index,
                id: p.id,
                name: p.address.name.clone(),
                target: p.address.target(),
                via: p.address.via.clone(),
                checked: matches(p, filter),
            })
            .collect::<Vec<_>>();
        rows.sort_by_cached_key(|r| r.name.to_lowercase());
        Self {
            rows,
            destination: matches!(task, Task::Move).then(|| group.clone()),
            group,
            generation: app.store.as_ref().map(|s| s.generation()),
            error: None,
        }
    }

    pub(crate) fn dialog(app: &App, group: String, filter: &str, task: Task) -> Dialog {
        Dialog::Group(Box::new(Self::new(app, group, filter, task)))
    }

    fn apply(&self, app: &mut App) -> Result<()> {
        let indices: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r.checked)
            .map(|r| r.index)
            .collect();
        if indices.is_empty() {
            return Err("Select at least one host.");
        }
        if self.generation != app.store.as_ref().map(|s| s.generation())
            || self.rows.iter().any(|r| {
                app.work.hosts.get(r.index).is_none_or(|p| {
                    r.id != p.id
                        || r.name != p.address.name
                        || r.target != p.address.target()
                        || r.via != p.address.via
                        || self.group != p.address.group
                })
            })
        {
            return Err(CHANGED);
        }
        if let Some(name) = &self.destination {
            let mut address = app.work.hosts[indices[0]].address.clone();
            address.group = name.trim().into();
            address.normalize()?;
            if address.group == self.group {
                return Err("Choose a different group.");
            }
            for &i in &indices {
                app.work.hosts[i].address.group.clone_from(&address.group);
            }
            if let Err(reason) = app.persist() {
                for &i in &indices {
                    app.work.hosts[i].address.group.clone_from(&self.group);
                }
                return Err(reason);
            }
            for tab in &mut app.tabs {
                if let Some(p) = &mut tab.profile
                    && indices.iter().any(|&i| app.work.hosts[i].id == p.id)
                {
                    p.address.group.clone_from(&address.group);
                }
            }
            app.tell(format!("Moved {} saved hosts", indices.len()));
            return Ok(());
        }
        if app.tabs.len().saturating_add(indices.len()) > TAB_LIMIT {
            return Err(
                "Select fewer hosts or close tabs. Group launches support up to 32 tabs total.",
            );
        }
        let mut waiting = 0;
        for i in indices {
            // As in workspace restore, leave a reconnectable tab if login needs
            // input. Never let a later prompt overwrite an earlier one.
            let p = app.work.hosts[i].clone();
            let mut tab = Tab::empty(app.serial + 1, p.address.name.clone());
            tab.key = app.work.trust.get(&p.address.endpoint()).cloned();
            tab.profile = Some(p.clone());
            tab.state = State::Closed;
            let mut edit = Editor::new(p);
            edit.reconnect = Some(tab.id);
            // Already saved. Do not rewrite the workspace once per tab.
            edit.save = false;
            app.add(tab);
            let result = if edit.requires_vault() && !app.unlocked {
                Err("Unlock the master key to sign in.")
            } else {
                app.connect(&mut edit)
            };
            if let Err(reason) = result {
                app.tabs[app.active].error =
                    Some(format!("{reason} Choose Reconnect to continue."));
                waiting += 1;
            }
        }
        if waiting > 0 {
            app.tell(format!(
                "{waiting} waiting for login. Choose Reconnect on those tabs."
            ));
        }
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let moving = self.destination.is_some();
        ui.heading(if moving {
            "Move or rename group"
        } else {
            "Open group in tabs"
        });
        let source = if self.group.is_empty() {
            "Saved hosts"
        } else {
            &self.group
        };
        ui.horizontal(|ui| {
            if ui.add(ActionButton::new("Select all")).clicked() {
                self.rows.iter_mut().for_each(|r| r.checked = true);
            }
            if ui.add(ActionButton::new("Clear")).clicked() {
                self.rows.iter_mut().for_each(|r| r.checked = false);
            }
            ui.add(egui::Label::new(source).truncate())
                .on_hover_text(source);
        });
        rule(ui);
        ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() * 0.34).clamp(100., 300.))
            .show_rows(ui, 26., self.rows.len(), |ui, range| {
                for row in &mut self.rows[range] {
                    draw_row(ui, row);
                }
            });
        rule(ui);
        let count = self.rows.iter().filter(|row| row.checked).count();
        ui.colored_label(
            accent(ui),
            format!("{count} of {} selected", self.rows.len()),
        );
        let mut enabled = count > 0;
        if let Some(dest) = &mut self.destination {
            ui.horizontal(|ui| {
                ui.label("Move to");
                ui.add(
                    TextEdit::singleline(dest)
                        .hint_text("Saved hosts")
                        .char_limit(160)
                        .desired_width(330.),
                );
            });
            ui.weak("Select all to rename a group. Use an existing name to merge or clear the name to ungroup.");
            enabled &= dest.trim() != self.group;
        } else {
            ui.weak("Each host opens a new SSH tab. Verify unknown host keys individually. If login details are missing, use Reconnect in that tab.");
            if app.tabs.len() + count > TAB_LIMIT {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!(
                        "Select up to {} more hosts for this window.",
                        TAB_LIMIT.saturating_sub(app.tabs.len())
                    ),
                );
                enabled = false;
            }
        }
        if let Some(reason) = self.error {
            ui.colored_label(ui.visuals().error_fg_color, reason);
        }
        ui.horizontal(|ui| {
            if ui.add(ActionButton::new("Cancel")).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape))
            {
                return true;
            }
            let (action, icon) = if moving {
                ("Move hosts", Icon::Folder)
            } else {
                ("Open tabs", Icon::Terminal)
            };
            if ui
                .add_enabled_ui(enabled, |ui| confirm(ui, action, icon))
                .inner
                .clicked()
            {
                match self.apply(app) {
                    Ok(()) => return true,
                    Err(reason) => self.error = Some(reason),
                }
            }
            false
        })
        .inner
    }
}

fn draw_row(ui: &mut Ui, row: &mut Row) {
    use egui::{Align2, Rect, Sense, TextStyle, WidgetInfo, WidgetType, vec2};
    let via = row
        .via
        .as_ref()
        .map_or_else(String::new, |v| format!("   via {v}"));
    let label = format!("{}   ·   {}{}", row.name, row.target, via);
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::click());
    if response.clicked() {
        row.checked = !row.checked;
        response.mark_changed();
    }
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), row.checked, &label)
    });
    let pos = rect.left_center();
    let tick = Rect::from_center_size(pos + vec2(8., 0.), vec2(15., 15.));
    checkmark(ui, tick, &response, row.checked, ui.is_enabled());
    ui.painter().with_clip_rect(rect).text(
        pos + vec2(23., 0.),
        Align2::LEFT_CENTER,
        &label,
        TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    response.on_hover_text(label);
}

#[cfg(test)]
mod tests;
