//! The sidebar holds only the selected profile id. Resolve the live profile
//! after the menu closes so a stale popup never brings back an old login.
use crate::{App, Dialog, Editor, Profile, State, style::*};
use egui::{Context, Key, Popup, Response, Ui};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Connect,
    Sftp,
    Edit,
    Rename,
    Duplicate,
    CopyAddress,
    CopyUser,
    Remove,
    Switch(u64),
    Files(u64),
    Tunnels(u64),
}

fn entries(ui: &mut Ui, active: Option<u64>) -> Option<Action> {
    use Action::*;
    ui.set_width(224.);
    ui.spacing_mut().item_spacing.y = 1.;
    let mut item = None;
    let mut command = |ui: &mut Ui, label: &str, hint: &str, glyph: &str, action| {
        if menu_item(ui, true, label, hint, glyph).clicked() {
            item = Some(action);
            ui.close();
        }
    };
    command(ui, "Connect in new tab", "Enter", "terminal", Connect);
    command(ui, "Open SFTP only", "", "folder", Sftp);
    if let Some(id) = active {
        command(ui, "Switch to session", "", "right", Switch(id));
        command(ui, "Browse files", "", "folder", Files(id));
        command(ui, "SSH tunnels…", "", "host", Tunnels(id));
    }
    rule(ui);
    command(ui, "Rename host…", "", "right", Rename);
    command(ui, "Edit host…", "F2", "settings", Edit);
    command(ui, "Duplicate host…", "", "copy", Duplicate);
    command(ui, "Copy address", "", "copy", CopyAddress);
    command(ui, "Copy username", "", "copy", CopyUser);
    rule(ui);
    command(ui, "Remove host…", "Del", "close", Remove);
    item
}

pub(super) fn interact(
    row: &Response,
    more: &Response,
    id: Uuid,
    selected: &mut Option<Uuid>,
    live: Option<u64>,
) -> Option<Action> {
    let ctx = &row.ctx;
    let was_selected = *selected == Some(id);
    if row.clicked() || row.secondary_clicked() || more.clicked() || more.secondary_clicked() {
        *selected = Some(id);
        row.request_focus();
    }
    let mut action = None;
    // A fast click on two neighbouring hosts must never open the second.
    if row.double_clicked() && was_selected {
        action = Some(Action::Connect);
    }
    if row.has_focus() && *selected == Some(id) && !Popup::is_any_open(ctx) {
        ctx.input_mut(|input| {
            if input.modifiers.is_none() {
                for (key, choice) in [
                    (Key::Enter, Action::Connect),
                    (Key::F2, Action::Edit),
                    (Key::Delete, Action::Remove),
                ] {
                    if input.consume_key(egui::Modifiers::NONE, key) {
                        action = Some(choice);
                    }
                }
            }
        });
    }
    let mut show = |ui: &mut Ui| {
        if let Some(a) = entries(ui, live) {
            action = Some(a);
        }
    };
    Popup::context_menu(row).show(&mut show);
    let mut menu = Popup::menu(more);
    if more.secondary_clicked() {
        menu = menu.open_memory(egui::SetOpenCommand::Bool(true));
    }
    menu.show(show);
    action
}

fn duplicate(profile: &Profile) -> Profile {
    let mut copy = Profile {
        address: profile.address.clone(),
        ..Profile::default()
    };
    while copy.address.name.len() > 152 {
        copy.address.name.pop();
    }
    copy.address.name.push_str(" (copy)");
    copy
}

impl App {
    pub(super) fn host_command(&mut self, ctx: &Context, id: Uuid, action: Action) {
        let Some(profile) = self.work.hosts.iter().find(|p| p.id == id) else {
            return;
        };
        match action {
            Action::Connect => self.open_profile(profile.clone()),
            Action::Sftp => {
                let mut edit = Editor::new(profile.clone());
                edit.files_only = true;
                self.connect_or_unlock(edit);
            }
            Action::Rename => {
                self.dialog = Some(Dialog::RenameHost(Box::new(
                    crate::dialogs::RenameHost::new(profile),
                )))
            }
            Action::Edit => {
                self.dialog = Some(Dialog::Editor(Box::new(Editor::new(profile.clone()))))
            }
            Action::Duplicate => {
                self.dialog = Some(Dialog::Editor(Box::new(Editor::new(duplicate(profile)))))
            }
            Action::Remove => self.dialog = Some(Dialog::Remove(id)),
            Action::CopyAddress => {
                ctx.copy_text(profile.address.host.clone());
                self.tell("Host address copied");
            }
            Action::CopyUser => {
                ctx.copy_text(profile.address.user.clone());
                self.tell("Username copied");
            }
            Action::Switch(tab) | Action::Files(tab) | Action::Tunnels(tab) => {
                let Some(i) = self.tabs.iter().position(|t| {
                    t.id == tab
                        && t.state == State::Live
                        && t.profile.as_ref().is_some_and(|p| {
                            p.id == id && p.address.target() == profile.address.target()
                        })
                }) else {
                    self.tell("That session has closed");
                    return;
                };
                self.select(i);
                if matches!(action, Action::Files(_)) {
                    self.run(crate::actions::CommandId::Files, ctx);
                }
                if matches!(action, Action::Tunnels(_)) {
                    self.dialog = Some(Dialog::Tunnels(tab));
                }
            }
        }
    }
}
