//! A detached window only moves the terminal view. The owning tab, connection,
//! file operations, scrollback and pending output stay in the same App.
use super::session_text;
use crate::{App, State, Tab, chrome, style::*};
use egui::{
    CentralPanel, Context, Frame, Label, Popup, Rect, Ui, ViewportBuilder, ViewportClass,
    ViewportCommand, ViewportId,
};

fn viewport(id: u64) -> ViewportId {
    ViewportId::from_hash_of(("hopterm-terminal", id))
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Keep,
    Return,
    Unsupported,
}

fn render(ctx: &Context, tab: &mut Tab, blocked: bool, font: f32) -> Action {
    if ctx.input(|i| i.viewport().close_requested()) {
        return Action::Return;
    }
    // As in the main window, an OS file-list paste can include a text copy
    // of its path. Never let that path turn into terminal input.
    if ctx.input(|i| {
        i.events
            .iter()
            .any(|event| matches!(event, egui::Event::Paste(_)))
    }) && arboard::Clipboard::new()
        .and_then(|mut cb| cb.get().file_list())
        .is_ok_and(|p| !p.is_empty())
    {
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_))));
    }
    let mut action = Action::Keep;
    egui::TopBottomPanel::top(egui::Id::new(("detached-toolbar", tab.id)))
        .frame(
            Frame::NONE
                .fill(ctx.style().visuals.panel_fill)
                .inner_margin(7),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if action_button(ui, "Return to tab", Icon::Back).clicked() {
                    action = Action::Return;
                }
                if tab.terminal.is_logging() {
                    ui.colored_label(ui.visuals().warn_fg_color, "● REC");
                }
                if blocked {
                    ui.weak("Finish the dialog in HopTerm to continue.");
                } else {
                    let text = session_text(tab);
                    ui.add(Label::new(&text).truncate()).on_hover_text(text);
                }
            });
        });
    if action == Action::Return {
        return action;
    }
    let bg = if ctx.style().visuals.dark_mode {
        color(0x0c111a)
    } else {
        egui::Color32::WHITE
    };
    CentralPanel::default()
        .frame(Frame::NONE.fill(bg).inner_margin(12))
        .show(ctx, |ui| {
            if blocked || !ctx.input(|i| i.focused) {
                ui.visuals_mut().disabled_alpha = 0.98;
                ui.disable();
            }
            tab.terminal.set_font_size(font);
            for event in tab.terminal.show_on_background(ui) {
                tab.handle(event);
            }
        });
    action
}

fn window(ctx: &Context, tab: &mut Tab, blocked: bool, font: f32) -> Action {
    let id = viewport(tab.id);
    let title = format!("HopTerm · #{}  {}", tab.id, tab.name);
    let builder = ViewportBuilder::default()
        .with_title(title)
        .with_inner_size([880., 520.])
        .with_min_inner_size([420., 225.])
        .with_drag_and_drop(false);
    // egui 0.33 expects the immediate renderer to invoke the callback even
    // when the OS rejects creation. Recover only that backend failure.
    let mut invoked = false;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ctx.show_viewport_immediate(id, builder, |child, class| {
            invoked = true;
            if class == ViewportClass::Embedded {
                Action::Unsupported
            } else {
                render(child, tab, blocked, font)
            }
        })
    }));
    match result {
        Ok(action) => action,
        Err(_) if !invoked => Action::Unsupported,
        Err(e) => std::panic::resume_unwind(e),
    }
}

impl App {
    pub fn toggle_detached(&mut self, ctx: &Context) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if self.productivity.detached.remove(&tab.id) {
            self.files_focus = false;
        } else if tab.files_only || tab.state != State::Live {
            self.tell("Choose a connected terminal to detach.");
            return;
        } else if ctx.embed_viewports() || self.smoke.is_some() {
            self.tell("A separate terminal window is unavailable on this display.");
            return;
        } else {
            self.productivity.detached.insert(tab.id);
        }
        tab.terminal.request_focus();
        ctx.request_repaint();
    }

    pub fn detached_placeholder(&mut self, ui: &mut Ui, i: usize, area: Rect) -> bool {
        let tab = &self.tabs[i];
        if !self.productivity.detached.contains(&tab.id) {
            return false;
        }
        let id = tab.id;
        let mut pane = chrome::child(ui, ("detached", id), area);
        pane.vertical_centered(|ui| {
            ui.add_space((area.height() / 2. - 66.).max(0.));
            ui.strong("Terminal in separate window");
            ui.add(Label::new(session_text(tab)).truncate());
            if action_button(ui, "Show window", Icon::Windows).clicked() {
                ui.ctx()
                    .send_viewport_cmd_to(viewport(id), ViewportCommand::Minimized(false));
                ui.ctx()
                    .send_viewport_cmd_to(viewport(id), ViewportCommand::Focus);
            }
            action_button(ui, "Return to tab", Icon::Back).clicked()
        })
        .inner
        .then(|| {
            self.productivity.detached.remove(&id);
            self.select(i);
            ui.ctx().request_repaint();
        });
        true
    }

    pub(super) fn draw_detached(&mut self, ctx: &Context) {
        if self.productivity.detached.is_empty() {
            return;
        }
        let blocked = self.dialog.is_some() || Popup::is_any_open(ctx) || self.quit;
        let active = self.active;
        let mut select = None;
        let mut unsupported = false;
        self.productivity.detached.retain(|id| {
            let Some((i, tab)) = self.tabs.iter_mut().enumerate().find(|(_, t)| t.id == *id) else {
                return false;
            };
            if tab.files_only || tab.state != State::Live {
                ctx.request_repaint();
                return false;
            }
            let action = window(ctx, tab, blocked, self.work.settings.font);
            if action == Action::Keep {
                return true;
            }
            if action == Action::Unsupported {
                unsupported = true;
            } else if !blocked {
                select = Some(i);
            }
            if active == i {
                tab.terminal.request_focus();
            }
            ctx.request_repaint();
            false
        });
        if let Some(i) = select {
            self.select(i);
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if unsupported {
            self.tell("Could not open the separate window. The terminal stayed in its tab.");
        }
    }
}
