//! Persist only an opaque sibling name. Reuse an open file handle only after
//! checking every existing byte against the source. Never truncate a prefix.
use super::{
    CHANGED, CHUNK, Error, FileAttributes, Outcome, Progress, Sftp, StatusCode, Uuid, fs,
    local_error, local_meta, sftp_error,
};
use russh_sftp::protocol::SftpHandle;
use std::{path::Path, sync::Mutex};
use tokio::io::AsyncReadExt;
use tokio::time::{Duration, sleep};

// Sessions have independent runtimes. Protect the same persisted job from
// simultaneous retries in different tabs, releasing even on task abortion.
static ACTIVE: Mutex<Vec<Uuid>> = Mutex::new(Vec::new());
pub(super) struct Lease(Uuid);
impl Lease {
    pub(super) fn claim(token: Uuid) -> Outcome<Self> {
        if token.is_nil() {
            return Err("Invalid upload token");
        }
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if active.contains(&token) {
            return Err("Upload is already active");
        }
        active.push(token);
        Ok(Self(token))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|t| *t != self.0);
    }
}

pub(super) async fn check_source(path: &Path, expected: &std::fs::Metadata) -> Outcome<()> {
    let now = local_meta(path).await?;
    if !now.is_file()
        || now.len() != expected.len()
        || now.modified().map_err(local_error)? != expected.modified().map_err(local_error)?
    {
        return Err(CHANGED);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if now.dev() != expected.dev() || now.ino() != expected.ino() {
            return Err(CHANGED);
        }
    }
    Ok(())
}

pub(super) async fn inspect(
    sftp: &Sftp,
    path: &str,
    limit: u64,
) -> Outcome<Option<FileAttributes>> {
    let attrs = match sftp.lstat(path).await {
        Ok(reply) => reply.attrs,
        Err(Error::Status(s)) if s.status_code == StatusCode::NoSuchFile => return Ok(None),
        Err(e) => return Err(sftp_error(e)),
    };
    if !attrs.file_type().is_file() || !matches!(attrs.size, Some(n) if n <= limit) {
        return Err("Invalid partial upload. Check its type and size.");
    }
    let resolved = sftp.realpath(path).await.map_err(sftp_error)?.files;
    if resolved.len() != 1 || resolved[0].filename != path {
        return Err("Partial upload path changed or contains a link");
    }
    Ok(Some(attrs))
}

/// The old SSH connection can have unacknowledged writes in flight after a
/// process exits. Wait for a quiet window before opening an existing prefix.
/// Never treat a disappearing or shrinking file as permission to start over.
pub(super) async fn settled(
    sftp: &Sftp,
    job: &Progress,
    path: &str,
    limit: u64,
) -> Outcome<Option<FileAttributes>> {
    let Some(mut previous) = inspect(sftp, path, limit).await? else {
        return Ok(None);
    };
    for _ in 0..4 {
        for _ in 0..5 {
            job.check()?;
            sleep(Duration::from_millis(105)).await;
        }
        job.check()?;
        let now = inspect(sftp, path, limit).await?.ok_or(CHANGED)?;
        if now.uid != previous.uid
            || now.permissions != previous.permissions
            || now.size < previous.size
        {
            return Err(CHANGED);
        }
        if now.size == previous.size && now.mtime == previous.mtime {
            return Ok(Some(now));
        }
        previous = now;
    }
    Err("Partial upload is still being written. Try again later.")
}

// Some servers commit a write timestamp only on CLOSE.
pub(super) fn check_closed(current: &FileAttributes, expected: &FileAttributes) -> Outcome<()> {
    if !current.file_type().is_file()
        || !expected.file_type().is_file()
        || current.size != expected.size
        || current.uid != expected.uid
        || current.permissions != expected.permissions
    {
        return Err(CHANGED);
    }
    Ok(())
}

fn matches_stage(current: &FileAttributes, expected: &FileAttributes) -> Outcome<()> {
    if current.mtime != expected.mtime {
        return Err(CHANGED);
    }
    check_closed(current, expected)
}

/// Compare one block, allowing short SFTP replies without skipping any bytes.
async fn compare(
    sftp: &Sftp,
    job: &Progress,
    handle: &SftpHandle,
    mut offset: u64,
    mut local: &[u8],
) -> Outcome<()> {
    while !local.is_empty() {
        job.check()?;
        let bytes = sftp
            .read(handle.clone(), offset, local.len() as u32)
            .await
            .map_err(sftp_error)?
            .data;
        if bytes.is_empty() || bytes.len() > local.len() {
            return Err(CHANGED);
        }
        if local[..bytes.len()] != bytes[..] {
            return Err("Partial upload differs from the local file. No data changed.");
        }
        offset += bytes.len() as u64;
        local = &local[bytes.len()..];
    }
    Ok(())
}

pub(super) async fn verify(
    sftp: &Sftp,
    job: &Progress,
    input: &mut fs::File,
    handle: &SftpHandle,
    path: &str,
    expected: &FileAttributes,
) -> Outcome<u64> {
    let size = expected.size.ok_or(CHANGED)?;
    let opened = sftp.fstat(handle.clone()).await.map_err(sftp_error)?.attrs;
    matches_stage(&opened, expected)?;
    // Match the upload pipeline depth. Latency is one round trip per 256 KiB
    // window on servers which return full blocks. Bound memory independently
    // of the untrusted remote length and never write during verification.
    let mut local = vec![0u8; CHUNK * 8];
    let mut offset = 0;
    while offset < size {
        job.check()?;
        let n = (size - offset).min(local.len() as u64) as usize;
        input
            .read_exact(&mut local[..n])
            .await
            .map_err(local_error)?;
        let block = |i: usize| {
            let start = (i * CHUNK).min(n);
            let end = (start + CHUNK).min(n);
            compare(sftp, job, handle, offset + start as u64, &local[start..end])
        };
        tokio::try_join!(
            block(0),
            block(1),
            block(2),
            block(3),
            block(4),
            block(5),
            block(6),
            block(7)
        )?;
        offset += n as u64;
    }
    let checked = sftp.fstat(handle.clone()).await.map_err(sftp_error)?.attrs;
    matches_stage(&checked, expected)?;
    let path_attrs = inspect(sftp, path, size).await?.ok_or(CHANGED)?;
    matches_stage(&path_attrs, expected)?;
    Ok(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_retry_excludes_other_tabs_and_releases_on_drop() {
        assert!(Lease::claim(Uuid::nil()).is_err());
        let token = Uuid::new_v4();
        let guard = Lease::claim(token).unwrap();
        assert!(Lease::claim(token).is_err());
        drop(guard);
        assert!(Lease::claim(token).is_ok());
    }
}
