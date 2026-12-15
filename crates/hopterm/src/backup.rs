use super::{
    model::*,
    session::{State, Tab},
    style::*,
};
use egui::*;
use hopterm_backup as api;
use hopterm_ssh::BackupRoute;
use hopterm_vault::Vault;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf, sync::mpsc};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

const CHANGED: &str = "A selected password changed. Review your selection again.";
pub(crate) type Selection = HashMap<Uuid, Uuid>; // profile ID -> approved credential ID

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    version: u8,
    settings: Settings,
    profiles: Vec<Portable>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Portable {
    address: Address,
    secret: Option<Password>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Password {
    expected: String,
    value: String,
}
impl Drop for Password {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

fn reveal(c: &Credential, a: &Address, vault: &mut Option<Vault>) -> Result<Password> {
    let mut value = c.read(a, vault)?;
    Ok(Password {
        value: std::mem::take(&mut *value),
        expected: c.fingerprint.clone(),
    })
}

// Keep the unwrapped vault key on its owner thread. Only references to explicitly
// selected OS credentials cross to the worker that talks to the keychain.
pub(crate) struct Export {
    data: Snapshot,
    keychain: Vec<(usize, Credential)>,
}
impl Export {
    pub(crate) fn capture(
        w: &Workspace,
        selected: &Selection,
        vault: &mut Option<Vault>,
    ) -> Result<Self> {
        if !selected.is_empty()
            && let Some(header) = &w.header
            && !vault
                .as_mut()
                .is_some_and(|v| v.header() == header && v.is_unlocked())
        {
            return Err("Unlock your workspace vault before backing up passwords.");
        }
        let mut profiles = Vec::with_capacity(w.hosts.len());
        let mut keychain = Vec::new();
        let mut outstanding = selected.clone();
        for p in &w.hosts {
            let mut secret = None;
            if let Some(expected) = outstanding.remove(&p.id) {
                let c = p
                    .credential
                    .as_ref()
                    .filter(|c| c.id == expected)
                    .ok_or(CHANGED)?;
                if c.sealed.is_some() {
                    secret = Some(reveal(c, &p.address, vault)?);
                } else {
                    keychain.push((profiles.len(), c.clone()));
                }
            }
            profiles.push(Portable {
                address: p.address.clone(),
                secret,
            });
        }
        if !outstanding.is_empty() {
            return Err(CHANGED);
        }
        let mut data = Snapshot {
            version: 1,
            settings: w.settings.clone(),
            profiles,
        };
        data.validate()?;
        Ok(Self { data, keychain })
    }

    pub(crate) fn encode(mut self) -> Result<Zeroizing<Vec<u8>>> {
        for (index, c) in self.keychain {
            let p = &mut self.data.profiles[index];
            p.secret = Some(reveal(&c, &p.address, &mut None)?);
        }
        // Apply the restore contract before writing any bytes, including to the server.
        self.data.validate()?;
        let bytes = serde_json::to_vec(&self.data).map_err(|_| "Cannot serialize backup.")?;
        Ok(Zeroizing::new(bytes))
    }
}

impl Snapshot {
    pub(crate) fn hosts(&self) -> impl ExactSizeIterator<Item = (&Address, bool)> {
        self.profiles
            .iter()
            .map(|p| (&p.address, p.secret.is_some()))
    }

    fn validate(&mut self) -> Result<()> {
        if self.version != 1
            || self.profiles.len() > MAX_PROFILES
            || !(10.0..=28.0).contains(&self.settings.font)
        {
            return Err("Unsupported backup format, profile count or text size.");
        }
        for p in &mut self.profiles {
            p.address.normalize()?;
            if let Some(secret) = &p.secret {
                decode(&secret.expected)?;
                if p.address.method != Method::Password
                    || !(1..=hopterm_vault::MAX_SECRET).contains(&secret.value.len())
                {
                    return Err("Invalid credential in backup.");
                }
            }
        }
        Ok(())
    }

    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        let mut data: Self =
            serde_json::from_slice(bytes).map_err(|_| "Invalid HopTerm snapshot.")?;
        data.validate()?;
        Ok(data)
    }

    pub(crate) fn stage(&self, mut vault: Option<&mut Vault>, passwords: bool) -> Result<Import> {
        let mut staged = Import {
            profiles: Vec::new(),
            settings: self.settings.clone(),
        };
        for p in &self.profiles {
            let mut profile = Profile {
                address: p.address.clone(),
                ..Default::default()
            };
            if passwords && let Some(secret) = &p.secret {
                let saved = Credential::store(
                    &p.address,
                    secret.expected.clone(),
                    &secret.value,
                    vault.as_deref_mut(),
                );
                match saved {
                    Ok(c) => profile.credential = Some(c),
                    Err(e) => {
                        staged.cleanup()?;
                        return Err(e);
                    }
                }
            }
            staged.profiles.push(profile);
        }
        Ok(staged)
    }
}

// A failed keychain write or disconnected receiver must not strand earlier entries.
pub(crate) struct Import {
    profiles: Vec<Profile>,
    settings: Settings,
}
impl Import {
    pub(crate) fn apply(mut self, workspace: &mut Workspace, store: &Store) -> Result<()> {
        let previous = workspace.hosts.len();
        let old = std::mem::replace(&mut workspace.settings, self.settings.clone());
        workspace.hosts.append(&mut self.profiles);
        if store.save(workspace).is_err() {
            workspace.settings = old;
            self.profiles = workspace.hosts.split_off(previous);
            self.cleanup()?;
            return Err(
                "Restore cancelled. Could not save workspace.json. The previous workspace is unchanged.",
            );
        }
        Ok(())
    }
    fn cleanup(&mut self) -> Result<()> {
        let mut result = Ok(());
        for p in self.profiles.drain(..) {
            if let Some(c) = p.credential
                && c.delete(&p.address).is_err()
            {
                result = Err(CLEANUP_FAILED);
            }
        }
        result
    }
}
impl Drop for Import {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

pub fn secret_field(ui: &mut Ui, s: &mut Secret, hint: &str, show: bool) -> Response {
    let mut output = TextEdit::singleline(&mut **s)
        .margin(Margin::symmetric(6, 5))
        .password(!show)
        .hint_text(hint)
        .desired_width(f32::INFINITY)
        .show(ui);
    // egui remembers plain text in the undo buffer, including for password
    // widgets. A future dialog may reuse the same widget ID.
    output.state.clear_undoer();
    output.response
}
enum Outcome {
    Saved(String),
    Loaded(Snapshot),
    Imported(Import),
}
enum Storage {
    File(PathBuf),
    Ssh(BackupRoute),
    Tunnel(u16),
}
struct Task {
    storage: Storage,
    token: Secret,
    code: Secret,
    revision: u64,
    data: Option<Export>,
}
impl Task {
    fn run(mut self) -> Result<Outcome> {
        if let Some(data) = self.data {
            let bytes = data.encode()?;
            let rev = match &mut self.storage {
                Storage::File(file) => {
                    api::save_file(file, &self.code, &bytes)?;
                    return Ok(Outcome::Saved("Encrypted file saved and verified.".into()));
                }
                Storage::Ssh(route) => {
                    api::upload_via(|| route.open(), &self.token, &self.code, &bytes)?
                }
                Storage::Tunnel(port) => api::upload(*port, &self.token, &self.code, &bytes)?,
            };
            Ok(Outcome::Saved(format!(
                "Verified remote backup · revision {rev}"
            )))
        } else {
            let revision = (self.revision != 0).then_some(self.revision);
            let bytes = Zeroizing::new(match &mut self.storage {
                Storage::File(file) => api::load_file(file, &self.code)?,
                Storage::Ssh(route) => {
                    api::restore_via(|| route.open(), &self.token, &self.code, revision)?
                }
                Storage::Tunnel(port) => api::restore(*port, &self.token, &self.code, revision)?,
            });
            Ok(Outcome::Loaded(Snapshot::parse(&bytes)?))
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Destination {
    File,
    Ssh,
    Tunnel,
}
#[derive(PartialEq)]
struct Target {
    tab: u64,
    label: String,
    fingerprint: String,
}
impl Target {
    fn verified(w: &Workspace, active: Option<&Tab>) -> Option<Self> {
        let tab = active?;
        let address = &tab.profile.as_ref()?.address;
        let key = tab.key.as_ref()?;
        if tab.state != State::Live
            || w.trust.get(&address.endpoint()) != Some(key)
            || decode(key).is_err()
        {
            return None;
        }
        Some(Self {
            tab: tab.id,
            label: address.target(),
            fingerprint: key.clone(),
        })
    }
}
pub struct Backup {
    destination: Destination,
    target: Option<Target>,
    approved: bool,
    token: Secret,
    code: Secret,
    show: bool,
    port: u16,
    revision: u64,
    selected: Selection,
    progress: Option<mpsc::Receiver<Result<Outcome>>>,
    preview: Option<Snapshot>,
    status: String,
    error: Option<&'static str>,
    include: bool,
    confirmed: bool,
}
impl Default for Backup {
    fn default() -> Self {
        Self {
            destination: Destination::File,
            target: None,
            approved: false,
            token: Secret::default(),
            code: Secret::default(),
            show: false,
            port: api::DEFAULT_PORT,
            revision: 0,
            selected: Selection::new(),
            progress: None,
            preview: None,
            status: String::new(),
            error: None,
            include: false,
            confirmed: false,
        }
    }
}
pub enum BackupView {
    Stay,
    Imported,
    Close,
}

impl Backup {
    pub fn for_session(workspace: &Workspace, active: Option<&Tab>) -> Self {
        let target = Target::verified(workspace, active);
        Self {
            destination: if target.is_some() {
                Destination::Ssh
            } else {
                Destination::File
            },
            target,
            ..Self::default()
        }
    }

    pub fn busy(&self) -> bool {
        self.progress.is_some()
    }

    fn run(&mut self, work: impl FnOnce() -> Result<Outcome> + Send + 'static) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("hopterm-backup".into())
            .spawn(move || {
                let _ = tx.send(work());
            })
            .map_err(|_| "Unable to start the backup worker.")?;
        self.progress = Some(rx);
        self.preview = None;
        self.include = false;
        self.approved = false;
        self.selected.clear();
        self.status.clear();
        self.error = None;
        self.show = false;
        Ok(())
    }

    fn start(
        &mut self,
        w: &Workspace,
        v: &mut Option<Vault>,
        save: bool,
        active: Option<&Tab>,
    ) -> Result<()> {
        api::validate_recovery_code(&self.code)?;
        if save && !self.confirmed {
            return Err("Save the recovery code separately before continuing.");
        }
        if self.destination != Destination::File && self.token.is_empty() {
            return Err("Enter the server token printed by hopterm-backup pair.");
        }
        let storage = match self.destination {
            Destination::Ssh => {
                let tab = active.ok_or("Open a verified SSH session to your backup host.")?;
                if !self.approved
                    || self.target.is_none()
                    || self.target != Target::verified(w, active)
                {
                    return Err("Confirm the verified SSH session for this operation.");
                }
                Storage::Ssh(BackupRoute::request(|cmd| tab.send(cmd)))
            }
            Destination::Tunnel => Storage::Tunnel(self.port),
            Destination::File => {
                let dialog = rfd::FileDialog::new().add_filter("HopTerm backup", &["hopbackup"]);
                let path = if save {
                    dialog.set_file_name("HopTerm.hopbackup").save_file()
                } else {
                    dialog.pick_file()
                };
                let Some(path) = path else { return Ok(()) };
                Storage::File(path)
            }
        };
        let task = Task {
            storage,
            code: self.code.clone(),
            token: self.token.clone(),
            revision: self.revision,
            data: if save {
                Some(Export::capture(w, &self.selected, v)?)
            } else {
                None
            },
        };
        self.run(move || task.run())
    }

    fn import(&mut self, w: &mut Workspace, v: &mut Option<Vault>, store: &Store) -> Result<bool> {
        let preview = self.preview.as_ref().ok_or("Preview a backup first.")?;
        if w.hosts.len().saturating_add(preview.profiles.len()) > MAX_PROFILES {
            return Err("Import would exceed 4,096 saved profiles. Remove unused profiles first.");
        }
        if self.include && v.as_ref().map(Vault::header) != w.header.as_deref() {
            return Err("Unlock the workspace vault before importing passwords.");
        }
        if self.include && v.is_none() {
            let preview = self.preview.take().ok_or("Preview a backup first.")?;
            self.run(move || preview.stage(None, true).map(Outcome::Imported))?;
            return Ok(false);
        }
        preview.stage(v.as_mut(), self.include)?.apply(w, store)?;
        self.leave_preview();
        Ok(true)
    }

    fn leave_preview(&mut self) {
        self.include = false;
        self.preview = None;
        self.error = None;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        w: &mut Workspace,
        v: &mut Option<Vault>,
        active: Option<&Tab>,
        store: Option<&Store>,
    ) -> BackupView {
        ui.heading("Encrypted backups");
        let Some(store) = store else {
            ui.label("Open a writable workspace to use backups.");
            return self.close_button(ui);
        };
        if let Some(rx) = &self.progress {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => Err("Backup worker stopped."),
                Err(mpsc::TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Processing snapshot…");
                    });
                    return BackupView::Stay;
                }
            };
            self.progress = None;
            match result {
                Ok(Outcome::Saved(s)) => self.status = s,
                Ok(Outcome::Loaded(s)) => self.preview = Some(s),
                Ok(Outcome::Imported(staged)) => match staged.apply(w, store) {
                    Ok(()) => return BackupView::Imported,
                    Err(e) => self.error = Some(e),
                },
                Err(msg) => self.error = Some(msg),
            }
        }
        if let Some(reason) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, reason);
        } else if !self.status.is_empty() {
            ui.colored_label(accent(ui), &self.status);
        }
        if let Some(preview) = &self.preview {
            ui.label("Restore theme and text size. Add profiles as new entries. Existing profiles and host trust stay unchanged.");
            ScrollArea::vertical().max_height(160.).show(ui, |ui| {
                for p in &preview.profiles {
                    ui.label(format!(
                        "{}   ·   {}{}",
                        p.address.name,
                        p.address.target(),
                        if p.secret.is_some() {
                            "   ·   password"
                        } else {
                            ""
                        }
                    ));
                }
            });
            if preview.profiles.iter().any(|p| p.secret.is_some()) {
                check(
                    ui,
                    &mut self.include,
                    if v.is_some() || w.header.is_some() {
                        "Import included passwords into my vault (unlock required)"
                    } else {
                        "Import included passwords into the system keychain"
                    },
                );
                ui.weak("Passwords remain bound to their original server fingerprint.");
            }
            return ui
                .horizontal_wrapped(|ui| {
                    if confirm(ui, "Import profiles", Icon::Download).clicked() {
                        match self.import(w, v, store) {
                            Ok(true) => return BackupView::Imported,
                            Ok(false) => return BackupView::Stay,
                            Err(e) => self.error = Some(e),
                        }
                    }
                    if action_button(ui, "Back", Icon::Back).clicked() {
                        self.leave_preview();
                    }
                    self.close_button(ui)
                })
                .inner;
        }
        let previous = self.destination;
        ui.horizontal_wrapped(|ui| {
            choice(
                ui,
                &mut self.destination,
                Destination::File,
                "Encrypted file",
                Icon::Lock,
            );
            choice(
                ui,
                &mut self.destination,
                Destination::Ssh,
                "SSH session",
                Icon::Terminal,
            );
            choice(
                ui,
                &mut self.destination,
                Destination::Tunnel,
                "Local port",
                Icon::Next,
            );
        });
        ui.horizontal_wrapped(|ui|{
            ui.weak("Remote storage via PostgreSQL, MySQL or MongoDB");
            ui.hyperlink_to("Server setup", "https://github.com/k4z-1337/Hopterm/blob/main/docs/backup.md#set-up-a-private-backup-server");
        });
        let target = match self.destination {
            Destination::Ssh => Target::verified(w, active),
            _ => None,
        };
        if self.destination != previous || self.target != target {
            self.target = target;
            self.approved = false;
            self.token = Secret::default();
            self.revision = 0;
            self.error = None;
            self.status.clear();
        }
        if self.destination != Destination::File {
            if self.destination == Destination::Ssh {
                if let Some(t) = &self.target {
                    ui.strong(format!("{}   ·   SSH tab {}", t.label, t.tab))
                        .on_hover_text(&t.fingerprint);
                    check(
                        ui,
                        &mut self.approved,
                        "Send the token to this server’s backup service on 127.0.0.1:8741",
                    );
                } else {
                    ui.weak("Open a verified SSH session to the backup host first.");
                }
            } else {
                ui.weak("Start your SSH forward before entering the server token.");
            }
            ui.horizontal(|ui| {
                if self.destination == Destination::Tunnel {
                    ui.monospace("127.0.0.1");
                    if ui
                        .add(DragValue::new(&mut self.port).range(1..=65535))
                        .changed()
                    {
                        self.token = Secret::default();
                    }
                }
                ui.label("Restore revision");
                ui.add(DragValue::new(&mut self.revision));
                ui.weak("0 = latest");
            });
            secret_field(ui, &mut self.token, "Server token", false);
        }
        rule(ui);
        ui.strong("Recovery code");
        if secret_field(
            ui,
            &mut self.code,
            "Enter a code or generate a new one",
            self.show,
        )
        .changed()
        {
            self.confirmed = false;
            self.status.clear();
            self.error = None;
        }
        ui.horizontal(|ui| {
            if action_button(ui, "Generate", Icon::Key).clicked() {
                match api::generate_recovery_code() {
                    Ok(s) => {
                        self.code = Secret::new(s);
                        self.show = true;
                        self.confirmed = false;
                        self.status.clear();
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            check(ui, &mut self.show, "Show");
            check(ui, &mut self.confirmed, "Saved separately");
        });
        ui.weak("Keep the original code for each backup. A lost code cannot be reset.");
        rule(ui);
        ui.strong(format!(
            "{} profiles and appearance settings",
            w.hosts.len()
        ));
        ui.weak("Private keys and local paths stay on this device.");
        let saved = w
            .hosts
            .iter()
            .filter_map(|p| p.credential.as_ref().map(|c| (p, c)));
        if saved.clone().next().is_some() {
            ui.label(format!(
                "Include saved passwords · {} selected",
                self.selected.len()
            ));
            ScrollArea::vertical().max_height(88.).show(ui, |ui| {
                for (p, c) in saved {
                    let mut include = self.selected.get(&p.id) == Some(&c.id);
                    if check(
                        ui,
                        &mut include,
                        format!("{}   ·   {}", p.address.name, p.address.target()),
                    )
                    .changed()
                    {
                        if include {
                            self.selected.insert(p.id, c.id);
                        } else {
                            self.selected.remove(&p.id);
                        }
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            let save = confirm(ui, "Create backup", Icon::Save).clicked();
            let restore = action_button(ui, "Preview restore", Icon::Refresh).clicked();
            if (save || restore)
                && let Err(reason) = self.start(w, v, save, active)
            {
                self.error = Some(reason);
            }
            self.close_button(ui)
        })
        .inner
    }

    fn close_button(&self, ui: &mut Ui) -> BackupView {
        if !self.busy()
            && (ui.add(ActionButton::new("Close")).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape)))
        {
            BackupView::Close
        } else {
            BackupView::Stay
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_workspace() -> Workspace {
        let mut w = Workspace::default();
        w.hosts.push(Profile {
            address: Address {
                host: "atlas".into(),
                user: "alex".into(),
                port: 22,
                method: Method::Key,
                ..Default::default()
            },
            key: PathBuf::from("sensitive-path"),
            ..Default::default()
        });
        w.trust
            .insert("[atlas]:22".into(), format!("SHA256:{}", "A".repeat(43)));
        w
    }

    #[test]
    fn remote_default_requires_matching_trust_and_separate_consent() {
        let mut w = test_workspace();
        let mut tab = Tab::empty(1, "atlas".into());
        tab.state = State::Live;
        tab.profile = Some(w.hosts[0].clone());
        tab.key = w.trust.values().next().cloned();
        let b = Backup::for_session(&w, Some(&tab));
        assert!(b.destination == Destination::Ssh && b.target.is_some());
        assert!(!b.approved && b.token.is_empty());
        w.trust.clear();
        assert!(Backup::for_session(&w, Some(&tab)).destination == Destination::File);
        assert!(Backup::for_session(&w, None).destination == Destination::File);
    }
    #[test]
    fn snapshot_drops_paths_and_trust() {
        let w = test_workspace();
        let data = Export::capture(&w, &Selection::new(), &mut None)
            .unwrap()
            .encode()
            .unwrap();
        let encoded = std::str::from_utf8(&data).unwrap();
        assert!(!encoded.contains("sensitive-path") && !encoded.contains("SHA256:"));
        let dir = tempfile::tempdir().unwrap();
        let (store, mut fresh) = Store::open(dir.path()).unwrap();
        Snapshot::parse(&data)
            .unwrap()
            .stage(None, false)
            .unwrap()
            .apply(&mut fresh, &store)
            .unwrap();
        assert!(fresh.trust.is_empty());
        assert_ne!(w.hosts[0].id, fresh.hosts[0].id);
    }

    #[test]
    fn file_task_round_trip_preserves_existing_profiles_and_requires_consent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop.hopbackup");
        let code = Secret::new(api::generate_recovery_code().unwrap());
        let task = |data| Task {
            storage: Storage::File(path.clone()),
            token: Secret::default(),
            code: code.clone(),
            revision: 0,
            data,
        };
        let mut source = test_workspace();
        source.settings.font = 19.;
        let export = Export::capture(&source, &Selection::new(), &mut None).unwrap();
        let mut dialog = Backup {
            code: code.clone(),
            ..Default::default()
        };
        assert!(dialog.start(&source, &mut None, true, None).is_err());
        assert!(!dialog.busy());
        assert!(matches!(task(Some(export)).run(), Ok(Outcome::Saved(_))));
        let Ok(Outcome::Loaded(preview)) = task(None).run() else {
            panic!("Expected a verified restore preview");
        };
        let mut target = test_workspace();
        let current = target.hosts[0].id;
        let original_font = target.settings.font;
        dialog.preview = Some(preview);
        assert_eq!(target.hosts.len(), 1);
        assert_eq!(target.settings.font, original_font);
        let (store, _) = Store::open(dir.path()).unwrap();
        assert!(dialog.import(&mut target, &mut None, &store).unwrap());
        assert_eq!(target.hosts.len(), 2);
        assert_eq!(target.hosts[0].id, current);
        assert_eq!(target.settings.font, 19.);
        assert!(target.hosts[1].key.as_os_str().is_empty());
    }

    #[test]
    fn ssh_requires_a_live_tab_even_with_prior_consent() {
        let mut dialog = Backup {
            code: Secret::new(api::generate_recovery_code().unwrap()),
            destination: Destination::Ssh,
            token: Secret::new("test token".into()),
            approved: true,
            target: Some(Target {
                tab: 4,
                label: "alex@atlas:22".into(),
                fingerprint: "old".into(),
            }),
            ..Default::default()
        };
        assert!(
            dialog
                .start(&test_workspace(), &mut None, false, None)
                .is_err()
        );
        assert!(!dialog.busy());
    }

    #[test]
    fn rejects_unrestorable_input_before_creation() {
        let mut w = test_workspace();
        w.settings.font = 29.;
        assert!(Export::capture(&w, &Selection::new(), &mut None).is_err());
        w.settings.font = 14.;
        w.hosts.resize(4097, Profile::default());
        assert!(Export::capture(&w, &Selection::new(), &mut None).is_err());
    }

    #[test]
    fn export_and_import_each_require_an_explicit_choice() {
        let mut w = test_workspace();
        let mut vault = Some(Vault::create("synthetic local vault".into()).unwrap());
        w.header = vault.as_ref().map(|v| v.header().to_vec());
        let p = &mut w.hosts[0];
        p.address.method = Method::Password;
        let hash = format!("SHA256:{}", "A".repeat(43));
        let c =
            Credential::store(&p.address, hash.clone(), "sample password", vault.as_mut()).unwrap();
        let approved = Selection::from([(p.id, c.id)]);
        let stale = Selection::from([(p.id, Uuid::new_v4())]);
        p.credential = Some(c);
        assert!(Export::capture(&w, &stale, &mut vault).is_err());
        let data = Export::capture(&w, &approved, &mut vault)
            .unwrap()
            .encode()
            .unwrap();
        vault.as_mut().unwrap().lock();
        assert!(Export::capture(&w, &approved, &mut vault).is_err());
        // An OS-store credential must not bypass the workspace's locked vault on export.
        let mut system = test_workspace();
        system.header = w.header.clone();
        let p = &mut system.hosts[0];
        p.address.method = Method::Password;
        let c = Credential::store(&p.address, hash.clone(), "example OS entry", None).unwrap();
        let include = Selection::from([(p.id, c.id)]);
        p.credential = Some(c);
        assert!(Export::capture(&system, &include, &mut vault).is_err());
        test_keychain::reset();
        let omitted = Export::capture(&w, &Selection::new(), &mut vault)
            .unwrap()
            .encode()
            .unwrap();
        assert!(
            Snapshot::parse(&omitted).unwrap().profiles[0]
                .secret
                .is_none()
        );
        let dir = tempfile::tempdir().unwrap();
        let (store, mut fresh) = Store::open(dir.path()).unwrap();
        fresh.header = w.header.clone();
        let mut dialog = Backup {
            preview: Some(Snapshot::parse(&data).unwrap()),
            include: true,
            ..Default::default()
        };
        assert!(dialog.import(&mut fresh, &mut vault, &store).is_err());
        assert!(fresh.hosts.is_empty());
        dialog.leave_preview();
        assert!(!dialog.include);
        dialog.preview = Some(Snapshot::parse(&data).unwrap());
        assert!(dialog.import(&mut fresh, &mut vault, &store).unwrap());
        assert!(fresh.hosts[0].credential.is_none());
        // Copy just the encrypted file to an independent workspace. Import
        // into a fresh vault, then close everything and log in after restart.
        let backup = dir.path().join("portable.hopbackup");
        let code = api::generate_recovery_code().unwrap();
        api::save_file(&backup, &code, &data).unwrap();
        let destination = dir.path().join("other");
        let (dest, mut target) = Store::open(&destination).unwrap();
        let phrase = "different synthetic vault";
        let mut other = Some(Vault::create(phrase.into()).unwrap());
        dest.save_vault(&mut target, other.as_ref().unwrap())
            .unwrap();
        dialog.preview = Some(Snapshot::parse(&api::load_file(&backup, &code).unwrap()).unwrap());
        dialog.include = true;
        assert!(dialog.import(&mut target, &mut other, &dest).unwrap());
        drop((dest, target, other));
        let (_, reopened) = Store::open(&destination).unwrap();
        let mut other = Some(Vault::from_header(reopened.header.as_ref().unwrap()).unwrap());
        assert!(reopened.trust.is_empty());
        let restored = &reopened.hosts[0];
        let c = restored.credential.as_ref().unwrap();
        assert_eq!(c.fingerprint, hash);
        assert_ne!(c.id, w.hosts[0].credential.as_ref().unwrap().id);
        assert!(c.read(&restored.address, &mut other).is_err());
        other.as_mut().unwrap().unlock(phrase.into()).unwrap();
        assert_eq!(
            c.read(&restored.address, &mut other).unwrap().as_str(),
            "sample password"
        );
        let text = std::fs::read_to_string(destination.join("workspace.json")).unwrap();
        assert!(!text.contains("sample password") && !text.contains(phrase));
        let mut changed = restored.address.clone();
        changed.user = "different".into();
        assert!(c.read(&changed, &mut other).is_err());
    }

    fn synthetic_passwords() -> Snapshot {
        Snapshot {
            version: 1,
            settings: Settings {
                font: 24.,
                ..Default::default()
            },
            profiles: ["one", "two"]
                .iter()
                .map(|host| Portable {
                    address: Address {
                        host: (*host).into(),
                        user: "guest".into(),
                        port: 22,
                        method: Method::Password,
                        ..Default::default()
                    },
                    secret: Some(Password {
                        expected: format!("SHA256:{}", "A".repeat(43)),
                        value: "fake login".into(),
                    }),
                })
                .collect(),
        }
    }

    #[test]
    fn keychain_rollback_on_partial_staging_discard_and_failed_save() {
        test_keychain::reset();
        test_keychain::fail_after(1);
        let snapshot = synthetic_passwords();
        assert!(snapshot.stage(None, true).is_err());
        assert_eq!(test_keychain::count(), 0);
        test_keychain::reset();
        let staged = snapshot.stage(None, true).unwrap();
        assert_eq!(test_keychain::count(), 2);
        drop(staged);
        assert_eq!(test_keychain::count(), 0);
        let dir = tempfile::tempdir().unwrap();
        let (store, mut w) = Store::open(dir.path()).unwrap();
        std::fs::create_dir(dir.path().join("workspace.json")).unwrap();
        let old_font = w.settings.font;
        assert!(
            snapshot
                .stage(None, true)
                .unwrap()
                .apply(&mut w, &store)
                .is_err()
        );
        assert!(w.hosts.is_empty());
        assert_eq!(w.settings.font, old_font);
        assert_eq!(test_keychain::count(), 0);
        test_keychain::fail_after(1);
        test_keychain::refuse_delete();
        assert!(matches!(snapshot.stage(None, true), Err(CLEANUP_FAILED)));
        test_keychain::reset();
    }

    #[test]
    fn missing_selected_keyring_value_never_produces_a_partial_backup() {
        test_keychain::reset();
        let dir = tempfile::tempdir().unwrap();
        let (store, mut w) = Store::open(dir.path()).unwrap();
        synthetic_passwords()
            .stage(None, true)
            .unwrap()
            .apply(&mut w, &store)
            .unwrap();
        let selected: Selection = w
            .hosts
            .iter()
            .map(|p| (p.id, p.credential.as_ref().unwrap().id))
            .collect();
        let export = Export::capture(&w, &selected, &mut None).unwrap();
        test_keychain::reset();
        assert!(export.encode().is_err());
        assert!(
            Export::capture(&w, &Selection::new(), &mut None)
                .unwrap()
                .encode()
                .is_ok()
        );
    }
}
