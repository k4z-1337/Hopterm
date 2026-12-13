use super::*;
use hopterm_ssh::GeneratedKey;
use std::path::PathBuf;

pub(crate) struct Generate {
    editor: Option<Box<Editor>>,
    path: Option<PathBuf>,
    secret: Secret,
    repeat: Secret,
    unprotected: bool,
    worker: Option<mpsc::Receiver<Result<GeneratedKey>>>,
    ready: Option<GeneratedKey>,
    error: &'static str,
    copied: bool,
}

impl Generate {
    pub(super) fn new(mut editor: Box<Editor>) -> Self {
        editor.pass = Secret::default();
        Self {
            editor: Some(editor),
            path: None,
            secret: Secret::default(),
            repeat: Secret::default(),
            unprotected: false,
            worker: None,
            ready: None,
            error: "",
            copied: false,
        }
    }
    pub(crate) fn clear(&mut self) {
        self.secret = Secret::default();
        self.repeat = Secret::default();
    }
    fn back(&mut self) -> Action {
        let Some(mut editor) = self.editor.take() else {
            return Action::Close;
        };
        if self.ready.is_some()
            && let Some(path) = self.path.take()
        {
            editor.path = path.display().to_string();
            editor.profile.key = path;
            editor.message.clear();
        }
        Action::Show(Dialog::Editor(editor))
    }
    fn start(&mut self) -> Result<()> {
        let path = self
            .path
            .clone()
            .ok_or("Choose a new private key file first.")?;
        if path.to_str().is_none() {
            return Err("Choose a UTF-8 filename.");
        }
        if !self.unprotected && (self.secret.trim().is_empty() || self.secret != self.repeat) {
            return Err("Enter matching passphrases or explicitly choose no passphrase.");
        }
        let pass = (!self.unprotected).then(|| std::mem::take(&mut self.secret));
        self.clear();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("hopterm-keygen".into())
            .spawn(move || {
                let _ = tx.send(hopterm_ssh::generate_ed25519(&path, pass));
            })
            .map_err(|_| "Could not start the key generator.")?;
        self.worker = Some(rx);
        Ok(())
    }
    pub(super) fn show(&mut self, ui: &mut Ui) -> Action {
        if let Some(rx) = &self.worker {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.strong("Creating your Ed25519 key…");
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(75));
                    return Action::Stay;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err("Key generation stopped. Check both files before retrying.")
                }
            };
            self.worker = None;
            match result {
                Ok(key) => self.ready = Some(key),
                Err(error) => self.error = error,
            }
        }
        if let (Some(key), Some(path)) = (&self.ready, &self.path) {
            ui.heading("Ed25519 key created");
            ui.weak("Keep the private file on this computer.");
            ui.monospace(path.display().to_string());
            rule(ui);
            ui.strong("Public key fingerprint");
            ui.monospace(&key.fingerprint);
            ui.label(
                "Give only the .pub file or the copied public key to your server administrator.",
            );
            let copy_text = if self.copied {
                "Public key copied"
            } else {
                "Copy public key"
            };
            if ui.add(ActionButton::new(copy_text)).clicked() {
                ui.ctx().copy_text(key.public.clone());
                self.copied = true;
            }
            rule(ui);
            if confirm(ui, "Use key file", Icon::Key).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape))
            {
                return self.back();
            }
            return Action::Stay;
        }
        ui.heading("Generate an SSH key");
        ui.weak("Create an Ed25519 key and a matching .pub file. Existing files stay untouched.");
        rule(ui);
        if action_button(ui, "Choose private key file…", Icon::Folder).clicked()
            && let Some(path) = rfd::FileDialog::new()
                .set_file_name("id_ed25519")
                .save_file()
        {
            self.path = Some(path);
            self.error = "";
        }
        if let Some(path) = &self.path {
            ui.monospace(path.display().to_string());
        } else {
            ui.weak("Choose a private folder on this computer.");
        }
        if check(ui, &mut self.unprotected, "Create without a passphrase").changed() {
            self.clear();
        }
        if self.unprotected {
            warn(ui, "Anyone who can read this file can use this key.");
        } else {
            secret_field(ui, &mut self.secret, "New key passphrase", false);
            secret_field(ui, &mut self.repeat, "Confirm passphrase", false);
            ui.weak("Use a long, unique passphrase. You will enter it again when connecting.");
        }
        warn(ui, self.error);
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            if confirm(ui, "Generate key", Icon::Key).clicked() {
                self.error = self.start().err().unwrap_or_default();
                return Action::Stay;
            }
            if cancel(ui) {
                return self.back();
            }
            Action::Stay
        })
        .inner
    }
}
