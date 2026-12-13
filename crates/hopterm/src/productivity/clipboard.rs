//! One pending, bounded offer per explicitly enabled tab. Remote output can
//! neither open a modal itself nor inspect or overwrite the OS clipboard.
use super::session_text;
use crate::{App, State, style::*};
use egui::{Label, ScrollArea, Ui};

pub(super) fn show(ui: &mut Ui, app: &mut App, id: u64) -> bool {
    let Some(tab) = app.tabs.iter_mut().find(|t| t.id == id) else {
        return true;
    };
    ui.heading("Clipboard requests");
    ui.add(Label::new(session_text(tab)).wrap());
    rule(ui);
    if tab.state != State::Live || (tab.profile.is_some() && !tab.trusted(&app.work)) {
        tab.terminal.allow_clipboard_requests(false);
        ui.label("Open a live terminal with a trusted connection first.");
    } else {
        let mut enabled = tab.terminal.clipboard_requests();
        if ui
            .checkbox(&mut enabled, "Review OSC 52 copy requests from this tab")
            .changed()
        {
            tab.terminal.allow_clipboard_requests(enabled);
        }
        ui.weak("Allow terminal apps to suggest up to 4 KiB of UTF-8 text. Each copy needs your approval. This setting ends on disconnect. Clipboard reads are always blocked.");
        if let Some(text) = tab.terminal.clipboard_offer() {
            rule(ui);
            ui.strong("Suggested text");
            ScrollArea::vertical()
                .id_salt("clipboard-text")
                .max_height(156.)
                .show(ui, |ui| {
                    ui.monospace(text);
                });
            if text.contains('\n') {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    if text.ends_with('\n') {
                        "Ends with a line break. Pasting it into a shell could run commands."
                    } else {
                        "Contains line breaks. Pasting it into a shell could run commands."
                    },
                );
            }
            ui.label("Check the full contents before replacing your clipboard.");
            let (discard, copy) = ui
                .horizontal(|ui| {
                    (
                        ui.add(ActionButton::new("Discard")).clicked(),
                        confirm(ui, "Copy once", Icon::Copy).clicked(),
                    )
                })
                .inner;
            if copy {
                ui.ctx().copy_text(text.to_owned());
                tab.terminal.discard_offer();
                return true;
            }
            if discard {
                tab.terminal.discard_offer();
            }
        } else if enabled {
            ui.label("No pending copy. Return here to review the next request.");
        }
    }
    rule(ui);
    ui.add(ActionButton::new("Done")).clicked()
}
