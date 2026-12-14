//! Shared SFTP channel. Browsing and up to two transfer jobs run concurrently.
use crate::{
    Command, Entry, Event, Events, Outcome,
    connection::{self, Transport},
};
use russh_sftp::{
    client::{RawSftpSession as Sftp, error::Error},
    protocol::{FileAttributes, StatusCode},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex, Semaphore},
    task::JoinSet,
    time::timeout,
};

mod copy;
pub use copy::valid_local_path;
mod editor;
pub use editor::{FileAction, FileReply, FileRequest, FileSnapshot, MAX_TEXT_BYTES, TextEncoding};
mod relay;
pub use relay::{Relay, copy_between};
const MAX_ITEMS: usize = 50_000;
const SFTP_UNAVAILABLE: &str = "SFTP is unavailable for this session";
const SFTP_FAILED: &str = "SFTP communication failed";
const SFTP_TIMEOUT: &str = "SFTP request timed out";
const INVALID: &str = "Unsafe or unsupported path";
const EXISTS: &str = "Destination already exists. Choose a different name.";
const CANCELLED: &str = "Transfer cancelled";
const INTERRUPTED: &str = "Transfer interrupted. Check the destination before retrying.";

fn same_owner_and_mode(a: &FileAttributes, b: &FileAttributes) -> bool {
    a.uid == b.uid && a.gid == b.gid && a.permissions == b.permissions
}

// Some SFTP servers commit mtime only at CLOSE. Compare that field between
// stable observations, never across the close of our own writable handle.
fn closed_file(a: &FileAttributes, b: &FileAttributes) -> bool {
    a.file_type().is_file()
        && b.file_type().is_file()
        && a.size.is_some()
        && a.size == b.size
        && same_owner_and_mode(a, b)
}

fn same_file(a: &FileAttributes, b: &FileAttributes) -> bool {
    closed_file(a, b) && a.mtime == b.mtime
}

enum Operation {
    Upload { replace: bool },
    Download,
    Resumable(ApprovedUpload),
    TrackedDownload(ApprovedDownload),
}

#[derive(Clone, Copy)]
struct ApprovedDownload {
    token: uuid::Uuid,
    resume: bool,
    expected_size: u64,
    expected_modified: u64,
    offset: u64,
    digest: [u8; 32],
    verify_remote: bool,
}

#[derive(Clone, Copy)]
struct ApprovedUpload {
    token: uuid::Uuid,
    resume: bool,
    replace: bool,
    expected_size: u64,
    expected_modified: std::time::SystemTime,
}

#[derive(Default)]
struct Stop {
    pausable: bool,
    paused: AtomicBool,
    cancelled: AtomicBool,
    interrupted: AtomicBool,
}

pub(crate) struct Manager {
    shared: Arc<Shared>,
    tasks: JoinSet<()>,
    pending: HashMap<u64, Weak<Stop>>,
    receiving: Vec<Weak<Stop>>,
}
struct Shared {
    transport: Transport,
    channel: Mutex<Option<Arc<Sftp>>>,
    events: Events,
    browse: Mutex<()>,
    transfers: Semaphore,
    pinned: bool,
}

impl Shared {
    async fn open_sftp(&self) -> Outcome<Arc<Sftp>> {
        let mut channel = self
            .transport
            .channel_open_session()
            .await
            .map_err(|_| SFTP_UNAVAILABLE)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|_| SFTP_UNAVAILABLE)?;
        if connection::accepted(&mut channel).await.is_err() {
            let _ = channel.close().await;
            return Err(SFTP_UNAVAILABLE);
        }
        let session = Sftp::new(channel.into_stream());
        if session.init().await.map_err(sftp_error)?.version != 3 {
            return Err("Unsupported SFTP protocol version");
        }
        Ok(Arc::new(session))
    }

    // Serialize channel setup only. Reopen a failed subsystem for the next
    // request on this same pinned SSH transport. Never replay an operation.
    async fn with_sftp<T>(
        &self,
        operation: impl AsyncFnOnce(&Arc<Sftp>) -> Outcome<T>,
    ) -> Outcome<T> {
        let active = {
            let mut slot = self.channel.lock().await;
            if let Some(ready) = slot.as_ref() {
                ready.clone()
            } else {
                let opened = timeout(Duration::from_secs(12), self.open_sftp())
                    .await
                    .map_err(|_| SFTP_UNAVAILABLE)??;
                *slot = Some(opened.clone());
                opened
            }
        };
        let result = operation(&active).await;
        if matches!(result, Err(SFTP_FAILED | SFTP_TIMEOUT)) {
            let mut slot = self.channel.lock().await;
            if slot
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &active))
            {
                slot.take();
            }
        }
        result
    }

    async fn list(sftp: &Sftp, requested: &str) -> Outcome<Event> {
        if requested != "." {
            check_path(requested)?;
        }
        let mut names = sftp.realpath(requested).await.map_err(sftp_error)?.files;
        if names.len() != 1 {
            return Err(INVALID);
        }
        let path = names.remove(0).filename;
        check_path(&path)?;
        let mut entries = directory(sftp, &path, None).await?;
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
        Ok(Event::Directory { path, entries })
    }

    async fn change(sftp: &Sftp, command: Command) -> Outcome<()> {
        let (from, to) = match command {
            Command::Mkdir(path) => (None, path),
            Command::Rename { from, to } => (Some(from), to),
            _ => return Err(INVALID),
        };
        let parent = parent_for_change(&to)?;
        if let Some(source) = &from
            && parent_for_change(source)? != parent
        {
            return Err("Rename must stay within the same folder");
        }
        verify_parent(sftp, parent).await?;
        copy::vacant(sftp, &to).await?;
        if let Some(source) = from {
            let kind = sftp
                .lstat(&source[..])
                .await
                .map_err(sftp_error)?
                .attrs
                .file_type();
            if !kind.is_file() && !kind.is_dir() {
                return Err("Links and special files cannot be renamed");
            }
            sftp.rename(source, to).await.map_err(sftp_error)?;
        } else {
            sftp.mkdir(
                to,
                FileAttributes {
                    permissions: Some(0o700),
                    ..Default::default()
                },
            )
            .await
            .map_err(sftp_error)?;
        }
        Ok(())
    }
}

async fn verify_parent(sftp: &Sftp, parent: &str) -> Outcome<()> {
    let canonical = sftp.realpath(parent).await.map_err(sftp_error)?.files;
    if canonical.len() != 1 || canonical[0].filename != parent {
        return Err("The remote folder changed or contains a link");
    }
    Ok(())
}

fn parent_for_change(path: &str) -> Outcome<&str> {
    check_path(path)?;
    let (parent, name) = path.rsplit_once('/').ok_or(INVALID)?;
    if name.is_empty() || name.starts_with(".hopterm-") && name.ends_with(".part") {
        return Err(INVALID);
    }
    Ok(if parent.is_empty() { "/" } else { parent })
}

impl Manager {
    pub(crate) async fn prepare(&self) -> Outcome<()> {
        let channel = self.shared.open_sftp().await?;
        *self.shared.channel.lock().await = Some(channel);
        Ok(())
    }

    pub(crate) fn new(transport: Transport, events: Events, pinned: bool) -> Self {
        Self {
            shared: Arc::new(Shared {
                transport,
                events,
                channel: Mutex::new(None),
                browse: Mutex::new(()),
                transfers: Semaphore::new(2),
                pinned,
            }),
            tasks: JoinSet::new(),
            pending: HashMap::new(),
            receiving: Vec::new(),
        }
    }

    pub(crate) fn submit(&mut self, command: Command) {
        while self.tasks.try_join_next().is_some() {}
        self.pending.retain(|_, flag| flag.strong_count() > 0);
        let shared = self.shared.clone();
        let (id, operation, local, remote) = match command {
            Command::Relay(relay) => {
                self.relay(*relay);
                return;
            }
            Command::Pause(id) => {
                if let Some(flag) = self.pending.get(&id).and_then(Weak::upgrade)
                    && flag.pausable
                {
                    flag.paused.store(true, Ordering::Release);
                }
                return;
            }
            Command::Cancel(id) => {
                if let Some(flag) = self.pending.get(&id).and_then(Weak::upgrade) {
                    flag.cancelled.store(true, Ordering::Release);
                }
                return;
            }
            Command::FileTool(request) => {
                self.tasks.spawn(async move {
                    let _guard = shared.browse.lock().await;
                    request.run(&shared).await;
                });
                return;
            }
            Command::List(requested) => {
                self.tasks.spawn(async move {
                    let _guard = shared.browse.lock().await;
                    let reply = shared
                        .with_sftp(async |sftp| Shared::list(sftp, &requested).await)
                        .await
                        .unwrap_or_else(|reason| Event::ListFailed(reason.into()));
                    let _ = shared.events.send(reply);
                });
                return;
            }
            Command::Mkdir(_) | Command::Rename { .. } => {
                self.tasks.spawn(async move {
                    let _guard = shared.browse.lock().await;
                    let result = shared
                        .with_sftp(async |sftp| Shared::change(sftp, command).await)
                        .await
                        .map_err(str::to_owned);
                    let _ = shared.events.send(Event::Changed(result));
                });
                return;
            }
            Command::Upload {
                id,
                local,
                remote,
                replace,
            } => (id, Operation::Upload { replace }, local, remote),
            Command::Download { id, local, remote } => (id, Operation::Download, local, remote),
            Command::DownloadResumable {
                id,
                local,
                remote,
                token,
                resume,
                expected_size,
                expected_modified,
                offset,
                digest,
                verify_remote,
            } => (
                id,
                Operation::TrackedDownload(ApprovedDownload {
                    token,
                    resume,
                    expected_size,
                    expected_modified,
                    offset,
                    digest,
                    verify_remote,
                }),
                local,
                remote,
            ),
            Command::UploadResumable {
                id,
                local,
                remote,
                token,
                resume,
                replace,
                expected_size,
                expected_modified,
            } => (
                id,
                Operation::Resumable(ApprovedUpload {
                    token,
                    resume,
                    replace,
                    expected_size,
                    expected_modified,
                }),
                local,
                remote,
            ),
            _ => return,
        };
        let stop = Stop {
            pausable: matches!(
                operation,
                Operation::Resumable(_) | Operation::TrackedDownload(_)
            ),
            ..Default::default()
        };
        let Some(mut job) = self.begin(id, Arc::new(stop)) else {
            return;
        };
        self.tasks.spawn(async move {
            let result = job.run(&shared, operation, local, remote).await;
            job.finish(result);
        });
    }

    fn begin(&mut self, id: u64, stop: Arc<Stop>) -> Option<Progress> {
        if self.pending.contains_key(&id) {
            let _ = self
                .shared
                .events
                .send(Event::Error("Duplicate transfer ID".into()));
            return None;
        }
        self.pending.insert(id, Arc::downgrade(&stop));
        // Own the completion guard before spawning, including for queued
        // transfers which may never get a first poll during shutdown.
        let job = Progress {
            id,
            stop,
            bytes: 0,
            events: self.shared.events.clone(),
            last: Instant::now(),
            finished: false,
        };
        job.report(false, None);
        Some(job)
    }

    pub(crate) async fn stop(&mut self) {
        self.shared.events.relays.close();
        for flag in self
            .pending
            .values()
            .chain(&self.receiving)
            .filter_map(Weak::upgrade)
        {
            flag.interrupted.store(true, Ordering::Release);
        }
        // Give healthy channels a chance to close handles and remove staging
        // files. A stuck reply must not outlive the session's Closed event.
        if timeout(Duration::from_secs(3), async {
            while self.tasks.join_next().await.is_some() {}
        })
        .await
        .is_err()
        {
            self.tasks.shutdown().await;
        }
        if let Some(sftp) = self.shared.channel.lock().await.take() {
            let _ = sftp.close_session();
        }
    }
}

struct Progress {
    id: u64,
    stop: Arc<Stop>,
    bytes: u64,
    events: Events,
    last: Instant,
    finished: bool,
}

impl Drop for Progress {
    fn drop(&mut self) {
        if !self.finished {
            self.report(true, Some(INTERRUPTED));
        }
    }
}
impl Progress {
    fn finish(mut self, result: Outcome<()>) {
        self.finished = true;
        self.report(true, result.err());
    }

    fn report(&self, done: bool, reason: Option<&str>) {
        let _ = self.events.send(Event::Transfer {
            id: self.id,
            bytes: self.bytes,
            done,
            error: reason.map(str::to_owned),
        });
    }
}
impl Stop {
    fn check(&self) -> Outcome<()> {
        if self.cancelled.load(Ordering::Acquire) {
            Err(CANCELLED)
        } else if self.paused.load(Ordering::Acquire) {
            Err(crate::TRANSFER_PAUSED)
        } else if self.interrupted.load(Ordering::Acquire) {
            Err(INTERRUPTED)
        } else {
            Ok(())
        }
    }
}
impl Progress {
    fn check(&self) -> Outcome<()> {
        self.stop.check()
    }
    fn count(&mut self, n: u64) {
        // Wake the UI on the first acknowledged chunk, even if a fast transfer
        // finishes before the normal progress interval.
        let first = self.bytes == 0 && n != 0;
        self.bytes = self.bytes.saturating_add(n);
        if first || self.last.elapsed() >= Duration::from_millis(100) {
            self.report(false, None);
            self.last = Instant::now();
        }
    }
    async fn run(
        &mut self,
        shared: &Shared,
        operation: Operation,
        local: PathBuf,
        remote: String,
    ) -> Outcome<()> {
        self.check()?;
        let _permit = shared.transfers.acquire().await.map_err(|_| CANCELLED)?;
        self.check()?;
        if !copy::valid_local_path(&local) {
            return Err(INVALID);
        }
        let resuming = match operation {
            Operation::Resumable(approved) => approved.resume,
            Operation::TrackedDownload(approved) => approved.resume,
            _ => false,
        };
        if resuming && !shared.pinned {
            return Err("Resume requires the previously verified SSH fingerprint");
        }
        shared
            .with_sftp(async |sftp| {
                verify_parent(sftp, parent_for_change(&remote)?).await?;
                match operation {
                    Operation::Resumable(approved) => {
                        copy::resumable(sftp, self, &local, &remote, approved).await
                    }
                    Operation::TrackedDownload(approved) => {
                        copy::download::resumable(sftp, self, &local, &remote, approved).await
                    }
                    Operation::Upload { replace } => {
                        copy::tree(sftp, self, Some(replace), local, remote).await
                    }
                    Operation::Download => copy::tree(sftp, self, None, local, remote).await,
                }
            })
            .await
    }
}

fn check_path(path: &str) -> Outcome<()> {
    if path.len() <= 8192
        && (path == "/"
            || path
                .strip_prefix('/')
                .is_some_and(|tail| tail.split('/').all(safe_name)))
    {
        Ok(())
    } else {
        Err(INVALID)
    }
}

fn safe_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 1024
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn sftp_error(err: Error) -> &'static str {
    match err {
        Error::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => "Remote file or directory not found",
            StatusCode::PermissionDenied => "SFTP permission denied",
            StatusCode::OpUnsupported => "SFTP operation unsupported",
            StatusCode::NoConnection | StatusCode::ConnectionLost => SFTP_FAILED,
            _ => "Remote filesystem rejected the operation",
        },
        Error::Timeout => SFTP_TIMEOUT,
        _ => SFTP_FAILED,
    }
}

async fn directory(sftp: &Sftp, path: &str, progress: Option<&Progress>) -> Outcome<Vec<Entry>> {
    let h = sftp.opendir(path).await.map_err(sftp_error)?.handle;
    let result = async {
        let mut entries = Vec::new();
        let mut total = 0;
        loop {
            if let Some(job) = progress {
                job.check()?;
            }
            let page = match sftp.readdir(h.clone()).await {
                Ok(page) if page.files.is_empty() => return Err("Empty SFTP directory response"),
                Ok(page) => page.files,
                Err(Error::Status(s)) if s.status_code == StatusCode::Eof => break,
                Err(err) => return Err(sftp_error(err)),
            };
            total += page.len();
            if total > MAX_ITEMS {
                return Err("Directory entry limit exceeded");
            }
            for file in page {
                let name = file.filename;
                if matches!(name.as_str(), "." | "..") {
                    continue;
                }
                if !safe_name(&name) {
                    return Err(INVALID);
                }
                let kind = file.attrs.file_type();
                entries.push(Entry {
                    name,
                    is_dir: kind.is_dir(),
                    is_link: kind.is_symlink(),
                    size: file.attrs.size.unwrap_or(0),
                    modified: file.attrs.mtime.map(u64::from),
                });
            }
        }
        Ok(entries)
    }
    .await;
    sftp.close(h).await.map_err(sftp_error)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_canonical_absolute_remote_paths() {
        for path in ["/", "/srv/app", "/tmp/文 件"] {
            assert!(check_path(path).is_ok());
        }
        for path in [
            "", "relative", "/tmp/..", "/a//b", "//host", "/usr/./x", "/a\\evil", "/x\0",
        ] {
            assert!(check_path(path).is_err());
        }
    }
}
