use crate::model::{Profile, Secret, decode};
use crate::uploads::{Journal, Receipt};
use hopterm_ssh::{self as ssh, Command, Entry, Event, Metrics};
use hopterm_terminal::{LocalShell, Terminal, TerminalEvent};
use hopterm_transfers::{Connection, Explorer};
use std::{collections::VecDeque, path::PathBuf, sync::mpsc::TryRecvError, time::Instant};
use uuid::Uuid;

#[cfg(test)]
mod file_events;

#[derive(PartialEq, Clone, Copy)]
pub enum State {
    Connecting,
    Verify,
    Live,
    Closed,
}
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Remember {
    #[default]
    Never,
    System,
    Vault,
}
pub struct PendingPassword {
    pub value: Secret,
    pub save: Remember,
    pub previous: Option<Uuid>,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Listing {
    Home,
    Refresh,
    Browse,
    Follow,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Direction {
    Upload,
    Download,
    Stage,
    Relay,
}
pub struct ServerDestination {
    pub tab: u64,
    pub title: String,
    pub path: String,
}
pub struct Job {
    pub id: u64,
    pub token: Option<Uuid>,
    pub recovery_requested: bool,
    pub cancelling: bool,
    pub checking_partial: bool,
    pub recovery_warning: Option<&'static str>,
    pub direction: Direction,
    pub destination: Option<ServerDestination>,
    pub remote: String,
    pub local: PathBuf,
    pub bytes: u64,
    /// File size when known: local uploads, listed downloads, resumes and server copies.
    pub total: Option<u64>,
    pub rate: crate::transfer_view::Rate,
    pub done: bool,
    pub error: Option<String>,
}
impl Job {
    pub fn name(&self) -> &str {
        self.remote.rsplit('/').next().unwrap_or("")
    }
}
#[derive(Default)]
pub struct Files {
    pub explorer: Option<Explorer>,
    pub entries: Vec<Entry>,
    pub listing_revision: u64,
    pub path: String,
    pub edit: String,
    pub search: String,
    pub selected: Option<String>,
    pub selection: std::collections::BTreeSet<String>,
    pub anchor: Option<String>,
    pub listing: Option<Listing>,
    queued: Option<(Listing, String)>,
    cwd: Option<String>,
    seq: u64,
    pub error: Option<String>,
    pub jobs: Vec<Job>,
    pub refresh_targets: Vec<u64>,
    /// Finished uploads that met an existing file and wait for Replace or Skip.
    pub conflicts: Vec<u64>,
    next_job: u64,
    pub temp: Option<tempfile::TempDir>,
    pub dragging: Option<u64>,
    pub staged: Option<(u64, Instant)>,
    pub clipboard: Option<u64>,
    pub hidden: bool,
    pub options: bool,
}
impl Files {
    pub fn recover(&mut self, old: &mut Self) {
        self.jobs = std::mem::take(&mut old.jobs);
        self.next_job = old.next_job;
        self.temp = old.temp.take();
        self.hidden = old.hidden;
    }
    pub fn following(&self) -> bool {
        self.explorer
            .as_ref()
            .is_none_or(Explorer::follows_terminal)
    }
    pub fn invalidate(&mut self) {
        self.dragging = None;
        self.clipboard = None;
        if let Some(x) = &mut self.explorer {
            x.cancel_pending()
        }
    }
    pub fn count(&self) -> usize {
        self.jobs.iter().filter(|j| !j.done).count()
    }
    // Recovery is for actual explorer downloads, never clipboard/drag
    // staging, links, folder trees, or servers that omit source times.
    pub fn download_source(&self, remote: &str) -> Option<(u64, u64)> {
        let name = remote.rsplit_once('/')?.1;
        if self.child(name) != remote {
            return None;
        }
        let entry = self
            .entries
            .iter()
            .find(|e| e.name == name && !e.is_dir && !e.is_link)?;
        Some((entry.size, entry.modified?))
    }
    /// Size of a regular file in the current listing, for progress.
    pub fn listed_size(&self, remote: &str) -> Option<u64> {
        let name = remote.rsplit_once('/')?.1;
        (self.child(name) == remote)
            .then(|| self.entries.iter().find(|e| e.name == name && !e.is_dir))?
            .map(|e| e.size)
    }
    pub fn child(&self, name: &str) -> String {
        format!("{}/{}", self.path.trim_end_matches('/'), name)
    }
}

pub struct Tab {
    pub id: u64,
    pub journal: Option<Journal>,
    pub recover_uploads: bool,
    pub recover_downloads: bool,
    pub show_recovery: bool,
    pub name: String,
    pub profile: Option<Profile>,
    pub files_only: bool,
    pub terminal: Terminal,
    pub state: State,
    pub key: Option<String>,
    pub pinned_at_connect: bool,
    pub challenge: Option<(String, String)>,
    pub sign_in: Option<ssh::AuthRequest>,
    pub pending: Option<PendingPassword>,
    pub connected_now: bool,
    pub error: Option<String>,
    pub files: Files,
    pub samples: VecDeque<Metrics>,
    pub resources: crate::metrics::Selection,
    pub seen: Option<Instant>,
    /// User preference for this tab, independent of which pane owns the strip.
    pub monitor: bool,
    pub monitor_started: Option<Instant>,
    pub start_folder: Option<PathBuf>,
    pub program: Option<crate::clients::Program>,
    pub shell_id: Option<Uuid>,
    pub restore_folder: Option<String>,
    pub tunnels: crate::tunnels::Tunnels,
    local: Option<LocalShell>,
    local_input: VecDeque<Vec<u8>>,
    wake_registered: bool,
    remote: Option<ssh::Session>,
}
impl Drop for Tab {
    fn drop(&mut self) {
        self.send(Command::Close);
    }
}
impl Tab {
    pub(super) fn empty(id: u64, name: String) -> Self {
        Self {
            id,
            journal: None,
            recover_uploads: false,
            recover_downloads: false,
            show_recovery: false,
            name,
            profile: None,
            files_only: false,
            terminal: Terminal::new(100, 32),
            state: State::Connecting,
            key: None,
            pinned_at_connect: false,
            challenge: None,
            sign_in: None,
            pending: None,
            connected_now: false,
            error: None,
            files: Files::default(),
            samples: VecDeque::new(),
            resources: Default::default(),
            seen: None,
            monitor: false,
            monitor_started: None,
            start_folder: None,
            program: None,
            shell_id: None,
            restore_folder: None,
            tunnels: Default::default(),
            local: None,
            local_input: VecDeque::new(),
            wake_registered: false,
            remote: None,
        }
    }
    pub fn local(id: u64, ctx: &egui::Context, folder: Option<PathBuf>) -> Self {
        let mut t = Self::empty(id, "Local".into());
        let shell = if let Some(path) = folder.as_deref() {
            t.name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .replace(char::is_control, " ");
            LocalShell::spawn_in(100, 32, path)
        } else {
            LocalShell::spawn(100, 32)
        };
        t.start_folder = folder;
        t.start_local(ctx, shell)
    }
    pub fn client(id: u64, ctx: &egui::Context, program: crate::clients::Program) -> Self {
        let mut t = Self::empty(id, program.name.clone());
        let shell = LocalShell::program(100, 32, &program.path, &program.args);
        t.program = Some(program);
        t.start_local(ctx, shell)
    }
    fn start_local(mut self, ctx: &egui::Context, shell: std::io::Result<LocalShell>) -> Self {
        let t = &mut self;
        match shell {
            Ok(mut sh) => {
                sh.set_repaint_context(ctx.clone());
                t.state = State::Live;
                t.local = Some(sh);
            }
            Err(e) => {
                t.state = State::Closed;
                t.error = Some(format!("Shell unavailable · {e}"))
            }
        }
        self
    }
    pub fn ssh(
        id: u64,
        profile: Profile,
        key: Option<String>,
        auth: ssh::Auth,
        pending: Option<PendingPassword>,
        shell: Option<ssh::PersistentShell>,
    ) -> Self {
        Self::ssh_via(id, profile, key, auth, pending, shell, (None, false))
    }
    pub fn gateway(&self, work: &crate::model::Workspace) -> Option<ssh::Gateway> {
        if !self.trusted(work) {
            return None;
        }
        self.remote.as_ref()?.gateway()
    }
    pub fn ssh_via(
        id: u64,
        profile: Profile,
        key: Option<String>,
        auth: ssh::Auth,
        pending: Option<PendingPassword>,
        shell: Option<ssh::PersistentShell>,
        route: (Option<ssh::Gateway>, bool),
    ) -> Self {
        let (gateway, files_only) = route;
        let a = &profile.address;
        let mut t = Self::empty(id, a.name.clone());
        if gateway.is_some() != a.via.is_some() {
            t.state = State::Closed;
            t.error = Some("Reconnect the saved jump host first.".into());
            t.profile = Some(profile);
            return t;
        }
        t.files_only = files_only;
        t.monitor = !files_only && a.monitor;
        if files_only {
            t.name = format!("SFTP · {}", a.name);
        }
        let config = ssh::Config {
            host: a.host.clone(),
            port: a.port,
            user: a.user.clone(),
            auth,
            known_fingerprint: key.clone(),
            cols: 100,
            rows: 32,
            // A background connection must never start a probe. The desktop
            // requests one once the shell is live and owns the resource strip.
            monitor: false,
            shell_integration: a.bash,
        };
        if let Some(ssh::PersistentShell::Create(token) | ssh::PersistentShell::Attach(token)) =
            shell
        {
            t.shell_id = Some(token);
        }
        t.remote = Some(if files_only {
            ssh::connect_files(config, gateway)
        } else {
            match (gateway, shell) {
                (Some(hop), mode) => ssh::connect_via(config, mode, hop),
                (None, None) => ssh::connect(config),
                (None, Some(mode)) => ssh::connect_persistent(config, mode),
            }
        });
        t.profile = Some(profile);
        t.pinned_at_connect = key.is_some();
        t.key = key;
        t.pending = pending;
        t
    }
    pub fn send(&self, cmd: Command) {
        if let Some(r) = &self.remote {
            let _ = r.tx.send(cmd);
        }
    }
    pub fn key_exchange(&self) -> Option<ssh::KeyExchange> {
        self.remote.as_ref().and_then(ssh::Session::key_exchange)
    }
    pub fn windows_server(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(ssh::Session::windows_server)
    }
    pub fn supports_monitor(&self) -> bool {
        !self.files_only
            && self.profile.is_some()
            && self.state == State::Live
            && !self.windows_server()
    }
    pub fn title(&self) -> String {
        if let Some(p) = &self.program {
            return if p.args.is_empty() {
                p.name.clone()
            } else {
                format!("{} · {}", p.name, p.args.join(" "))
            };
        }
        if let Some(dir) = &self.start_folder {
            return format!("Local · {}", dir.display());
        }
        self.profile
            .as_ref()
            .map_or_else(|| "Local shell".into(), |p| p.address.target())
    }
    pub fn list(&mut self, kind: Listing, path: String) {
        if self.state != State::Live || self.remote.is_none() {
            return;
        }
        if self.files.listing.is_some() {
            if kind != Listing::Refresh || self.files.queued.is_none() {
                self.files.queued = Some((kind, path))
            }
            return;
        }
        self.files.listing = Some(kind);
        self.send(Command::List(path));
    }
    pub fn pinned_folder(&self) -> Option<String> {
        self.restore_folder.clone().or_else(|| {
            (!self.files.following() && !self.files.path.is_empty())
                .then(|| self.files.path.clone())
        })
    }
    pub fn refresh(&mut self) {
        if self.files.path.is_empty() {
            self.list(Listing::Home, ".".into())
        } else {
            self.list(Listing::Refresh, self.files.path.clone())
        }
    }
    pub fn toggle_follow(&mut self, follow: bool) {
        if let Some(x) = &mut self.files.explorer {
            x.set_follow(follow);
            if follow {
                let path = self.files.cwd.clone().unwrap_or_else(|| ".".into());
                self.list(Listing::Follow, path)
            }
        }
    }
    fn directory(&mut self, path: String, entries: Vec<Entry>) {
        let Some(request) = self.files.listing.take() else {
            return;
        };
        let (Some(p), Some(hash)) = (
            &self.profile,
            self.key.as_ref().and_then(|s| decode(s).ok()),
        ) else {
            return;
        };
        let f = &mut self.files;
        let conn = Connection {
            session_id: self.id,
            generation: 1,
            account: p.address.user.clone(),
            host: p.address.host.clone(),
            port: p.address.port,
            host_key_sha256: hash,
        };
        if f.explorer.is_none() {
            f.explorer = Explorer::new(conn.clone(), &path).ok()
        }
        let Some(x) = &mut f.explorer else {
            f.error = Some("Unsupported SFTP directory".into());
            return;
        };
        if self.files_only {
            x.set_follow(false);
        }
        self.restore_folder = None;
        let valid = match request {
            Listing::Follow => {
                if !x.follows_terminal() {
                    return;
                }
                f.seq += 1;
                x.verified_cwd(&conn, f.seq, &path)
            }
            Listing::Browse => x.browse(&path).is_ok(),
            Listing::Home | Listing::Refresh => x.destination().directory == path,
        };
        if !valid {
            f.error = Some("Folder changed during navigation. Refresh to try again.".into());
            return;
        }
        if f.path != path {
            f.selection.clear();
            f.anchor = None;
            f.selected = None;
            f.search.clear();
        }
        f.staged = None;
        f.path = path.clone();
        f.edit = path;
        f.entries = entries;
        f.listing_revision = f.listing_revision.wrapping_add(1);
        f.error = None;
    }
    pub fn transfer(&mut self, direction: Direction, local: PathBuf, remote: String) -> u64 {
        let track = match direction {
            Direction::Upload => self.recover_uploads,
            Direction::Download => {
                self.recover_downloads && self.files.download_source(&remote).is_some()
            }
            Direction::Stage | Direction::Relay => false,
        };
        self.queue(direction, local, remote, None, track, false)
    }
    /// Upload one dropped or pasted item. An interrupted upload of the same
    /// unchanged file to the same place picks up where it stopped. `idle`
    /// holds recovery tokens that no tab is running right now.
    pub fn upload(
        &mut self,
        local: PathBuf,
        remote: String,
        replace: bool,
        idle: &std::collections::HashSet<Uuid>,
    ) -> u64 {
        if self.recover_uploads
            && let Some(journal) = self.journal.clone()
            && let Some(old) = journal.all().into_iter().find(|item| {
                idle.contains(&item.token)
                    && item.direction() == Direction::Upload
                    && item.remote == remote
                    && self.profile.as_ref().is_some_and(|p| item.matches(p))
                    && self.key.as_ref() == Some(&item.fingerprint)
            })
        {
            if old.local == local && old.available(self) && old.unchanged() {
                return self.queue(
                    Direction::Upload,
                    local,
                    remote,
                    Some((old, false)),
                    true,
                    replace,
                );
            }
            // A different or edited source starts over. Keep the stale record
            // only if it cannot be cleared, so the new upload reports why.
            let _ = journal.forget(old.token);
        }
        let track = self.recover_uploads;
        self.queue(Direction::Upload, local, remote, None, track, replace)
    }
    pub fn trusted(&self, work: &crate::model::Workspace) -> bool {
        let (Some(p), Some(key)) = (&self.profile, &self.key) else {
            return false;
        };
        self.state == State::Live && work.trust.get(&p.address.endpoint()) == Some(key)
    }
    pub fn retry(&mut self, id: u64) {
        let Some(j) = self.files.jobs.iter().find(|j| {
            j.id == id
                && j.done
                && j.error.is_some()
                && j.token.is_none()
                && j.direction != Direction::Relay
        }) else {
            return;
        };
        self.queue(
            j.direction,
            j.local.clone(),
            j.remote.clone(),
            None,
            j.recovery_requested,
            false,
        );
    }
    pub fn resume(&mut self, item: Receipt, verify_remote: bool) {
        self.queue(
            item.direction(),
            item.local.clone(),
            item.remote.clone(),
            Some((item, verify_remote)),
            true,
            false,
        );
    }
    fn queue(
        &mut self,
        direction: Direction,
        local: PathBuf,
        remote: String,
        resume: Option<(Receipt, bool)>,
        track: bool,
        replace: bool,
    ) -> u64 {
        let checking_partial = resume.is_some();
        let (mut receipt, verify_remote) = match resume {
            Some((record, verify)) => (Some(record), verify),
            None => (None, false),
        };
        let mut failure = None;
        if track && !checking_partial {
            match self
                .journal
                .as_ref()
                .ok_or("Recovery unavailable. Check pending-uploads.json.")
                .and_then(|journal| journal.begin(self, direction, &local, &remote))
            {
                Ok(record) => receipt = record,
                Err(msg) => failure = Some(msg.to_owned()),
            }
        }
        let total = match (&receipt, direction) {
            (Some(item), _) => Some(item.total),
            (None, Direction::Upload) => std::fs::metadata(&local)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len()),
            (None, _) => self.files.listed_size(&remote),
        };
        let f = &mut self.files;
        f.next_job += 1;
        let id = f.next_job;
        f.jobs.push(Job {
            id,
            token: receipt.as_ref().map(|item| item.token),
            recovery_requested: track,
            cancelling: false,
            checking_partial,
            recovery_warning: None,
            direction,
            destination: None,
            remote: remote.clone(),
            local: local.clone(),
            bytes: 0,
            total,
            rate: Default::default(),
            done: failure.is_some(),
            error: failure.clone(),
        });
        if failure.is_some() {
            f.error = failure;
            return id;
        }
        self.send(if let Some(item) = receipt {
            item.command(id, checking_partial, verify_remote, replace)
        } else if direction == Direction::Upload {
            Command::Upload {
                id,
                local,
                remote,
                replace,
            }
        } else {
            Command::Download { id, remote, local }
        });
        id
    }
    pub fn checkpoint(&self) {
        if let Some(journal) = &self.journal {
            for job in &self.files.jobs {
                if !job.done
                    && job.direction == Direction::Upload
                    && !job.checking_partial
                    && let Some(token) = job.token
                {
                    let _ = journal.progress(token, job.bytes, true);
                }
            }
        }
    }
    pub fn handle(&mut self, event: TerminalEvent) {
        if self.files_only || self.state != State::Live {
            return;
        }
        match event {
            TerminalEvent::Input(bytes) => {
                if self.local.is_some() {
                    if self.local_input.len() >= 256 {
                        self.error =
                            Some("Shell input backlog full. Check your last command.".into());
                    } else {
                        self.local_input.push_back(bytes);
                        self.flush_input();
                    }
                } else {
                    self.send(Command::Input(bytes));
                }
            }
            TerminalEvent::Resize { cols, rows } => {
                if let Some(sh) = &mut self.local {
                    let _ = sh.resize(cols, rows);
                } else {
                    self.send(Command::Resize {
                        cols: cols.into(),
                        rows: rows.into(),
                    });
                }
            }
            TerminalEvent::Cwd { host, path } => {
                let Some(p) = self.profile.as_ref() else {
                    return;
                };
                if !host.is_empty() && !host.eq_ignore_ascii_case(&p.address.host) {
                    return;
                }
                if self.files.cwd.as_deref() != Some(&path) || self.files.error.is_some() {
                    self.files.cwd = Some(path.clone());
                    if self.restore_folder.is_none() && self.files.following() {
                        self.list(Listing::Follow, path)
                    }
                }
            }
        }
    }
    fn close(&mut self) {
        self.checkpoint();
        self.state = State::Closed;
        self.tunnels = Default::default();
        if self.pending.is_some()
            && self
                .remote
                .as_ref()
                .is_some_and(ssh::Session::authenticated)
        {
            self.connected_now = true;
        } else {
            self.pending = None;
        }
        self.challenge = None;
        self.sign_in = None;
        self.files.invalidate();
        for j in self.files.jobs.iter_mut().filter(|j| !j.done) {
            j.done = true;
            j.error = Some("Connection closed".into());
        }
        self.files.listing = None;
        self.remote = None;
        self.local = None;
    }
    fn event(&mut self, event: Event) {
        match event {
            Event::Data(bytes) => self.terminal.feed(&bytes),
            Event::HostKey {
                fingerprint,
                algorithm,
            } => {
                self.challenge = Some((algorithm, fingerprint));
                self.state = State::Verify;
            }
            Event::Authentication(request) => self.sign_in = Some(request),
            Event::Connected => {
                self.state = State::Live;
                self.connected_now = true;
                if let Some(folder) = self.restore_folder.clone() {
                    self.list(Listing::Browse, folder);
                } else {
                    self.refresh();
                }
            }
            Event::PersistentDirectory(path) => self.handle(TerminalEvent::Cwd {
                host: String::new(),
                path,
            }),
            Event::Directory { path, entries } => self.directory(path, entries),
            Event::ListFailed(reason) => {
                self.restore_folder = None;
                self.files.error = Some(reason);
                self.files.listing = None;
            }
            Event::Tunnel { id, state } => self.tunnels.event(id, state),
            Event::Metrics(m) => self.record_metrics(m),
            Event::DownloadCheckpoint { id, bytes, digest } => {
                if let Some(job) = self
                    .files
                    .jobs
                    .iter_mut()
                    .find(|j| j.id == id && j.direction == Direction::Download && !j.done)
                    && let (Some(token), Some(journal)) = (job.token, &self.journal)
                {
                    job.recovery_warning = journal.download_checkpoint(token, bytes, digest).err();
                }
            }
            Event::Transfer {
                id,
                bytes,
                done,
                error,
            } => {
                if let Some(j) = self.files.jobs.iter_mut().find(|j| j.id == id) {
                    let first_ack = j.bytes == 0 && bytes != 0;
                    if bytes != 0 {
                        j.checking_partial = false;
                    }
                    j.bytes = bytes;
                    j.rate.update(bytes, std::time::Instant::now());
                    j.done = done || error.is_some();
                    j.error = error;
                    // Replace and Skip both start from a fresh record, so an
                    // existing name never leaves an "interrupted" upload behind.
                    let exists = j.direction == Direction::Upload
                        && j.error.as_deref() == Some(ssh::FILE_EXISTS);
                    if exists {
                        self.files.conflicts.push(id);
                    }
                    if let (Some(token), Some(journal)) = (j.token, &self.journal) {
                        let removed = exists
                            || matches!(
                                (j.direction, j.error.as_deref()),
                                (Direction::Upload, Some(ssh::PARTIAL_REMOVED))
                                    | (Direction::Download, Some(ssh::DOWNLOAD_REMOVED))
                            );
                        if j.done && (j.error.is_none() || removed) {
                            j.recovery_warning = journal.forget(token).err().map(|_| {
                                "Recovery record could not be cleared. Inspect the destination before forgetting the entry."
                            });
                        } else if j.direction == Direction::Upload && !j.checking_partial {
                            // A refusal during verification isn't a zero-byte upload.
                            match journal.progress(token, j.bytes, j.done || first_ack) {
                                Ok(true) => j.recovery_warning = None,
                                Ok(false) => {} // A coalesced update hasn't reached disk.
                                Err(reason) => j.recovery_warning = Some(reason),
                            }
                        }
                    }
                    if j.done
                        && j.error.is_none()
                        && let Some(to) = &j.destination
                    {
                        self.files.refresh_targets.push(to.tab);
                    }
                    if j.done && j.direction == Direction::Upload {
                        self.refresh()
                    }
                }
            }
            Event::Error(reason) => self.error = Some(reason),
            Event::Changed(outcome) => match outcome {
                Ok(()) => self.refresh(),
                Err(e) => self.files.error = Some(e),
            },
            Event::Closed => self.close(),
        }
        if self.files.listing.is_none()
            && let Some((k, path)) = self.files.queued.take()
        {
            if k == Listing::Refresh {
                self.refresh()
            } else if k != Listing::Follow || self.files.following() {
                self.list(k, path)
            }
        }
    }
    /// Enqueue one explicitly reviewed block. Unlike ordinary keystrokes a
    /// macro must not wait behind a backlog of earlier terminal input.
    pub(super) fn macro_ready(&self) -> bool {
        !self.files_only
            && self.state == State::Live
            && self.error.is_none()
            && self.local_input.is_empty()
            && (self.remote.is_some() || self.local.is_some())
    }
    pub(super) fn enqueue_macro(&mut self, bytes: &[u8]) -> bool {
        if !self.macro_ready() {
            return false;
        }
        if let Some(sh) = &mut self.local {
            return sh.write(bytes).is_ok();
        }
        self.remote
            .as_ref()
            .is_some_and(|ssh| ssh.tx.send(Command::Input(bytes.to_owned())).is_ok())
    }
    fn flush_input(&mut self) {
        let Some(sh) = &mut self.local else { return };
        while let Some(bytes) = self.local_input.front() {
            match sh.write(bytes) {
                Ok(()) => {
                    self.local_input.pop_front();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.error = Some("Local shell input failed".into());
                    self.local_input.clear();
                    break;
                }
            }
        }
    }
    pub fn poll(&mut self, ctx: &egui::Context) {
        if !self.wake_registered
            && let Some(ssh) = &self.remote
        {
            let ctx = ctx.clone();
            ssh.set_waker(move || ctx.request_repaint());
            self.wake_registered = true;
        }
        if !self.local_input.is_empty() {
            self.flush_input();
            ctx.request_repaint_after(std::time::Duration::from_millis(12));
        }
        for i in 0..96 {
            if let Some(sh) = &mut self.local {
                if let Some(bytes) = sh.try_read() {
                    self.terminal.feed(&bytes);
                } else {
                    if sh.is_exited() {
                        self.close()
                    }
                    break;
                }
            } else if let Some(ssh) = &self.remote {
                match ssh.rx.try_recv() {
                    Ok(msg) => self.event(msg),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.close();
                        break;
                    }
                }
            } else {
                break;
            }
            if i == 95 {
                ctx.request_repaint()
            }
        }
        // Save only after successful authentication, even while a slow server
        // is still deciding whether to allow the requested channel.
        if self.pending.is_some()
            && self
                .remote
                .as_ref()
                .is_some_and(ssh::Session::authenticated)
        {
            self.connected_now = true;
        }
        for e in self.terminal.drain_events() {
            self.handle(e)
        }
    }
}

impl crate::App {
    pub fn queue_relay(
        &mut self,
        source_id: u64,
        destination_id: u64,
        paths: Vec<(String, String, u64, Option<u64>)>,
    ) -> crate::model::Result<()> {
        let index = |id| {
            self.tabs
                .iter()
                .position(|t| t.id == id)
                .ok_or("Session closed. Reopen Copy to server.")
        };
        let indexes = [index(source_id)?, index(destination_id)?];
        let [from, to] = self
            .tabs
            .get_disjoint_mut(indexes)
            .map_err(|_| "Choose a different SSH tab.")?;
        if !from.trusted(&self.work) || !to.trusted(&self.work) {
            return Err("Reconnect and verify both servers first.");
        }
        let (Some(source), Some(target)) = (&from.remote, &to.remote) else {
            return Err("A server disconnected. Reconnect before copying.");
        };
        if paths.is_empty() || from.files.count() + paths.len() > 64 {
            return Err("Queue up to 64 files at once.");
        }
        let mut started = 0;
        for (path, dest, size, modified) in paths {
            from.files.next_job += 1;
            let id = from.files.next_job;
            let result = ssh::copy_between(
                source,
                target,
                id,
                path.clone(),
                dest.clone(),
                size,
                modified,
            );
            if result.is_ok() {
                started += 1;
            }
            from.files.jobs.push(Job {
                id,
                token: None,
                recovery_requested: false,
                cancelling: false,
                checking_partial: false,
                recovery_warning: None,
                direction: Direction::Relay,
                destination: Some(ServerDestination {
                    tab: to.id,
                    title: to.title(),
                    path: dest,
                }),
                remote: path,
                local: PathBuf::new(),
                bytes: 0,
                total: Some(size),
                rate: Default::default(),
                done: result.is_err(),
                error: result.err().map(str::to_owned),
            });
        }
        let message = if started == 0 {
            "Could not start copy. Check Transfers.".to_owned()
        } else {
            format!("Copying to {} · See Transfers for progress.", to.name)
        };
        self.tell(message);
        Ok(())
    }
}
