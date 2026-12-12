//! Stage regular files as private siblings. Publish with SFTP v3 RENAME
//! or persist_noclobber. Keep original files and completed siblings intact.
use super::{
    EXISTS, INVALID, MAX_ITEMS, Outcome, Progress, Sftp, directory, safe_name, sftp_error,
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
    if !safe_name(name) {
        return false;
    }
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
    true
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
                upload_file(sftp, job, &local, &remote).await?;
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

async fn upload_file(sftp: &Sftp, job: &mut Progress, local: &Path, remote: &str) -> Outcome<()> {
    let mut input = fs::File::open(local).await.map_err(local_error)?;
    let before = input.metadata().await.map_err(local_error)?;
    if !before.is_file() {
        return Err(UNSUPPORTED);
    }
    let parent = remote.rsplit_once('/').ok_or(INVALID)?.0;
    let staging = format!("{parent}/.hopterm-{}.part", Uuid::new_v4());
    let h = sftp
        .open(
            &staging[..],
            OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
            FileAttributes {
                permissions: Some(0o600),
                ..Default::default()
            },
        )
        .await
        .map_err(sftp_error)?
        .handle;
    let sent = async {
        let mut buf = vec![0u8; CHUNK];
        let mut offset = 0;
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
                job.count(n);
            }
        }
        for (ack, n) in pending {
            ack.await.map_err(sftp_error)?;
            job.count(n);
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
    let closed = sftp.close(h).await.map_err(sftp_error);
    let publish = async {
        sent?;
        closed?;
        let staged = sftp.lstat(&staging[..]).await.map_err(sftp_error)?.attrs;
        if !staged.file_type().is_file() || staged.size != Some(before.len()) {
            return Err(CHANGED);
        }
        vacant(sftp, remote).await?;
        job.check()?;
        // Standard RENAME is no-replace. Never use the POSIX overwrite extension.
        sftp.rename(&staging[..], remote)
            .await
            .map_err(sftp_error)?;
        Ok(())
    }
    .await;
    if publish.is_err() {
        let _ = sftp.remove(&staging[..]).await;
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
            job.count(data.len());
        }
        output.flush().await.map_err(local_error)?;
        output.sync_all().await.map_err(local_error)?;
        let now = sftp.lstat(remote).await.map_err(sftp_error)?.attrs;
        if now.size != Some(size) || now.mtime != before.mtime || !now.file_type().is_file() {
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
