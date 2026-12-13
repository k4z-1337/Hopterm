//! Explicit, authenticated migration away from a master password.
//! Only the UI thread can commit. A canceled or stale worker owns its cleanup.
use super::{Action, App, Dialog, cancel, confirm, rule, secret_field, warn};
use crate::{model::*, style::Icon};
use egui::Ui;
use hopterm_vault::Vault;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

const STALE: &str = "Saved logins changed. Reopen Settings and try again.";
const FAILED: &str = "Couldn’t save the workspace. The vault is unchanged.";

struct Row {
    index: usize,
    profile: Profile,
    entry: Credential,
}

struct Staged {
    header: Vec<u8>,
    generation: u64,
    rows: Vec<Row>,
}

fn protected(w: &Workspace) -> impl Iterator<Item = (usize, &Profile)> {
    w.hosts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.credential.as_ref().is_some_and(|c| c.sealed.is_some()))
}

impl Staged {
    fn prepare(
        header: Vec<u8>,
        generation: u64,
        profiles: Vec<(usize, Profile)>,
        pass: String,
        stop: &AtomicBool,
    ) -> Result<Self> {
        let mut staged = Self {
            header,
            generation,
            rows: Vec::new(),
        };
        let mut vault = Vault::from_header(&staged.header).map_err(|_| "Invalid vault header.")?;
        vault
            .unlock(pass)
            .map_err(|_| "Check your current master password.")?;
        let mut vault = Some(vault);
        let write = || -> Result<()> {
            for (index, profile) in profiles {
                if stop.load(Ordering::Relaxed) {
                    return Err("Canceled.");
                }
                let original = profile.credential.as_ref().ok_or(STALE)?;
                let secret = original.read(&profile.address, &mut vault)?;
                let entry = Credential::store(
                    &profile.address,
                    original.fingerprint.clone(),
                    &secret,
                    None,
                )?;
                staged.rows.push(Row {
                    index,
                    profile,
                    entry,
                });
            }
            Ok(())
        };
        if let Err(e) = write() {
            staged.cleanup()?;
            return Err(e);
        }
        Ok(staged)
    }

    fn apply(mut self, store: &Store, w: &mut Workspace) -> Result<()> {
        if w.header.as_deref() != Some(self.header.as_slice())
            || store.generation() != self.generation
            || protected(w).count() != self.rows.len()
            || self.rows.iter().any(|row| {
                !w.hosts.get(row.index).is_some_and(|p| {
                    p.same_route(&row.profile)
                        && p.credential.as_ref().map(|c| c.id)
                            == row.profile.credential.as_ref().map(|c| c.id)
                })
            })
        {
            self.cleanup()?;
            return Err(STALE);
        }
        // One atomic workspace write switches every reference. On failure,
        // restore the old references before deleting the staged OS entries.
        let policy = w.vault_lock();
        let swap = |w: &mut Workspace, rows: &mut Vec<Row>| {
            for row in rows {
                std::mem::swap(
                    w.hosts[row.index].credential.as_mut().unwrap(),
                    &mut row.entry,
                );
            }
        };
        swap(w, &mut self.rows);
        w.header = None;
        w.set_vault_lock(VaultLock::Switch);
        if store.save(w).is_err() {
            swap(w, &mut self.rows);
            w.header = Some(std::mem::take(&mut self.header));
            w.set_vault_lock(policy);
            self.cleanup()?;
            return Err(FAILED);
        }
        self.rows.clear();
        Ok(())
    }

    fn cleanup(&mut self) -> Result<()> {
        let mut result = Ok(());
        for row in self.rows.drain(..) {
            if row.entry.delete(&row.profile.address).is_err() {
                result = Err(CLEANUP_FAILED);
            }
        }
        result
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

#[derive(Default)]
pub(crate) struct NoMaster {
    pass: Secret,
    error: &'static str,
    first_focus: bool,
    worker: Option<mpsc::Receiver<Result<Staged>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for NoMaster {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl NoMaster {
    pub(crate) fn clear(&mut self, interrupted: bool) {
        if interrupted && self.worker.is_some() {
            self.stop.store(true, Ordering::Relaxed);
        }
        self.pass = Secret::default();
    }

    fn start(&mut self, app: &App) -> Result<()> {
        let header = app.work.header.clone().ok_or(STALE)?;
        let generation = app.store.as_ref().ok_or(FAILED)?.generation();
        let profiles = protected(&app.work).map(|(i, p)| (i, p.clone())).collect();
        let mut pass = std::mem::take(&mut self.pass);
        let (tx, rx) = mpsc::channel();
        let stop = self.stop.clone();
        std::thread::Builder::new()
            .name("hopterm-keychain".into())
            .spawn(move || {
                let result = Staged::prepare(
                    header,
                    generation,
                    profiles,
                    std::mem::take(&mut *pass),
                    &stop,
                );
                let _ = tx.send(result);
            })
            .map_err(|_| "Couldn’t start the keychain worker.")?;
        self.worker = Some(rx);
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App) -> Action {
        ui.heading("No master password");
        let count = protected(&app.work).count();
        if count > 0 {
            let noun = if count == 1 { "password" } else { "passwords" };
            ui.label(format!(
                "Move {count} saved {noun} to this device’s system keychain."
            ));
        }
        ui.label("This removes the local master key. Anyone with access to your unlocked OS account may be able to use saved logins. Your OS may still ask for permission.");
        ui.weak("Remote backups and their encryption passwords stay unchanged.");
        rule(ui);
        if let Some(rx) = &self.worker {
            let stopping = self.stop.load(Ordering::Relaxed);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if stopping {
                    "Removing staged entries…"
                } else {
                    "Verifying and moving logins…"
                });
            });
            if !stopping && cancel(ui) {
                self.stop.store(true, Ordering::Relaxed);
                return Action::Stay;
            }
            if !stopping && !ui.input(|i| i.focused) {
                return Action::Stay;
            }
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return Action::Stay,
                Err(_) => Err("Keychain worker stopped. The vault is unchanged."),
            };
            self.worker = None;
            if stopping {
                let cleanup = match result {
                    Ok(mut staged) => staged.cleanup(),
                    Err(CLEANUP_FAILED) => Err(CLEANUP_FAILED),
                    Err(_) => Ok(()),
                };
                if cleanup.is_err() {
                    app.tell(CLEANUP_FAILED);
                }
                return Action::Close;
            }
            match result
                .and_then(|staged| staged.apply(app.store.as_ref().ok_or(FAILED)?, &mut app.work))
            {
                Ok(()) => {
                    app.lock();
                    app.vault = None;
                    // Keep in-flight SSH authentication bound to the credential and
                    // fingerprint captured when it started. Reconnect reads the store.
                    app.tell("Master password removed. Saved logins use the system keychain.");
                    return Action::Show(Dialog::Settings);
                }
                Err(e) => self.error = e,
            }
        }
        let field = secret_field(ui, &mut self.pass, "Current master password", false);
        if !self.first_focus {
            field.request_focus();
            self.first_focus = true;
        }
        if field.changed() {
            self.error = "";
        }
        warn(ui, self.error);
        ui.horizontal_wrapped(|ui| {
            let label = if count == 0 {
                "Remove master key"
            } else {
                "Move to keychain"
            };
            if ui
                .add_enabled_ui(!self.pass.is_empty(), |ui| confirm(ui, label, Icon::Key))
                .inner
                .clicked()
                && let Err(e) = self.start(app)
            {
                self.error = e;
            }
            if cancel(ui) {
                return Action::Show(Dialog::Settings);
            }
            Action::Stay
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_keychain as keys;
    const MASTER: &str = "test-only-passphrase";

    #[test]
    fn verified_keychain_move_preserves_all_logins_and_rolls_back_on_failure() {
        keys::reset();
        let dir = tempfile::tempdir().unwrap();
        let (store, mut w) = Store::open(dir.path()).unwrap();
        let mut vault = Vault::create(MASTER.into()).unwrap();
        let fingerprint = format!("SHA256:{}", "A".repeat(43));
        let mut original_ids = Vec::new();
        for i in 0..3 {
            let mut p = Profile::default();
            p.address.user = "user".into();
            p.address.host = format!("test-{i}.invalid");
            p.address.method = Method::Password;
            p.address.normalize().unwrap();
            let entry = Credential::store(
                &p.address,
                fingerprint.clone(),
                &format!("private-value-{i}"),
                (i < 2).then_some(&mut vault),
            )
            .unwrap();
            original_ids.push(entry.id);
            p.credential = Some(entry);
            w.hosts.push(p);
        }
        w.set_vault_lock(VaultLock::Session);
        store.save_vault(&mut w, &vault).unwrap();
        let header = w.header.clone();
        let stage = |w: &Workspace, pass: &str| {
            Staged::prepare(
                w.header.clone().unwrap(),
                store.generation(),
                protected(w).map(|(i, p)| (i, p.clone())).collect(),
                pass.to_string(),
                &AtomicBool::new(false),
            )
        };
        assert!(stage(&w, "wrong password").is_err());
        assert_eq!(keys::count(), 1);
        keys::fail_after(2);
        assert!(stage(&w, MASTER).is_err());
        assert_eq!(keys::count(), 1);
        assert_eq!(w.header, header);
        keys::fail_after(100);
        let canceled = stage(&w, MASTER).unwrap();
        assert_eq!(keys::count(), 3);
        drop(canceled);
        assert_eq!(keys::count(), 1);
        let outdated = stage(&w, MASTER).unwrap();
        store.save(&w).unwrap();
        assert_eq!(outdated.apply(&store, &mut w), Err(STALE));
        assert_eq!(keys::count(), 1);
        let fail = stage(&w, MASTER).unwrap();
        w.settings.font = 0.;
        assert_eq!(fail.apply(&store, &mut w), Err(FAILED));
        assert_eq!(w.header, header);
        assert_eq!(w.vault_lock(), VaultLock::Session);
        assert_eq!(keys::count(), 1);
        w.settings.font = 14.;
        let late = stage(&w, MASTER).unwrap();
        stage(&w, MASTER).unwrap().apply(&store, &mut w).unwrap();
        assert_eq!(keys::count(), 5);
        keys::refuse_delete();
        assert_eq!(late.apply(&store, &mut w), Err(CLEANUP_FAILED));
        assert!(w.header.is_none());
        drop(store);
        let (_, mut w) = Store::open(dir.path()).unwrap();
        assert!(w.header.is_none());
        assert_eq!(w.vault_lock(), VaultLock::Switch);
        assert_eq!(w.hosts[2].credential.as_ref().unwrap().id, original_ids[2]);
        for (i, p) in w.hosts.drain(..).enumerate() {
            let c = p.credential.unwrap();
            assert!(c.sealed.is_none());
            assert_eq!(c.fingerprint, fingerprint);
            assert_eq!(
                c.read(&p.address, &mut None).unwrap().as_str(),
                format!("private-value-{i}")
            );
        }
        let json = std::fs::read_to_string(dir.path().join("workspace.json")).unwrap();
        assert!(!json.contains("private-value-") && !json.contains(MASTER));
        keys::reset();
    }
}
