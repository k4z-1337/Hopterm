//! A transfer owns one slot in each tab. Each tab opens its own SFTP
//! subsystem on its own runtime. Only a live multiplexed SFTP handle crosses
//! between the two workers, and neither worker holds the other's setup lock.
use super::{
    Command, FileAttributes, INTERRUPTED, INVALID, Manager, Outcome, Sftp, Shared, Stop,
    copy::vacant, parent_for_change, sftp_error, verify_parent,
};
use crate::Session;
use russh_sftp::protocol::{OpenFlags, SftpHandle};
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, SemaphorePermit, mpsc, oneshot};
use uuid::Uuid;

const LIMIT: &str = "Connect both servers and wait for a free copy queue slot.";
const CHANGED: &str = "The source file changed. Refresh the folder and review it again.";
const DAMAGED: &str = "Cannot verify the staged copy on the destination server.";
const CHUNK: u64 = 32 * 1024;

struct Spec {
    from: String,
    to: String,
    size: u64,
    modified: Option<u64>,
}

enum Update {
    Bytes(u64),
    Done(Outcome<()>),
}

enum Side {
    Source {
        id: u64,
        ready: oneshot::Sender<Arc<Sftp>>,
        progress: mpsc::Receiver<Update>,
    },
    Destination {
        spec: Spec,
        source: oneshot::Receiver<Arc<Sftp>>,
        progress: mpsc::Sender<Update>,
    },
}

enum Turn {
    First(oneshot::Sender<()>),
    Second(oneshot::Receiver<()>),
}

/// Internal command. Only copy_between can create the two complementary halves.
pub struct Relay {
    side: Side,
    turn: Turn,
    stop: Arc<Stop>,
    queue: OwnedSemaphorePermit,
}

/// Copy one regular file between two connected tabs. Progress and cancellation
/// belong to the source tab. No target name is replaced or resumed.
pub fn copy_between(
    source: &Session,
    destination: &Session,
    id: u64,
    from: String,
    to: String,
    expected_size: u64,
    expected_modified: Option<u64>,
) -> Result<(), &'static str> {
    parent_for_change(&from)?;
    parent_for_change(&to)?;
    if Arc::ptr_eq(&source.relays, &destination.relays) {
        return Err("Choose a different SSH session as the destination.");
    }
    let left = source
        .relays
        .clone()
        .try_acquire_owned()
        .map_err(|_| LIMIT)?;
    let right = destination
        .relays
        .clone()
        .try_acquire_owned()
        .map_err(|_| LIMIT)?;
    let stop = Arc::new(Stop::default());
    let (grant, wait) = oneshot::channel();
    let (mut first, mut second) = (Turn::First(grant), Turn::Second(wait));
    // A stable total order across live tabs prevents opposite-direction jobs
    // (and longer cycles) from waiting on one another's final slot.
    if Arc::as_ptr(&source.relays) > Arc::as_ptr(&destination.relays) {
        std::mem::swap(&mut first, &mut second);
    }
    let (ready, receive) = oneshot::channel();
    let (progress, updates) = mpsc::channel(4);
    let spec = Spec {
        from,
        to,
        size: expected_size,
        modified: expected_modified,
    };
    destination
        .tx
        .send(Command::Relay(Box::new(Relay {
            side: Side::Destination {
                spec,
                source: receive,
                progress,
            },
            turn: second,
            stop: stop.clone(),
            queue: right,
        })))
        .map_err(|_| INTERRUPTED)?;
    source
        .tx
        .send(Command::Relay(Box::new(Relay {
            side: Side::Source {
                id,
                ready,
                progress: updates,
            },
            turn: first,
            stop,
            queue: left,
        })))
        .map_err(|_| INTERRUPTED)
}

impl Stop {
    async fn wait_for<T>(&self, operation: impl Future<Output = T>) -> Outcome<T> {
        self.check()?;
        tokio::pin!(operation);
        loop {
            tokio::select! {
                value = &mut operation => return Ok(value),
                _ = tokio::time::sleep(Duration::from_millis(50)) => self.check()?,
            }
        }
    }
}

impl Turn {
    async fn reserve<'a>(self, shared: &'a Shared, stop: &Stop) -> Outcome<SemaphorePermit<'a>> {
        let grant = match self {
            Self::First(tx) => Some(tx),
            Self::Second(rx) => {
                stop.wait_for(rx).await?.map_err(|_| INTERRUPTED)?;
                None
            }
        };
        let permit = stop
            .wait_for(shared.transfers.acquire())
            .await?
            .map_err(|_| INTERRUPTED)?;
        if let Some(tx) = grant {
            tx.send(()).map_err(|_| INTERRUPTED)?;
        }
        Ok(permit)
    }
}

impl Manager {
    pub(super) fn relay(&mut self, request: Relay) {
        let Relay {
            side,
            turn,
            stop,
            queue,
        } = request;
        let shared = self.shared.clone();
        match side {
            Side::Source {
                id,
                ready,
                mut progress,
            } => {
                let Some(mut job) = self.begin(id, stop) else {
                    return;
                };
                self.tasks.spawn(async move {
                    let _queue = queue;
                    let result = async {
                        let _permit = turn.reserve(&shared, &job.stop).await?;
                        shared
                            .with_sftp(async |input| {
                                job.check()?;
                                ready.send(input.clone()).map_err(|_| INTERRUPTED)?;
                                // After hand-off, wait for cleanup even on Cancel.
                                while let Some(update) = progress.recv().await {
                                    match update {
                                        Update::Bytes(n) => job.count(n),
                                        Update::Done(result) => return result,
                                    }
                                }
                                Err(INTERRUPTED)
                            })
                            .await
                    }
                    .await;
                    job.finish(result);
                });
            }
            Side::Destination {
                spec,
                source,
                progress,
            } => {
                self.receiving.retain(|flag| flag.strong_count() != 0);
                self.receiving.push(Arc::downgrade(&stop));
                self.tasks.spawn(async move {
                    let _queue = queue;
                    let result = async {
                        let _permit = turn.reserve(&shared, &stop).await?;
                        let input = stop.wait_for(source).await?.map_err(|_| INTERRUPTED)?;
                        shared
                            .with_sftp(async |output| {
                                spec.run(&input, output, &stop, &progress).await
                            })
                            .await
                    }
                    .await;
                    let _ = progress.send(Update::Done(result)).await;
                });
            }
        }
    }
}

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

async fn stat(sftp: &Sftp, path: &str) -> Outcome<FileAttributes> {
    Ok(sftp.lstat(path).await.map_err(sftp_error)?.attrs)
}

async fn opened(sftp: &Sftp, handle: &SftpHandle) -> Outcome<FileAttributes> {
    Ok(sftp.fstat(handle.clone()).await.map_err(sftp_error)?.attrs)
}

async fn same_folder(sftp: &Sftp, path: &str, expected: &FileAttributes) -> Outcome<()> {
    verify_parent(sftp, path).await?;
    let now = stat(sftp, path).await?;
    if !now.file_type().is_dir() || !same_owner_and_mode(&now, expected) {
        return Err("The destination folder changed. Review the target again.");
    }
    Ok(())
}

impl Spec {
    async fn run(
        &self,
        input: &Sftp,
        output: &Sftp,
        stop: &Stop,
        progress: &mpsc::Sender<Update>,
    ) -> Outcome<()> {
        stop.check()?;
        let source_parent = parent_for_change(&self.from)?;
        let parent = parent_for_change(&self.to)?;
        verify_parent(input, source_parent).await?;
        let before = stat(input, &self.from).await?;
        if !before.file_type().is_file()
            || before.size != Some(self.size)
            || self
                .modified
                .is_some_and(|t| before.mtime.map(u64::from) != Some(t))
        {
            return Err(CHANGED);
        }
        verify_parent(output, parent).await?;
        let folder = stat(output, parent).await?;
        if !folder.file_type().is_dir() {
            return Err(INVALID);
        }
        vacant(output, &self.to).await?;
        stop.check()?;
        let read = input
            .open(
                self.from.as_str(),
                OpenFlags::READ,
                FileAttributes::default(),
            )
            .await
            .map_err(sftp_error)?
            .handle;
        let stage = format!(
            "{}/.hopterm-{}.part",
            parent.trim_end_matches('/'),
            Uuid::new_v4()
        );
        let create = async {
            if !same_file(&before, &opened(input, &read).await?)
                || !same_file(&before, &stat(input, &self.from).await?)
            {
                return Err(CHANGED);
            }
            same_folder(output, parent, &folder).await?;
            stop.check()?;
            let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::READ | OpenFlags::WRITE;
            output
                .open(
                    stage.as_str(),
                    flags,
                    FileAttributes {
                        permissions: Some(0o600),
                        ..Default::default()
                    },
                )
                .await
                .map(|r| r.handle)
                .map_err(sftp_error)
        }
        .await;
        let write = match create {
            Ok(h) => h,
            Err(e) => {
                let _ = input.close(read).await;
                return Err(e);
            }
        };
        let stream = Stream {
            input,
            output,
            read: &read,
            write: &write,
            stop,
        };
        let copied = async {
            let empty = opened(output, &write).await?;
            if !empty.file_type().is_file()
                || empty.size != Some(0)
                || !empty.permissions.is_some_and(|p| p & 0o7777 == 0o600)
                || !closed_file(&empty, &stat(output, &stage).await?)
            {
                return Err(DAMAGED);
            }
            stream.transfer(self.size, progress).await?;
            verify_parent(input, source_parent).await?;
            if !same_file(&before, &opened(input, &read).await?)
                || !same_file(&before, &stat(input, &self.from).await?)
            {
                return Err(CHANGED);
            }
            Ok(())
        }
        .await;
        let expected = opened(output, &write).await;
        let (read_closed, write_closed) = tokio::join!(input.close(read), output.close(write));
        // SFTP v3 exposes no inode number. Bind publication and cleanup to
        // the exclusive stage's canonical parent and available attributes.
        let ours = async {
            same_folder(output, parent, &folder).await?;
            let staged = stat(output, &stage).await?;
            if !closed_file(&staged, expected.as_ref().map_err(|e| *e)?) {
                return Err(DAMAGED);
            }
            Ok(staged)
        }
        .await?;
        let publish = async {
            copied?;
            read_closed.map_err(sftp_error)?;
            write_closed.map_err(sftp_error)?;
            if ours.size != Some(self.size) {
                return Err(DAMAGED);
            }
            verify_parent(input, source_parent).await?;
            if !same_file(&before, &stat(input, &self.from).await?) {
                return Err(CHANGED);
            }
            vacant(output, &self.to).await?;
            same_folder(output, parent, &folder).await?;
            if !same_file(&ours, &stat(output, &stage).await?) {
                return Err(DAMAGED);
            }
            stop.check()?;
            // Use the standard v3 no-replace operation, never posix-rename.
            output
                .rename(stage.as_str(), self.to.as_str())
                .await
                .map_err(sftp_error)?;
            Ok(())
        }
        .await;
        if publish.is_err()
            && same_folder(output, parent, &folder).await.is_ok()
            && stat(output, &stage)
                .await
                .is_ok_and(|now| same_file(&now, &ours))
        {
            let _ = output.remove(stage.as_str()).await;
        }
        publish
    }
}

struct Stream<'a> {
    input: &'a Sftp,
    output: &'a Sftp,
    read: &'a SftpHandle,
    write: &'a SftpHandle,
    stop: &'a Stop,
}

impl Stream<'_> {
    async fn transfer(&self, size: u64, progress: &mpsc::Sender<Update>) -> Outcome<()> {
        let mut offset = 0;
        while offset < size {
            self.stop.check()?;
            // Keep at most four 32 KiB requests active. Drain the whole
            // window before closing handles, even if one request failed.
            let end = offset.saturating_add(4 * CHUNK).min(size);
            let block = |i| self.block(offset.saturating_add(i * CHUNK), end);
            let (a, b, c, d) = tokio::join!(block(0), block(1), block(2), block(3));
            a?;
            b?;
            c?;
            d?;
            self.stop
                .wait_for(progress.send(Update::Bytes(end - offset)))
                .await?
                .map_err(|_| INTERRUPTED)?;
            offset = end;
        }
        Ok(())
    }

    async fn block(&self, mut offset: u64, end: u64) -> Outcome<()> {
        let end = offset.saturating_add(CHUNK).min(end);
        while offset < end {
            let want = (end - offset) as u32;
            let bytes = self
                .stop
                .wait_for(self.input.read(self.read.clone(), offset, want))
                .await?
                .map_err(sftp_error)?
                .data;
            if bytes.is_empty() || bytes.len() > want as usize {
                return Err(CHANGED);
            }
            self.stop.check()?;
            self.output
                .write_nowait(self.write.as_bytes(), offset, &bytes)
                .map_err(sftp_error)?
                .await
                .map_err(sftp_error)?;
            // Compare the staged bytes to the exact bytes received, including
            // servers that return shorter READ replies than requested.
            let mut remaining = bytes.as_slice();
            while !remaining.is_empty() {
                let part = self
                    .stop
                    .wait_for(
                        self.output
                            .read(self.write.clone(), offset, remaining.len() as u32),
                    )
                    .await?
                    .map_err(sftp_error)?
                    .data;
                if part.is_empty() || !remaining.starts_with(&part) {
                    return Err(DAMAGED);
                }
                offset += part.len() as u64;
                remaining = &remaining[part.len()..];
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Event;

    fn enqueue(a: &Session, b: &Session, id: u64) -> Outcome<()> {
        copy_between(
            a,
            b,
            id,
            "/srv/read".into(),
            "/srv/write".into(),
            42,
            Some(12),
        )
    }

    #[test]
    fn only_distinct_live_endpoints_can_queue_and_capacity_is_bounded() {
        let (a, _left, ea) = Session::channels();
        let (b, _right, eb) = Session::channels();
        ea.send(Event::Connected).unwrap();
        assert!(enqueue(&a, &b, 1).is_err());
        assert!(enqueue(&a, &a, 1).is_err());
        eb.send(Event::Connected).unwrap();
        for bad in ["relative", "/../path", "/", "/srv/.hopterm-secret.part"] {
            assert!(copy_between(&a, &b, 1, "/source".into(), bad.into(), 1, None).is_err());
        }
        for id in 0..128 {
            assert!(enqueue(&a, &b, id).is_ok());
        }
        assert!(enqueue(&b, &a, 129).is_err());
    }

    #[test]
    fn opposing_jobs_reserve_the_same_endpoint_first() {
        let (a, left, ea) = Session::channels();
        let (b, right, eb) = Session::channels();
        ea.send(Event::Connected).unwrap();
        eb.send(Event::Connected).unwrap();
        enqueue(&a, &b, 1).unwrap();
        enqueue(&b, &a, 1).unwrap();
        let first = |cmd: Command| match cmd {
            Command::Relay(job) => matches!(job.turn, Turn::First(_)),
            _ => panic!("expected relay"),
        };
        let order = first(left.try_recv().unwrap());
        assert_eq!(first(left.try_recv().unwrap()), order);
        for _ in 0..2 {
            assert_ne!(first(right.try_recv().unwrap()), order);
        }
        eb.send(Event::Closed).unwrap();
        assert!(enqueue(&a, &b, 2).is_err());
    }

    #[test]
    fn stable_file_checks_reject_links_and_replacements() {
        let original = FileAttributes {
            permissions: Some(0o100600),
            size: Some(7),
            mtime: Some(15),
            uid: Some(104),
            ..Default::default()
        };
        assert!(same_file(&original, &original));
        let mut changed = original.clone();
        changed.mtime = Some(16);
        assert!(!same_file(&original, &changed));
        assert!(closed_file(&original, &changed));
        for permissions in [0o120600, 0o100644, 0o040700] {
            changed.permissions = Some(permissions);
            assert!(!closed_file(&original, &changed));
        }
        changed = original.clone();
        changed.size = Some(6);
        assert!(!closed_file(&original, &changed));
        changed = original.clone();
        changed.uid = Some(105);
        assert!(!closed_file(&original, &changed));
    }
}
