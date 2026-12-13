//! Stage regular files as private siblings. Publish with SFTP v3 RENAME
//! or persist_noclobber. Keep original files and completed siblings intact.
use super::{
    ApprovedUpload, EXISTS, INVALID, MAX_ITEMS, Outcome, Progress, Sftp, directory, safe_name,
    same_file, sftp_error, verify_parent,
};
use russh_sftp::{
    client::error::Error,
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::{
    collections::VecDeque,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
};
use uuid::Uuid;

mod resume;

const LOCAL: &str = "Local file access failed";
const CHANGED: &str = "File changed or incomplete during transfer";
const UNSUPPORTED: &str = "Links and special files are not copied";
const CHUNK: usize = 32 * 1024;

fn local_error(error: std::io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::AlreadyExists => EXISTS,
        ErrorKind::PermissionDenied => "Local file permission denied",
        ErrorKind::NotFound => "Local path not found",
        _ => LOCAL,
    }
}

fn valid_local_name(name: &str) -> bool {
    #[cfg(windows)]
    {
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if name.ends_with(['.', ' '])
            || name.contains([':', '*', '?', '"', '<', '>', '|'])
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || ["COM", "LPT"].iter().any(|base| {
                stem.strip_prefix(base).is_some_and(|n| {
                    n.chars().count() == 1
                        && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))
                })
            })
        {
            return false;
        }
    }
    safe_name(name)
}

pub(super) fn valid_local_path(path: &Path) -> bool {
    use std::path::Component;
    if !path.is_absolute() || path.file_name().is_none() {
        return false;
    }
    path.components().all(|part| match part {
        Component::Normal(value) => value.to_str().is_some_and(valid_local_name),
        Component::RootDir => true,
        #[cfg(windows)]
        Component::Prefix(prefix) => matches!(
            prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
        ),
        _ => false,
    })
}

async fn local_meta(path: &Path) -> Outcome<std::fs::Metadata> {
    let meta = fs::symlink_metadata(path).await.map_err(local_error)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(UNSUPPORTED);
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(UNSUPPORTED);
    }
    Ok(meta)
}

pub(super) async fn vacant(sftp: &Sftp, path: &str) -> Outcome<()> {
    match sftp.lstat(path).await {
        Err(Error::Status(status)) if status.status_code == StatusCode::NoSuchFile => Ok(()),
        Err(e) => Err(sftp_error(e)),
        Ok(_) => Err(EXISTS),
    }
}

pub(super) async fn tree(
    sftp: &Sftp,
    job: &mut Progress,
    upload: bool,
    local: PathBuf,
    remote: String,
) -> Outcome<()> {
    let mut todo = vec![(local, remote, 0usize)];
    let mut seen = 0;
    while let Some((local, remote, depth)) = todo.pop() {
        job.check()?;
        seen += 1;
        if depth > 64 || seen > MAX_ITEMS || remote.len() > 8192 {
            return Err("Folder transfer limit exceeded");
        }
        if upload {
            let meta = local_meta(&local).await?;
            vacant(sftp, &remote).await?;
            if meta.is_file() {
                upload_file(sftp, job, &local, &remote, None).await?;
                continue;
            }
            let mut children = fs::read_dir(&local).await.map_err(local_error)?;
            sftp.mkdir(
                &remote[..],
                FileAttributes {
                    permissions: Some(0o700),
                    ..Default::default()
                },
            )
            .await
            .map_err(sftp_error)?;
            while let Some(file) = children.next_entry().await.map_err(local_error)? {
                job.check()?;
                let name = file.file_name().into_string().map_err(|_| INVALID)?;
                if !safe_name(&name) {
                    return Err(INVALID);
                }
                if todo.len() + seen >= MAX_ITEMS {
                    return Err("Folder transfer limit exceeded");
                }
                todo.push((file.path(), format!("{remote}/{name}"), depth + 1));
            }
        } else {
            let leaf = local.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
            if !valid_local_name(leaf) {
                return Err(INVALID);
            }
            let parent = local.parent().ok_or(INVALID)?;
            if !local_meta(parent).await?.is_dir() {
                return Err(INVALID);
            }
            match fs::symlink_metadata(&local).await {
                Ok(_) => return Err(EXISTS),
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(local_error(e)),
            }
            let meta = sftp.lstat(&remote[..]).await.map_err(sftp_error)?.attrs;
            match meta.file_type() {
                russh_sftp::protocol::FileType::Dir => {
                    let children = directory(sftp, &remote, Some(job)).await?;
                    if todo.len() + seen + children.len() > MAX_ITEMS {
                        return Err("Folder transfer limit exceeded");
                    }
                    // Check every untrusted leaf before joining any of them to a local
                    // path. A prefixed Windows path could otherwise replace the root.
                    if children.iter().any(|e| !valid_local_name(&e.name)) {
                        return Err(INVALID);
                    }
                    job.check()?;
                    fs::create_dir(&local).await.map_err(local_error)?;
                    for entry in children {
                        todo.push((
                            local.join(&entry.name),
                            format!("{remote}/{}", entry.name),
                            depth + 1,
                        ));
                    }
                }
                russh_sftp::protocol::FileType::File => {
                    download_file(sftp, job, &remote, &local, meta).await?
                }
                _ => return Err(UNSUPPORTED),
            }
        }
    }
    Ok(())
}

pub(super) async fn resumable(
    sftp: &Sftp,
    job: &mut Progress,
    local: &Path,
    remote: &str,
    approved: ApprovedUpload,
) -> Outcome<()> {
    let _lease = resume::Lease::claim(approved.token)?;
    job.check()?;
    if !local_meta(local).await?.is_file()
        || !local_meta(local.parent().ok_or(INVALID)?).await?.is_dir()
    {
        return Err("Only regular files support resume");
    }
    vacant(sftp, remote).await?;
    upload_file(sftp, job, local, remote, Some(approved)).await
}

impl ApprovedUpload {
    fn check_handle(&self, meta: &std::fs::Metadata) -> Outcome<()> {
        if !meta.is_file()
            || meta.len() != self.expected_size
            || meta.modified().map_err(local_error)? != self.expected_modified
        {
            return Err("The source changed after approval. Review the file and try again.");
        }
        Ok(())
    }
}

async fn upload_file(
    sftp: &Sftp,
    job: &mut Progress,
    local: &Path,
    remote: &str,
    persistent: Option<ApprovedUpload>,
) -> Outcome<()> {
    let mut input = fs::File::open(local).await.map_err(local_error)?;
    let before = input.metadata().await.map_err(local_error)?;
    if !before.is_file() {
        return Err(UNSUPPORTED);
    }
    if let Some(approved) = persistent {
        approved.check_handle(&before)?;
    }
    resume::check_source(local, &before).await?;
    let parent = remote.rsplit_once('/').ok_or(INVALID)?.0;
    let token = persistent
        .map(|approved| approved.token)
        .unwrap_or_else(Uuid::new_v4);
    let staging = format!("{parent}/.hopterm-{token}.part");
    let saved = if persistent.is_some_and(|approved| approved.resume) {
        resume::settled(sftp, job, &staging, before.len()).await?
    } else {
        None
    };
    let flags = if saved.is_some() {
        OpenFlags::READ | OpenFlags::WRITE | OpenFlags::APPEND
    } else {
        OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE
    };
    // Queueing or waiting for a previous writer can outlive UI approval.
    // Bind both creation and append to the actual opened source handle.
    if let Some(approved) = persistent {
        approved.check_handle(&input.metadata().await.map_err(local_error)?)?;
    }
    job.check()?;
    let h = sftp
        .open(
            &staging[..],
            flags,
            FileAttributes {
                permissions: Some(0o600),
                ..Default::default()
            },
        )
        .await
        .map_err(sftp_error)?
        .handle;
    let mut owned = saved.is_none();
    let sent = async {
        let mut offset = if let Some(expected) = saved {
            let verified = resume::verify(sftp, job, &mut input, &h, &staging, &expected).await?;
            owned = true;
            job.count(verified);
            verified
        } else {
            0
        };
        if let Some(approved) = persistent {
            approved.check_handle(&input.metadata().await.map_err(local_error)?)?;
            resume::check_source(local, &before).await?;
        }
        let mut buf = vec![0u8; CHUNK];
        let mut pending = VecDeque::new();
        loop {
            job.check()?;
            let size = input.read(&mut buf).await.map_err(local_error)?;
            if size == 0 {
                break;
            }
            if offset + size as u64 > before.len() {
                return Err(CHANGED);
            }
            let ack = sftp
                .write_nowait(h.as_bytes(), offset, &buf[..size])
                .map_err(sftp_error)?;
            offset += size as u64;
            pending.push_back((ack, size));
            if pending.len() >= 8
                && let Some((ack, n)) = pending.pop_front()
            {
                ack.await.map_err(sftp_error)?;
                job.count(n as u64);
            }
        }
        for (ack, n) in pending {
            ack.await.map_err(sftp_error)?;
            job.count(n as u64);
        }
        let after = input.metadata().await.map_err(local_error)?;
        if before.len() != offset
            || after.len() != offset
            || before.modified().ok() != after.modified().ok()
        {
            return Err(CHANGED);
        }
        Ok(())
    }
    .await;
    // Bind publication and cleanup to our open handle, including files
    // inside a folder upload. A random staging name alone isn't proof.
    let handle_attrs =
        if owned && (persistent.is_none() || matches!(sent, Ok(()) | Err(super::CANCELLED))) {
            sftp.fstat(h.clone())
                .await
                .map(|reply| reply.attrs)
                .map_err(sftp_error)
        } else {
            Err(CHANGED)
        };
    let closed = sftp.close(h).await.map(|_| ()).map_err(sftp_error);
    let publish = async {
        sent?;
        closed?;
        resume::check_source(local, &before).await?;
        verify_parent(sftp, if parent.is_empty() { "/" } else { parent }).await?;
        let staged = sftp.lstat(&staging[..]).await.map_err(sftp_error)?.attrs;
        if staged.size != Some(before.len()) {
            return Err(CHANGED);
        }
        resume::check_closed(&staged, handle_attrs.as_ref().map_err(|e| *e)?)?;
        vacant(sftp, remote).await?;
        job.check()?;
        // Standard RENAME is no-replace. Never use the POSIX overwrite extension.
        sftp.rename(&staging[..], remote)
            .await
            .map_err(sftp_error)?;
        Ok(())
    }
    .await;
    if publish.is_err()
        && closed.is_ok()
        && (persistent.is_none() || publish == Err(super::CANCELLED))
        && let Ok(opened) = handle_attrs
    {
        match resume::inspect(sftp, &staging, before.len()).await {
            Ok(None) if persistent.is_some() => return Err(crate::PARTIAL_REMOVED),
            Ok(Some(current)) if resume::check_closed(&current, &opened).is_ok() => {
                let removed = sftp.remove(&staging[..]).await;
                if persistent.is_some() {
                    removed.map_err(sftp_error)?;
                    return Err(crate::PARTIAL_REMOVED);
                }
            }
            _ => (),
        }
    }
    publish
}

async fn download_file(
    sftp: &Sftp,
    job: &mut Progress,
    remote: &str,
    local: &Path,
    before: FileAttributes,
) -> Outcome<()> {
    let size = before.size.ok_or(CHANGED)?;
    let staged =
        tempfile::NamedTempFile::new_in(local.parent().ok_or(INVALID)?).map_err(local_error)?;
    let (file, stage) = staged.into_parts();
    let mut output = fs::File::from_std(file);
    let h = sftp
        .open(remote, OpenFlags::READ, FileAttributes::default())
        .await
        .map_err(sftp_error)?
        .handle;
    let received = async {
        // A path can be swapped while OPEN is in flight. Check the handle
        // independently of the directory entry, including for empty files.
        let opened = sftp.fstat(h.clone()).await.map_err(sftp_error)?.attrs;
        if !same_file(&before, &opened) {
            return Err(CHANGED);
        }
        let mut offset = 0;
        while offset < size {
            job.check()?;
            let want = (size - offset).min(CHUNK as u64) as u32;
            let data = sftp
                .read(h.clone(), offset, want)
                .await
                .map_err(sftp_error)?
                .data;
            if data.is_empty() || data.len() > want as usize {
                return Err(CHANGED);
            }
            output.write_all(&data).await.map_err(local_error)?;
            offset += data.len() as u64;
            job.count(data.len() as u64);
        }
        output.flush().await.map_err(local_error)?;
        output.sync_all().await.map_err(local_error)?;
        let after = sftp.fstat(h.clone()).await.map_err(sftp_error)?.attrs;
        if !same_file(&before, &after) {
            return Err(CHANGED);
        }
        Ok(())
    }
    .await;
    let closed = sftp.close(h).await.map_err(sftp_error);
    drop(output);
    received?;
    closed?;
    job.check()?;
    let (parent, _) = remote.rsplit_once('/').ok_or(INVALID)?;
    verify_parent(sftp, if parent.is_empty() { "/" } else { parent }).await?;
    let now = sftp.lstat(remote).await.map_err(sftp_error)?.attrs;
    if !same_file(&before, &now) {
        return Err(CHANGED);
    }
    job.check()?;
    stage
        .persist_noclobber(local)
        .map_err(|e| local_error(e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_leaf_cannot_escape_download_root() {
        for entry in ["..", ".", "/etc", "x\\y", "a/b", "\0"] {
            assert!(!valid_local_name(entry));
        }
        assert!(valid_local_name("release 日志.tar.gz"));
        #[cfg(windows)]
        for entry in [
            "NUL",
            "nul.tar.gz",
            "CON.txt",
            "con .txt",
            "COM1.log",
            "LPT².dat",
            "foo:ads",
            "C:z",
            "tail.",
            "tail ",
            "a?",
        ] {
            assert!(!valid_local_name(entry));
        }
    }

    #[test]
    #[cfg(windows)]
    fn windows_paths_reject_devices_network_shares_and_hidden_streams() {
        for path in [
            r"\\server\share\x",
            r"\\.\C:\tmp\x",
            r"C:relative",
            r"C:\tmp\NUL.txt\x",
            r"C:\tmp\a.bin:stream",
            r"C:\tmp\trailing.\x",
            r"C:\tmp\dir\..\decoy",
            r"C:\tmp\COM³.ext",
        ] {
            assert!(!valid_local_path(Path::new(path)), "{path}");
        }
        assert!(valid_local_path(Path::new(r"C:\tmp\regular.txt")));
        assert!(valid_local_path(Path::new(r"\\?\C:\tmp\regular.txt")));
    }
}
