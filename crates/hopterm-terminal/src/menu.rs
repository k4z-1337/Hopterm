//! Local terminal commands. Never route a menu action through shell key bindings.
use super::Terminal;
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Point, Side},
    selection::{Selection, SelectionType},
};
use egui::{Context, Key, PointerButton, Popup, Response, SetOpenCommand, Ui, ViewportCommand};

enum Action {
    Copy,
    Paste,
    SelectAll,
    CopyLine,
    CopyScreen,
    Find,
}

fn entries(ui: &mut Ui, selected: bool, line: bool) -> Option<Action> {
    ui.set_width(206.);
    ui.spacing_mut().item_spacing.y = 1.;
    let mut choice = None;
    let mut item = |ui: &mut Ui, label: &str, keys: &str, action: Action| {
        let enabled = match action {
            Action::Copy => selected,
            Action::CopyLine => line,
            _ => true,
        };
        if hopterm_ui::menu_item(ui, enabled, label, keys, None).clicked() {
            choice = Some(action);
            ui.close();
        }
    };
    item(ui, "Copy", "Ctrl+C", Action::Copy);
    item(ui, "Paste", "Ctrl+V", Action::Paste);
    ui.separator();
    item(ui, "Select all", "", Action::SelectAll);
    item(ui, "Copy line", "", Action::CopyLine);
    item(ui, "Copy screen", "", Action::CopyScreen);
    ui.separator();
    item(ui, "Find…", "Ctrl+Shift+F", Action::Find);
    choice
}

impl Terminal {
    /// Allow the host to keep this pane enabled while its own popup is active.
    pub fn context_menu_open(&self, ctx: &Context) -> bool {
        self.menu_id.is_some_and(|id| Popup::is_id_open(ctx, id))
    }

    fn select_all(&mut self) {
        let first = Point::new(self.term.topmost_line(), Column(0));
        let last = Point::new(self.term.bottommost_line(), self.term.last_column());
        let mut selection = Selection::new(SelectionType::Simple, first, Side::Left);
        selection.update(last, Side::Right);
        self.term.selection = Some(selection);
    }

    /// Also consume the opening and dismissal frames so an Escape, Enter or click
    /// used for the menu never reaches the PTY or changes the selection.
    pub(super) fn context_menu(&mut self, ui: &Ui, response: &Response) -> bool {
        let ctx = ui.ctx();
        let was_open = self.context_menu_open(ctx);
        if !was_open || !ui.is_enabled() || self.review.is_some() {
            self.menu_line = None;
        }
        if !ui.is_enabled() || self.review.is_some() {
            if let Some(id) = self.menu_id.take() {
                Popup::close_id(ctx, id);
            }
            return was_open;
        }
        // A newly focused split was disabled when egui hit-tested the initial press.
        let clicked = response.secondary_clicked()
            || (response.contains_pointer()
                && ui.input(|i| i.pointer.button_clicked(PointerButton::Secondary)));
        let open = clicked && !self.reports_mouse(ui);
        if !was_open && !open {
            return false;
        }
        let mut popup = Popup::context_menu(response);
        if open {
            // Capture the logical line now. Output can scroll while the user
            // chooses a command, and moving the pointer must not change it.
            self.menu_line = ui.input(|i| i.pointer.interact_pos()).and_then(|pos| {
                let (point, _) = self.location(response.rect, pos);
                let start = self.term.line_search_left(point);
                let end = self.term.line_search_right(point);
                let line = self.term.bounds_to_string(start, end);
                let line = line.trim_end_matches('\n');
                (!line.is_empty()).then(|| line.to_owned())
            });
            // Close Find but keep its matched text selected for Copy.
            self.search = None;
            self.menu_id = Some(Popup::default_response_id(response));
            response.surrender_focus();
            popup = popup.open_memory(SetOpenCommand::Bool(true));
        }
        let selected = self.term.selection.as_ref().is_some_and(|s| !s.is_empty());
        let action = popup
            .show(|ui| entries(ui, selected, self.menu_line.is_some()))
            .and_then(|res| res.inner);
        if action.is_some() || response.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            response.request_focus();
            self.focus_requested = false;
        }
        match action {
            Some(Action::Copy) => {
                if let Some(text) = self.selected_text().filter(|s| !s.is_empty()) {
                    ctx.copy_text(text);
                }
            }
            // Native eframe emits Event::Paste for this viewport. This preserves
            // file-list filtering, paste review and bracketed-paste handling.
            Some(Action::Paste) => ctx.send_viewport_cmd(ViewportCommand::RequestPaste),
            Some(Action::SelectAll) => self.select_all(),
            Some(Action::CopyLine) => {
                if let Some(line) = self.menu_line.take() {
                    ctx.copy_text(line);
                }
            }
            Some(Action::CopyScreen) => {
                let text = self.visible_text();
                let text = text.trim_end_matches('\n');
                if !text.is_empty() {
                    ctx.copy_text(text.to_owned());
                }
            }
            Some(Action::Find) => self.open_search(),
            None => {}
        }
        true
    }
}
