//! Every transcript needs an explicit destination and a separate start action.
use super::{message, session_text};
use crate::{App, State, model::Result, style::*};
use egui::{Label, Ui};
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

use super::{EXISTS, WRITE, export};

pub struct Transcript {
    id: u64,
    error: Option<&'static str>,
    accepted: bool,
}

fn create_private(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => EXISTS,
        _ => WRITE,
    })
}

enum Choice {
    Log,
    History,
    Selection,
}

impl Transcript {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            error: None,
            accepted: false,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let Some(tab) = app.tabs.iter_mut().find(|tab| tab.id == self.id) else {
            return true;
        };
        ui.heading("Terminal transcript");
        ui.add(Label::new(session_text(tab)).wrap());
        rule(ui);
        let mut choice = None;
        if tab.terminal.has_log() {
            ui.horizontal_wrapped(|ui| {
                if tab.terminal.is_logging() {
                    ui.colored_label(ui.visuals().warn_fg_color, "●  Recording this tab");
                    if ui.add(ActionButton::new("Stop recording")).clicked() {
                        tab.terminal.stop_log();
                        self.accepted = false;
                        ui.ctx().request_repaint();
                    }
                } else {
                    ui.weak("Finishing the transcript…");
                }
            });
        } else {
            ui.label("Record the output you receive from now on. Recording stops when the tab closes or disconnects.");
        }
        ui.weak("Logs include printed commands, prompts and errors. Control sequences are removed. Full-screen programs can produce repeated text.");
        ui.checkbox(
            &mut self.accepted,
            "I understand that plain text files may contain secrets.",
        );
        ui.add_enabled_ui(self.accepted, |ui| {
            ui.horizontal_wrapped(|ui| {
                if !tab.terminal.has_log()
                    && tab.state == State::Live
                    && confirm(ui, "Start recording…", Icon::Play).clicked()
                {
                    choice = Some(Choice::Log);
                }
                if action_button(ui, "Save scrollback…", Icon::Save).clicked() {
                    choice = Some(Choice::History);
                }
                if ui
                    .add_enabled(
                        tab.terminal.selected_text().is_some(),
                        ActionButton::new("Save selection…").with_icon(Icon::Save),
                    )
                    .clicked()
                {
                    choice = Some(Choice::Selection);
                }
            });
        });
        ui.weak("Use a new filename in a private folder. Existing files stay untouched.");
        if let Some(choice) = choice {
            let default = format!("hopterm-tab-{}.txt", self.id);
            if let Some(path) = rfd::FileDialog::new().set_file_name(default).save_file() {
                let result = match choice {
                    Choice::Log => {
                        create_private(&path).and_then(|file| tab.terminal.start_log(file))
                    }
                    Choice::History => export(&path, &tab.terminal.history_text()),
                    Choice::Selection => tab
                        .terminal
                        .selected_text()
                        .ok_or("The selection is empty.")
                        .and_then(|text| export(&path, &text)),
                };
                if let Err(error) = result {
                    self.error = Some(error);
                } else {
                    app.tell(if matches!(choice, Choice::Log) {
                        "Recording output. Stop in Tools → Terminal transcript."
                    } else {
                        "Terminal text saved."
                    });
                    return true;
                }
            }
        }
        message(ui, self.error);
        ui.add(ActionButton::new("Done")).clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_and_export_never_clobber_an_existing_name() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history.txt");
        export(&path, "known").unwrap();
        assert_eq!(create_private(&path).unwrap_err(), EXISTS);
        assert_eq!(export(&path, "wrong"), Err(EXISTS));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "known");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
                0
            );
        }
    }
}
