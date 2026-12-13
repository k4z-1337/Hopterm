//! Regular downloads publish only after OPEN, FSTAT and the path agree.
//! A tracked download can keep a private sibling across process restarts.
use super::{
    CHANGED, CHUNK, EXISTS, FileAttributes, INVALID, LOCAL, OpenFlags, Outcome, Progress, Sftp,
    UNSUPPORTED, local_error, local_meta, resume, sftp_error, verify_parent,
};
use crate::{
    DOWNLOAD_REMOVED, Event, TRANSFER_PAUSED,
    files::{ApprovedDownload, CANCELLED, same_file},
};
use russh_sftp::protocol::SftpHandle;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::TempPath;
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
    task::spawn_blocking,
};

const PARTIAL: &str = "Partial download changed. Inspect the local file before starting over.";
const SOURCE: &str =
    "Remote file changed since approval. Check the source before downloading again.";

// Check the opened object itself and reject hard links, including links
// under an otherwise ordinary-looking random sibling name.
fn identity(file: &File) -> Outcome<(u64, u64)> {
    let meta = file.metadata().map_err(local_error)?;
    if !meta.is_file() {
        return Err(UNSUPPORTED);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.mode() & 0o7777 != 0o600 {
            return Err(PARTIAL);
        }
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(file).map_err(local_error)?;
        if info.number_of_links() != 1 || info.file_attributes() & 0x400 != 0 {
            return Err(PARTIAL);
        }
        Ok((info.volume_serial_number(), info.file_index()))
    }
}

fn options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT and FILE_SHARE_READ only.
        opts.custom_flags(0x0020_0000).share_mode(1);
    }
    opts
}

struct Partial {
    path: PathBuf,
    identity: (u64, u64),
    initial: u64,
    verified: bool,
    verify_remote: bool,
    offset: u64,
    digest: [u8; 32],
}

impl Partial {
    fn open(path: PathBuf, approved: ApprovedDownload) -> Outcome<(Self, fs::File)> {
        // Never truncate. A missing partial can start fresh, even if a stale
        // checkpoint survived. Require exclusive creation for a new transfer.
        let mut opts = options();
        opts.append(true);
        let (file, fresh) = match opts.create_new(true).open(&path) {
            Ok(file) => (file, true),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && approved.resume => {
                if !path.symlink_metadata().map_err(local_error)?.is_file() {
                    return Err(UNSUPPORTED);
                }
                (
                    opts.create_new(false).open(&path).map_err(local_error)?,
                    false,
                )
            }
            Err(e) => return Err(local_error(e)),
        };
        let identity = identity(&file)?;
        let initial = file.metadata().map_err(local_error)?.len();
        let offset = if fresh { 0 } else { approved.offset };
        if initial < offset || initial > approved.expected_size {
            return Err(PARTIAL);
        }
        let partial = Self {
            path,
            identity,
            initial,
            verified: fresh,
            verify_remote: approved.verify_remote,
            offset,
            digest: approved.digest,
        };
        Ok((partial, fs::File::from_std(file)))
    }

    async fn prefix(&self, job: &Progress, file: &mut fs::File) -> Outcome<Sha256> {
        let mut hash = Sha256::new();
        if self.offset > 0 {
            let mut buf = vec![0; CHUNK * 8];
            let mut remaining = self.offset;
            while remaining > 0 {
                job.check()?;
                let n = remaining.min(buf.len() as u64) as usize;
                file.read_exact(&mut buf[..n]).await.map_err(local_error)?;
                hash.update(&buf[..n]);
                remaining -= n as u64;
            }
            if <[u8; 32]>::from(hash.clone().finalize()) != self.digest {
                return Err(PARTIAL);
            }
        }
        Ok(hash)
    }

    /// SFTP v3 has no mandatory file checksum. Bound the extra work to
    /// eight concurrent requests and hash in file order even on short reads.
    async fn check_remote(&self, sftp: &Sftp, job: &Progress, handle: &SftpHandle) -> Outcome<()> {
        let mut hash = Sha256::new();
        let mut offset = 0;
        let mut window = vec![0; CHUNK * 8];
        while offset < self.offset {
            let n = (self.offset - offset).min(window.len() as u64) as usize;
            let mut blocks = window[..n].chunks_mut(CHUNK).enumerate();
            let mut next = || {
                let (index, block) = blocks.next().unwrap_or_default();
                let mut start = offset + (index * CHUNK) as u64;
                async move {
                    let mut pending = block;
                    while !pending.is_empty() {
                        job.check()?;
                        let data = sftp
                            .read(handle.clone(), start, pending.len() as u32)
                            .await
                            .map_err(sftp_error)?
                            .data;
                        if data.is_empty() || data.len() > pending.len() {
                            return Err(CHANGED);
                        }
                        pending[..data.len()].copy_from_slice(&data);
                        start += data.len() as u64;
                        pending = &mut pending[data.len()..];
                    }
                    Ok(())
                }
            };
            tokio::try_join!(
                next(),
                next(),
                next(),
                next(),
                next(),
                next(),
                next(),
                next()
            )?;
            hash.update(&window[..n]);
            offset += n as u64;
        }
        if <[u8; 32]>::from(hash.finalize()) != self.digest {
            return Err("The server’s saved prefix changed. Start a new download.");
        }
        Ok(())
    }

    fn finish(self, destination: Option<&Path>, expected: u64) -> Outcome<()> {
        let current = options().open(&self.path).map_err(local_error)?;
        if identity(&current)? != self.identity
            || current.metadata().map_err(local_error)?.len() != expected
        {
            return Err(PARTIAL);
        }
        drop(current);
        if let Some(destination) = destination {
            // Retain a complete partial if a competing download claimed the
            // destination while we were receiving the last few blocks.
            let mut stage = TempPath::try_from_path(self.path).map_err(local_error)?;
            stage.disable_cleanup(true);
            stage
                .persist_noclobber(destination)
                .map_err(|e| local_error(e.error))
        } else {
            std::fs::remove_file(self.path).map_err(local_error)?;
            Err(DOWNLOAD_REMOVED)
        }
    }
}

pub(in crate::files) async fn resumable(
    sftp: &Sftp,
    job: &mut Progress,
    local: &Path,
    remote: &str,
    approved: ApprovedDownload,
) -> Outcome<()> {
    let _lease = resume::Lease::claim(approved.token)?;
    if approved.token.get_version_num() != 4
        || approved.offset > approved.expected_size
        || (!approved.resume && approved.offset != 0)
        || (approved.offset == 0) != (approved.digest == [0; 32])
        || !local_meta(local.parent().ok_or(INVALID)?).await?.is_dir()
    {
        return Err(INVALID);
    }
    match fs::symlink_metadata(local).await {
        Ok(_) => return Err(EXISTS),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(local_error(e)),
    }
    let before = sftp.lstat(remote).await.map_err(sftp_error)?.attrs;
    if !before.file_type().is_file()
        || before.size != Some(approved.expected_size)
        || before.mtime.map(u64::from) != Some(approved.expected_modified)
    {
        return Err(SOURCE);
    }
    job.check()?;
    let path = local.with_file_name(format!(".hopterm-{}.part", approved.token));
    let (mut partial, mut file) = spawn_blocking(move || Partial::open(path, approved))
        .await
        .map_err(|_| LOCAL)??;
    if partial.offset == 0 && approved.offset != 0 {
        // If the partial vanished, reset the old offset before receiving a
        // shorter prefix. A second interruption must not strand the receipt.
        job.events.send(Event::DownloadCheckpoint {
            id: job.id,
            bytes: 0,
            digest: [0; 32],
        })?;
    }
    let result = receive(sftp, job, remote, before, &mut file, Some(&mut partial)).await;
    // Drain the last async write before releasing the Windows handle. The UI
    // can start another attempt as soon as the error reaches its event queue.
    file.flush().await.map_err(local_error)?;
    drop(file.into_std().await);
    let destination = match result.and_then(|()| job.check()) {
        Ok(()) => Some(local.to_owned()),
        Err(CANCELLED) if partial.verified => None,
        Err(reason) => return Err(reason),
    };
    let expected = job.bytes;
    let stop = job.stop.clone();
    spawn_blocking(move || {
        if destination.is_some() {
            stop.check()?;
        }
        partial.finish(destination.as_deref(), expected)
    })
    .await
    .map_err(|_| LOCAL)?
}

pub(super) async fn ordinary(
    sftp: &Sftp,
    job: &mut Progress,
    remote: &str,
    local: &Path,
    before: FileAttributes,
) -> Outcome<()> {
    let staged =
        tempfile::NamedTempFile::new_in(local.parent().ok_or(INVALID)?).map_err(local_error)?;
    let (file, stage) = staged.into_parts();
    let mut output = fs::File::from_std(file);
    receive(sftp, job, remote, before, &mut output, None).await?;
    drop(output);
    stage
        .persist_noclobber(local)
        .map_err(|e| local_error(e.error))
}

async fn save(job: &Progress, output: &mut fs::File, offset: u64, hash: &Sha256) -> Outcome<()> {
    output.flush().await.map_err(local_error)?;
    output.sync_all().await.map_err(local_error)?;
    if output.metadata().await.map_err(local_error)?.len() != offset {
        return Err(PARTIAL);
    }
    job.events.send(Event::DownloadCheckpoint {
        id: job.id,
        bytes: offset,
        digest: hash.clone().finalize().into(),
    })
}

async fn receive(
    sftp: &Sftp,
    job: &mut Progress,
    remote: &str,
    before: FileAttributes,
    output: &mut fs::File,
    mut partial: Option<&mut Partial>,
) -> Outcome<()> {
    let size = before.size.ok_or(CHANGED)?;
    let mut offset = 0;
    let mut initial = 0;
    let mut hash = if let Some(stage) = partial.as_deref_mut() {
        let hash = stage.prefix(job, output).await?;
        offset = stage.offset;
        initial = stage.initial;
        Some(hash)
    } else {
        None
    };
    let mut saved = offset;
    let mut checkpoint = None::<Instant>;
    let mut tail = vec![0; if offset < initial { CHUNK } else { 0 }];
    let h = sftp
        .open(remote, OpenFlags::READ, FileAttributes::default())
        .await
        .map_err(sftp_error)?
        .handle;
    let received = async {
        let opened = sftp.fstat(h.clone()).await.map_err(sftp_error)?.attrs;
        if !same_file(&before, &opened) {
            return Err(CHANGED);
        }
        if let Some(stage) = partial.as_deref_mut() {
            if stage.verify_remote && offset != 0 {
                stage.check_remote(sftp, job, &h).await?;
                let checked = sftp.fstat(h.clone()).await.map_err(sftp_error)?.attrs;
                if !same_file(&before, &checked) {
                    return Err(CHANGED);
                }
            }
            stage.verified = offset == initial;
            job.count(offset);
        }
        while offset < size {
            job.check()?;
            // A crash can leave bytes on disk ahead of the journal. Read
            // exactly that tail from the server and compare it before appending.
            let end = if offset < initial { initial } else { size };
            let want = (end - offset).min(CHUNK as u64) as u32;
            let data = sftp
                .read(h.clone(), offset, want)
                .await
                .map_err(sftp_error)?
                .data;
            if data.is_empty() || data.len() > want as usize {
                return Err(CHANGED);
            }
            if offset < initial {
                let local = &mut tail[..data.len()];
                output.read_exact(local).await.map_err(local_error)?;
                if *local != data[..] {
                    return Err(PARTIAL);
                }
            } else {
                output.write_all(&data).await.map_err(local_error)?;
            }
            offset += data.len() as u64;
            if let Some(hash) = &mut hash {
                hash.update(&data);
                if offset >= initial
                    && (offset == size
                        || checkpoint.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)))
                {
                    save(job, output, offset, hash).await?;
                    saved = offset;
                    if let Some(stage) = partial.as_deref_mut() {
                        stage.verified = true;
                    }
                    checkpoint = Some(Instant::now());
                }
            }
            job.count(data.len() as u64);
        }
        if hash.is_none() || size == 0 {
            output.flush().await.map_err(local_error)?;
            output.sync_all().await.map_err(local_error)?;
        }
        let after = sftp.fstat(h.clone()).await.map_err(sftp_error)?.attrs;
        if !same_file(&before, &after) {
            return Err(CHANGED);
        }
        Ok(())
    }
    .await;
    let closed = sftp.close(h).await.map_err(sftp_error);
    if received == Err(TRANSFER_PAUSED)
        && offset > saved
        && offset >= initial
        && let Some(hash) = &hash
    {
        save(job, output, offset, hash).await?;
    }
    received?;
    closed?;
    job.check()?;
    let (parent, _) = remote.rsplit_once('/').ok_or(INVALID)?;
    verify_parent(sftp, if parent.is_empty() { "/" } else { parent }).await?;
    let now = sftp.lstat(remote).await.map_err(sftp_error)?.attrs;
    if !same_file(&before, &now) {
        return Err(CHANGED);
    }
    job.check()
}
