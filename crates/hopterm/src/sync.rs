//! Automatic, one-way disaster recovery. A new installation must explicitly
//! adopt the server snapshot before it may become the next writer.
mod account;
mod view;
use crate::{
    backup::{Export, Import, Selection, Snapshot},
    model::*,
};
use account::{Account, Backend};
use hopterm_vault::Vault;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use uuid::Uuid;
pub use view::{Setup, View};

const SYNC_FILE: &str = "database-sync.json";
const SAVE_ERROR: &str = "Cannot save sync state. Check workspace permissions and free space.";
const LOCKED: &str = "Unlock your master key to sync saved passwords.";
const MISSING: &str =
    "The saved sync configuration is unreadable. Disconnect and reconnect to review the database.";
const NO_HOSTS: &str =
    "No profiles remain. Check your saved hosts before confirming an empty list.";
const CONFLICT: &str = hopterm_backup::direct::CONFLICT;

struct Remote {
    revision: u64,
    snapshot: Snapshot,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    key: Option<Uuid>,
    label: String,
    include: bool,
    revision: u64,
    stamp: Option<[u8; 32]>,
    count: usize,
}
impl Link {
    fn save(&self, path: &Path) -> Result<()> {
        if self.key.is_none() {
            return Ok(());
        }
        let data = serde_json::to_vec(self).map_err(|_| SAVE_ERROR)?;
        let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(SAVE_ERROR)?)
            .map_err(|_| SAVE_ERROR)?;
        file.write_all(&data)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| SAVE_ERROR)?;
        file.persist(path).map_err(|_| SAVE_ERROR)?;
        Ok(())
    }
    fn account(&self, session: Option<Account>) -> Result<Account> {
        let login = match self.key {
            Some(id) => account::recall(id)?,
            None => session.ok_or(MISSING)?,
        };
        if login.label() != self.label || login.include != self.include {
            return Err(MISSING);
        }
        Ok(login)
    }
}

// Password replacements always allocate a new credential ID. Changes to host
// trust, the vault's wrapping key and local key paths don't change the export.
fn stamp(work: &Workspace, include: bool) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update([u8::from(include)]);
    hash.update(serde_json::to_vec(&work.settings).expect("settings"));
    for p in &work.hosts {
        hash.update(p.id.as_bytes());
        hash.update(serde_json::to_vec(&p.address).expect("address"));
        if include && let Some(c) = &p.credential {
            hash.update(c.id.as_bytes());
        }
    }
    hash.finalize().into()
}
fn capture(work: &Workspace, vault: &mut Option<Vault>, include: bool) -> Result<Export> {
    let mut selected = Selection::new();
    if include {
        for p in &work.hosts {
            if let Some(c) = &p.credential {
                selected.insert(p.id, c.id);
            }
        }
        if !selected.is_empty()
            && work.header.is_some()
            && !vault.as_mut().is_some_and(Vault::is_unlocked)
        {
            return Err(LOCKED);
        }
    }
    Export::capture(work, &selected, vault)
}
fn worker<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<Receiver<Result<T>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("hopterm-sync".into())
        .spawn(move || {
            let _ = tx.send(job());
        })
        .map_err(|_| "Cannot start the database sync worker.")?;
    Ok(rx)
}
fn ready<T>(rx: &Receiver<Result<T>>) -> Option<Result<T>> {
    match rx.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("Sync worker stopped.")),
    }
}

#[derive(Default)]
pub struct Controller {
    path: PathBuf,
    link: Option<Link>,
    session: Option<Account>,
    generation: Option<u64>,
    due: Option<Instant>,
    pending: Option<Receiver<Result<Link>>>,
    error: Option<&'static str>,
    confirmed_empty: bool,
}
impl Controller {
    pub fn open(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self::default();
        };
        let mut state = Self {
            path: dir.join(SYNC_FILE),
            ..Self::default()
        };
        match fs::symlink_metadata(&state.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return state,
            Ok(meta) if meta.is_file() && meta.len() <= 8192 => {
                if let Ok(data) = fs::read(&state.path)
                    && let Ok(link) = serde_json::from_slice::<Link>(&data)
                    && link.key.is_some()
                {
                    state.link = Some(link);
                    if !dir.join("workspace.json").is_file() {
                        state.error = Some(MISSING);
                    }
                    return state;
                }
            }
            _ => {}
        }
        state.error = Some(MISSING);
        state
    }
    pub fn status(&self) -> &'static str {
        match self.error {
            Some(LOCKED) => "Locked",
            Some(CONFLICT | NO_HOSTS | MISSING) => "Review",
            Some(_) => "Retry",
            None if self.pending.is_some() => "Syncing",
            None if self.due.is_some() => "Pending",
            None if self.link.is_some() => "Synced",
            None => "Off",
        }
    }
    pub fn pending(&self) -> bool {
        self.due.is_some() || self.pending.is_some() || self.error.is_some()
    }
    fn forget(&mut self, w: &mut Workspace, store: &Store) -> Result<()> {
        if self.pending.is_some() {
            return Err("Wait for the current sync to finish.");
        }
        // The link file may be corrupt, missing or copied from another
        // workspace. Only retire the login owned by this workspace.
        if let Some(id) = w.sync_binding {
            account::forget(id)?;
            w.sync_binding = None;
            if store.save(w).is_err() {
                w.sync_binding = Some(id);
                self.fail(MISSING);
                return Err(SAVE_ERROR);
            }
        }
        if let Err(e) = fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.fail(MISSING);
            return Err(SAVE_ERROR);
        }
        *self = Self {
            path: self.path.clone(),
            ..Self::default()
        };
        Ok(())
    }
    fn schedule(&mut self, delay: Duration) {
        self.due = Some(Instant::now() + delay);
        self.error = None;
    }
    fn fail(&mut self, message: &'static str) {
        self.error = Some(message);
        self.due = match message {
            CONFLICT | MISSING | NO_HOSTS => None,
            LOCKED => Some(Instant::now() + Duration::from_secs(1)),
            _ => Some(Instant::now() + Duration::from_secs(30)),
        };
    }
    fn begin(&mut self, w: &Workspace, v: &mut Option<Vault>) -> Result<()> {
        let mut link = self.link.clone().ok_or(MISSING)?;
        if w.hosts.is_empty() && link.count != 0 && !self.confirmed_empty {
            return Err(NO_HOSTS);
        }
        let data = capture(w, v, link.include)?;
        link.count = w.hosts.len();
        link.stamp = Some(stamp(w, link.include));
        let session = self.session.clone();
        // A crash or a lost acknowledgement can leave a committed write on
        // the server. Never mistake a reverted local edit for a verified match.
        let before = self.link.as_mut().ok_or(MISSING)?;
        before.stamp = None;
        before.save(&self.path)?;
        self.pending = Some(worker(move || {
            let account = link.account(session)?;
            link.revision = account.push(link.revision, data)?;
            Ok(link)
        })?);
        self.confirmed_empty = false;
        self.error = None;
        Ok(())
    }
    pub fn poll(&mut self, store: &Store, w: &Workspace, v: &mut Option<Vault>) {
        if self.error == Some(MISSING) {
            return;
        }
        if self.link.as_ref().and_then(|l| l.key) != w.sync_binding {
            self.fail(MISSING);
            return;
        }
        if self.link.is_none() {
            return;
        }
        if let Some(rx) = &self.pending {
            let Some(result) = ready(rx) else {
                return;
            };
            self.pending = None;
            match result {
                Ok(link) => match link.save(&self.path) {
                    Ok(()) => {
                        self.link = Some(link);
                        self.error = None;
                    }
                    Err(e) => self.fail(e),
                },
                Err(e) => self.fail(e),
            }
        }
        if self.error == Some(CONFLICT) {
            return;
        }
        if self.generation != Some(store.generation()) {
            self.generation = Some(store.generation());
            let link = self.link.as_ref().unwrap();
            if link.stamp != Some(stamp(w, link.include)) {
                self.confirmed_empty = false;
                self.schedule(Duration::from_millis(900));
            } else if self.error != Some(SAVE_ERROR) {
                self.error = None;
                self.due = None;
            }
        }
        if self.due.is_some_and(|at| at <= Instant::now()) {
            self.due = None;
            if let Err(e) = self.begin(w, v) {
                self.fail(e);
            }
        }
    }
}

// A cancelled setup owns all staged writes until both the import and the
// local link are durable. Dropping a receiver cleans up unused keychain entries.
struct Prepared {
    key: Option<Uuid>,
    imported: Option<Import>,
}
impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(id) = self.key.take() {
            let _ = account::forget(id);
        }
    }
}
impl Prepared {
    fn attach(
        mut self,
        controller: &mut Controller,
        login: &Account,
        revision: u64,
        work: &mut Workspace,
        store: &Store,
    ) -> Result<()> {
        if controller.link.is_some() || controller.error.is_some() {
            return Err("Disconnect the current database first.");
        }
        let restoring = self.imported.is_some();
        let previous = std::mem::replace(&mut work.sync_binding, self.key);
        let saved = if let Some(import) = self.imported.take() {
            import.apply(work, store)
        } else {
            store.save(work).map_err(|_| SAVE_ERROR)
        };
        if let Err(error) = saved {
            work.sync_binding = previous;
            return Err(error);
        }
        let link = Link {
            key: self.key,
            label: login.label(),
            include: login.include,
            revision,
            stamp: restoring.then(|| stamp(work, login.include)),
            count: work.hosts.len(),
        };
        link.save(&controller.path).map_err(|_| {
            if restoring {
                "Restored locally. Could not enable sync. Check the workspace directory."
            } else {
                SAVE_ERROR
            }
        })?;
        if self.key.take().is_none() {
            controller.session = Some(login.clone());
        }
        controller.link = Some(link);
        controller.generation = Some(store.generation());
        if !restoring {
            controller.schedule(Duration::ZERO);
        }
        Ok(())
    }
}
