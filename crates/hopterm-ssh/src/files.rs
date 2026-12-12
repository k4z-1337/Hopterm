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
    sync::{Mutex, OnceCell, Semaphore},
    task::JoinSet,
    time::timeout,
};

mod copy;
const MAX_ITEMS: usize = 50_000;
const SFTP_UNAVAILABLE: &str = "SFTP is unavailable for this session";
const INVALID: &str = "Unsafe or unsupported path";
const EXISTS: &str = "Destination already exists. Choose a different name.";
const CANCELLED: &str = "Transfer cancelled";

pub(crate) struct Manager {
    shared: Arc<Shared>,
    tasks: JoinSet<()>,
    cancelled: HashMap<u64, Weak<AtomicBool>>,
}
struct Shared {
    transport: Transport,
    channel: OnceCell<Sftp>,
    events: Events,
    browse: Mutex<()>,
    transfers: Semaphore,
}

impl Shared {
    async fn sftp(&self) -> Outcome<&Sftp> {
        self.channel
            .get_or_try_init(|| async {
                timeout(Duration::from_secs(12), async {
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
                    Ok(session)
                })
                .await
                .map_err(|_| SFTP_UNAVAILABLE)?
            })
            .await
    }

    async fn list(&self, requested: &str) -> Outcome<Event> {
        if requested != "." {
            check_path(requested)?;
        }
        let sftp = self.sftp().await?;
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

    async fn change(&self, command: Command) -> Outcome<()> {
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
        let sftp = self.sftp().await?;
        let canonical = sftp.realpath(parent).await.map_err(sftp_error)?.files;
        if canonical.len() != 1 || canonical[0].filename != parent {
            return Err("The remote folder changed or contains a link");
        }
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

fn parent_for_change(path: &str) -> Outcome<&str> {
    check_path(path)?;
    let (parent, name) = path.rsplit_once('/').ok_or(INVALID)?;
    if name.is_empty() || name.starts_with(".hopterm-") && name.ends_with(".part") {
        return Err(INVALID);
    }
    Ok(if parent.is_empty() { "/" } else { parent })
}

impl Manager {
    pub(crate) fn new(transport: Transport, events: Events) -> Self {
        Self {
            shared: Arc::new(Shared {
                transport,
                events,
                channel: OnceCell::new(),
                browse: Mutex::new(()),
                transfers: Semaphore::new(2),
            }),
            tasks: JoinSet::new(),
            cancelled: HashMap::new(),
        }
    }

    pub(crate) fn submit(&mut self, command: Command) {
        while self.tasks.try_join_next().is_some() {}
        self.cancelled.retain(|_, flag| flag.strong_count() > 0);
        let shared = self.shared.clone();
        let (id, upload, local, remote) = match command {
            Command::Cancel(id) => {
                if let Some(flag) = self.cancelled.get(&id).and_then(Weak::upgrade) {
                    flag.store(true, Ordering::Release);
                }
                return;
            }
            Command::List(requested) => {
                self.tasks.spawn(async move {
                    let _guard = shared.browse.lock().await;
                    let reply = shared
                        .list(&requested)
                        .await
                        .unwrap_or_else(|reason| Event::ListFailed(reason.into()));
                    let _ = shared.events.send(reply);
                });
                return;
            }
            Command::Mkdir(_) | Command::Rename { .. } => {
                self.tasks.spawn(async move {
                    let _guard = shared.browse.lock().await;
                    let result = shared.change(command).await.map_err(str::to_owned);
                    let _ = shared.events.send(Event::Changed(result));
                });
                return;
            }
            Command::Upload { id, local, remote } => (id, true, local, remote),
            Command::Download { id, local, remote } => (id, false, local, remote),
            _ => return,
        };
        if self.cancelled.contains_key(&id) {
            let _ = shared
                .events
                .send(Event::Error("Duplicate transfer ID".into()));
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancelled.insert(id, Arc::downgrade(&cancel));
        self.tasks.spawn(async move {
            let mut job = Progress {
                id,
                cancel,
                bytes: 0,
                events: shared.events.clone(),
                last: Instant::now(),
            };
            job.report(false, None);
            let result = job.run(&shared, upload, local, remote).await;
            job.report(true, result.err());
        });
    }

    pub(crate) async fn stop(&mut self) {
        for flag in self.cancelled.values().filter_map(Weak::upgrade) {
            flag.store(true, Ordering::Release);
        }
        while self.tasks.join_next().await.is_some() {}
        if let Some(sftp) = self.shared.channel.get() {
            let _ = sftp.close_session();
        }
    }
}

struct Progress {
    id: u64,
    cancel: Arc<AtomicBool>,
    bytes: u64,
    events: Events,
    last: Instant,
}
impl Progress {
    fn report(&self, done: bool, reason: Option<&str>) {
        let _ = self.events.send(Event::Transfer {
            id: self.id,
            bytes: self.bytes,
            done,
            error: reason.map(str::to_owned),
        });
    }
    fn check(&self) -> Outcome<()> {
        if self.cancel.load(Ordering::Acquire) {
            Err(CANCELLED)
        } else {
            Ok(())
        }
    }
    fn count(&mut self, n: usize) {
        // Wake the UI on the first acknowledged chunk, even if a fast transfer
        // finishes before the normal progress interval.
        let first = self.bytes == 0 && n != 0;
        self.bytes = self.bytes.saturating_add(n as u64);
        if first || self.last.elapsed() >= Duration::from_millis(100) {
            self.report(false, None);
            self.last = Instant::now();
        }
    }
    async fn run(
        &mut self,
        shared: &Shared,
        upload: bool,
        local: PathBuf,
        remote: String,
    ) -> Outcome<()> {
        self.check()?;
        let _permit = shared.transfers.acquire().await.map_err(|_| CANCELLED)?;
        self.check()?;
        check_path(&remote)?;
        if remote == "/" || !copy::valid_local_path(&local) {
            return Err(INVALID);
        }
        let sftp = shared.sftp().await?;
        copy::tree(sftp, self, upload, local, remote).await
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
            _ => "Remote filesystem rejected the operation",
        },
        Error::Timeout => "SFTP request timed out",
        _ => "SFTP communication failed",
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
