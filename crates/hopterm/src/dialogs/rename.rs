use super::{Action, Address, App, Icon, Profile, Result, Uuid, cancel, confirm, rule, warn};
use egui::{
    Key, TextEdit, Ui,
    text::{CCursor, CCursorRange},
};

pub(crate) struct RenameHost {
    id: Uuid,
    original: Address,
    name: String,
    first: bool,
    error: &'static str,
}

impl RenameHost {
    pub(crate) fn new(profile: &Profile) -> Self {
        Self {
            id: profile.id,
            original: profile.address.clone(),
            name: profile.address.name.clone(),
            first: true,
            error: "",
        }
    }

    fn save(&self, app: &mut App) -> Result<()> {
        // An in-flight login may have saved a new credential since the menu
        // opened. Never write an old credential snapshot back over it.
        let mut p = app
            .work
            .hosts
            .iter()
            .find(|p| {
                p.id == self.id
                    && p.address.target() == self.original.target()
                    && p.address.via == self.original.via
                    && p.address.name == self.original.name
            })
            .cloned()
            .ok_or("This host changed. Reopen it to review the current details.")?;
        p.address.name.clone_from(&self.name);
        p.address
            .normalize()
            .map_err(|_| "Use up to 160 bytes without control or direction characters.")?;
        if p.address.name != self.original.name {
            app.save_profile(p)?;
        }
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App) -> Action {
        ui.heading("Rename host");
        ui.monospace(self.original.target());
        rule(ui);
        let label = ui.label("Name");
        let mut out = TextEdit::singleline(&mut self.name)
            .id_salt(("rename-host", self.id))
            .margin(egui::Margin::symmetric(6, 5))
            .desired_width(f32::INFINITY)
            .hint_text(&self.original.host)
            .show(ui);
        let field = out.response.labelled_by(label.id);
        if self.first {
            field.request_focus();
            out.state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(self.name.chars().count()),
            )));
            out.state.store(ui.ctx(), field.id);
            self.first = false;
        }
        if field.changed() {
            self.error = "";
        }
        ui.weak("Leave blank to use the address. Open tabs keep their connection.");
        warn(ui, self.error);
        rule(ui);
        ui.horizontal(|ui| {
            let submit = confirm(ui, "Rename", Icon::Check).clicked()
                || (field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
            if cancel(ui) {
                return Action::Close;
            }
            if submit {
                match self.save(app) {
                    Ok(()) => return Action::Close,
                    Err(message) => {
                        self.error = message;
                        field.request_focus();
                    }
                }
            }
            Action::Stay
        })
        .inner
    }
}
