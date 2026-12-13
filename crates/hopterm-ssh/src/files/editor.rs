//! An inspection belongs to one live SSH transport. Mutations must refer to
//! the item the user inspected. An editor never truncates a remote file.
use super::{
    Command, Entry, FileAttributes, INVALID, Outcome, Sftp, Shared, closed_file, copy::vacant,
    parent_for_change, safe_name, same_file, same_owner_and_mode, sftp_error, verify_parent,
};
use russh_sftp::protocol::{OpenFlags, SftpHandle};
use std::sync::{Arc, Weak, mpsc};
use zeroize::Zeroizing;
mod encoding;
use encoding::Document;
pub use encoding::TextEncoding;

pub const MAX_TEXT_BYTES: usize = 256 * 1024;
const CHANGED: &str = "The server item changed. Refresh and review it again.";
const CONFLICT: &str = "The original changed on the server. Save your edits as a new file.";
const UNSUPPORTED: &str = "Choose a text file up to 256 KiB without binary or control characters.";
const WINDOWS_MODE: &str =
    "Windows OpenSSH reports inconsistent permissions. Server changes are disabled for this item.";
const STAGE: &str = "Cannot verify a private working folder or preserve ownership and permissions.";
const UNCONFIRMED: &str = "Could not confirm the server change. Check the item before retrying.";

#[derive(Clone)]
pub struct FileSnapshot {
    owner: Weak<Shared>,
    path: String,
    attrs: FileAttributes,
    original: Option<Arc<Document>>,
    preview_only: bool,
}

impl FileSnapshot {
    pub fn text(&self) -> Option<&str> {
        self.original.as_ref()?.text.as_ref().map(|s| s.as_str())
    }
    pub fn encoding(&self) -> Option<TextEncoding> {
        self.original.as_ref().map(|doc| doc.encoding)
    }
    /// Only called after the user explicitly selects this legacy encoding.
    pub fn open_latin1(&mut self) {
        if let Some(doc) = self.original.as_mut() {
            Arc::make_mut(doc).open_latin1();
        }
    }
    pub fn preview_only(&self) -> bool {
        self.preview_only
    }
    pub fn permissions(&self) -> u32 {
        self.attrs.permissions.unwrap_or_default() & 0o7777
    }
    pub fn uid(&self) -> Option<u32> {
        self.attrs.uid
    }
    pub fn gid(&self) -> Option<u32> {
        self.attrs.gid
    }
    fn validate(&self, owner: &Arc<Shared>) -> Outcome<()> {
        if self.owner.ptr_eq(&Arc::downgrade(owner)) {
            Ok(())
        } else {
            Err("This item belongs to a different SSH connection.")
        }
    }
    fn matches(&self, attrs: &FileAttributes) -> bool {
        same_owner_and_mode(&self.attrs, attrs)
            && self.attrs.size == attrs.size
            && self.attrs.mtime == attrs.mtime
    }
    async fn check(&self, sftp: &Sftp) -> Outcome<()> {
        verify_parent(sftp, parent_for_change(&self.path)?).await?;
        if !self.matches(&stat(sftp, &self.path).await?) {
            return Err(CHANGED);
        }
        Ok(())
    }

    async fn chmod(&self, sftp: &Sftp, mode: u32, windows: bool) -> Outcome<()> {
        if mode > 0o777 || self.permissions() > 0o777 {
            return Err("Special permission bits cannot be changed in HopTerm.");
        }
        self.check(sftp).await?;
        // Never follow a changed link with SETSTAT. Apply the reviewed mode
        // to the checked open handle, including for an accessible directory.
        // OpenSSH accepts a read-only fd for a directory, but its OPENDIR
        // cursor is a different handle type which cannot be passed to FSTAT.
        let handle = sftp
            .open(&self.path[..], OpenFlags::READ, FileAttributes::default())
            .await;
        let h = match handle {
            Err(_) if self.attrs.is_dir() => sftp.opendir(&self.path[..]).await,
            result => result,
        }
        .map_err(sftp_error)?
        .handle;
        let changed = async {
            if !self.matches(&opened(sftp, &h).await?) {
                return Err(if windows { WINDOWS_MODE } else { CHANGED });
            }
            self.check(sftp).await?;
            sftp.fsetstat(h.clone(), permissions(mode))
                .await
                .map_err(sftp_error)?;
            let mut expected = self.attrs.clone();
            expected.permissions = expected.permissions.map(|p| (p & !0o777) | mode);
            if !same_owner_and_mode(&expected, &opened(sftp, &h).await?) {
                return Err(UNCONFIRMED);
            }
            Ok(())
        }
        .await;
        let closed = sftp.close(h).await;
        changed?;
        closed.map_err(|_| UNCONFIRMED)?;
        Ok(())
    }

    async fn remove(&self, sftp: &Sftp) -> Outcome<()> {
        self.check(sftp).await?;
        if self.attrs.is_dir() {
            // RMDIR only. Never expand this into recursive removal.
            sftp.rmdir(&self.path[..])
                .await
                .map_err(|_| "Could not remove the folder. Only empty folders can be removed.")?;
        } else {
            sftp.remove(&self.path[..]).await.map_err(sftp_error)?;
        }
        Ok(())
    }
}

pub enum FileAction {
    Inspect {
        parent: String,
        entry: Entry,
        read_text: bool,
    },
    Save {
        file: FileSnapshot,
        text: Zeroizing<String>,
    },
    Create {
        parent: String,
        name: String,
        text: Zeroizing<String>,
        encoding: TextEncoding,
    },
    Permissions {
        file: FileSnapshot,
        mode: u32,
    },
    Delete(FileSnapshot),
}

pub enum FileReply {
    Inspected(FileSnapshot),
    Changed,
}

pub struct FileRequest {
    action: FileAction,
    reply: mpsc::Sender<Outcome<FileReply>>,
}

impl FileAction {
    /// The response travels only to this dialog, never through terminal output.
    pub fn request(self) -> (Command, mpsc::Receiver<Outcome<FileReply>>) {
        let (reply, rx) = mpsc::channel();
        (
            Command::FileTool(Box::new(FileRequest {
                action: self,
                reply,
            })),
            rx,
        )
    }

    async fn execute(self, shared: &Arc<Shared>, sftp: &Sftp) -> Outcome<FileReply> {
        let windows = shared
            .events
            .windows_server
            .load(std::sync::atomic::Ordering::Acquire);
        match self {
            Self::Inspect {
                parent,
                entry,
                read_text,
            } => {
                let path = child(&parent, &entry.name)?;
                verify_parent(sftp, &parent).await?;
                let attrs = stat(sftp, &path).await?;
                if entry.is_link || (!attrs.is_dir() && !attrs.is_regular()) {
                    return Err("Links and special files cannot be modified.");
                }
                if attrs.is_dir() != entry.is_dir
                    || attrs.mtime.map(u64::from) != entry.modified
                    || (!entry.is_dir && attrs.size != Some(entry.size))
                {
                    return Err(CHANGED);
                }
                let (original, preview_only) = if read_text {
                    let (bytes, preview) = read(sftp, &path, &attrs, windows).await?;
                    (Some(Arc::new(Document::inspect(bytes)?)), preview)
                } else {
                    (None, false)
                };
                return Ok(FileReply::Inspected(FileSnapshot {
                    owner: Arc::downgrade(shared),
                    path,
                    attrs,
                    original,
                    preview_only,
                }));
            }
            Self::Save { file, text } => {
                file.validate(shared)?;
                if file.preview_only {
                    return Err(WINDOWS_MODE);
                }
                if file.text().is_none()
                    || file.permissions() > 0o777
                    || file.permissions() & 0o222 == 0
                {
                    return Err("Choose Save a copy for read-only files or special permissions.");
                }
                let bytes = file.encoding().ok_or(UNSUPPORTED)?.encode(&text)?;
                save(sftp, &file.path, &bytes, Some(&file), windows).await?;
            }
            Self::Create {
                parent,
                name,
                text,
                encoding,
            } => {
                let path = child(&parent, &name)?;
                let bytes = encoding.encode(&text)?;
                save(sftp, &path, &bytes, None, windows).await?;
            }
            Self::Permissions { file, mode } => {
                file.validate(shared)?;
                file.chmod(sftp, mode, windows).await?;
            }
            Self::Delete(file) => {
                file.validate(shared)?;
                file.remove(sftp).await?;
            }
        }
        Ok(FileReply::Changed)
    }
}

impl FileRequest {
    pub(super) async fn run(self, shared: &Arc<Shared>) {
        let result = shared
            .with_sftp(async |sftp| self.action.execute(shared, sftp).await)
            .await;
        let _ = self.reply.send(result);
    }
}

fn child(parent: &str, name: &str) -> Outcome<String> {
    if !safe_name(name) {
        return Err(INVALID);
    }
    let path = format!("{}/{name}", parent.trim_end_matches('/'));
    if parent_for_change(&path)? != parent {
        return Err(INVALID);
    }
    Ok(path)
}

fn permissions(mode: u32) -> FileAttributes {
    FileAttributes {
        permissions: Some(mode),
        ..Default::default()
    }
}

async fn stat(sftp: &Sftp, path: &str) -> Outcome<FileAttributes> {
    Ok(sftp.lstat(path).await.map_err(sftp_error)?.attrs)
}

async fn opened(sftp: &Sftp, h: &SftpHandle) -> Outcome<FileAttributes> {
    Ok(sftp.fstat(h.clone()).await.map_err(sftp_error)?.attrs)
}

// The Windows OpenSSH SFTP server can return 0600 from LSTAT and
// 0666 from FSTAT for the very same file. This exception is only for a
// read-only preview on an authenticated Windows transport. Both observations
// of the handle and both observations of the path must independently match.
fn preview_handle(path: &FileAttributes, handle: &FileAttributes, windows: bool) -> Outcome<bool> {
    if same_file(path, handle) {
        return Ok(false);
    }
    if windows
        && let (Some(mode), Some(open)) = (path.permissions, handle.permissions)
        && path.uid.is_some()
        && path.gid.is_some()
        && path.mtime.is_some()
        && matches!((mode, open), (0o100600, 0o100666) | (0o100400, 0o100444))
    {
        let mut adjusted = handle.clone();
        adjusted.permissions = Some(mode);
        if same_file(path, &adjusted) {
            return Ok(true);
        }
    }
    Err(CHANGED)
}

async fn read(
    sftp: &Sftp,
    path: &str,
    before: &FileAttributes,
    windows: bool,
) -> Outcome<(Zeroizing<Vec<u8>>, bool)> {
    if !before.is_regular() || !before.size.is_some_and(|n| n <= MAX_TEXT_BYTES as u64) {
        return Err(UNSUPPORTED);
    }
    let h = sftp
        .open(path, OpenFlags::READ, FileAttributes::default())
        .await
        .map_err(sftp_error)?
        .handle;
    let result = async {
        let initial = opened(sftp, &h).await?;
        let preview = preview_handle(before, &initial, windows)?;
        let bytes = read_handle(sftp, &h, before.size.ok_or(CHANGED)? as usize).await?;
        if !same_file(&initial, &opened(sftp, &h).await?) {
            return Err(CHANGED);
        }
        Ok((bytes, preview))
    }
    .await;
    let closed = sftp.close(h).await;
    let bytes = result?;
    closed.map_err(sftp_error)?;
    verify_parent(sftp, parent_for_change(path)?).await?;
    if !same_file(before, &stat(sftp, path).await?) {
        return Err(CHANGED);
    }
    Ok(bytes)
}

async fn read_handle(sftp: &Sftp, h: &SftpHandle, len: usize) -> Outcome<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(len));
    while bytes.len() < len {
        let want = (len - bytes.len()).min(32 * 1024);
        let part = sftp
            .read(h.clone(), bytes.len() as u64, want as u32)
            .await
            .map_err(sftp_error)?;
        if part.data.is_empty() || part.data.len() > want {
            return Err(CHANGED);
        }
        bytes.extend_from_slice(&part.data);
    }
    Ok(bytes)
}

async fn folder_ok(sftp: &Sftp, path: &str, expected: &FileAttributes) -> Outcome<()> {
    verify_parent(sftp, path).await?;
    let now = stat(sftp, path).await?;
    if !now.is_dir() || !same_owner_and_mode(&now, expected) {
        return Err(CHANGED);
    }
    Ok(())
}

async fn save(
    sftp: &Sftp,
    path: &str,
    bytes: &[u8],
    original: Option<&FileSnapshot>,
    windows: bool,
) -> Outcome<()> {
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(UNSUPPORTED);
    }
    let parent = parent_for_change(path)?;
    verify_parent(sftp, parent).await?;
    let folder = stat(sftp, parent).await?;
    if windows {
        // Probe without creating anything. A Windows server that cannot
        // consistently identify an open directory cannot verify our stage.
        let h = sftp
            .open(parent, OpenFlags::READ, FileAttributes::default())
            .await
            .map_err(|_| WINDOWS_MODE)?
            .handle;
        let handle = opened(sftp, &h).await;
        sftp.close(h).await.map_err(sftp_error)?;
        if !folder.is_dir() || !same_owner_and_mode(&folder, &handle?) {
            return Err(WINDOWS_MODE);
        }
    }
    if let Some(file) = original {
        file.check(sftp).await.map_err(|_| CONFLICT)?;
    } else {
        vacant(sftp, path).await?;
    }
    // A private directory allows us to restore the original mode *before*
    // publication without exposing a world-readable draft in the listing.
    let temp = format!(
        "{}/.hopterm-{}.part",
        parent.trim_end_matches('/'),
        uuid::Uuid::new_v4()
    );
    sftp.mkdir(&temp[..], permissions(0o700))
        .await
        .map_err(sftp_error)?;
    let dir = stat(sftp, &temp).await?;
    if !dir.is_dir() || !dir.permissions.is_some_and(|p| p & 0o777 == 0o700) {
        return Err(STAGE);
    }
    let stage = format!("{temp}/draft");
    let mut owned = None;
    let result = async {
        folder_ok(sftp, &temp, &dir).await?;
        let h = sftp
            .open(
                &stage[..],
                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::READ | OpenFlags::WRITE,
                permissions(0o600),
            )
            .await
            .map_err(sftp_error)?
            .handle;
        let written = async {
            let initial = opened(sftp, &h).await?;
            if !initial.is_regular()
                || initial.size != Some(0)
                || !initial
                    .permissions
                    .is_some_and(|mode| mode & 0o7777 == 0o600)
                || !closed_file(&initial, &stat(sftp, &stage).await?)
            {
                return Err(STAGE);
            }
            for (index, chunk) in bytes.chunks(32 * 1024).enumerate() {
                sftp.write(h.clone(), (index * 32 * 1024) as u64, chunk.to_vec())
                    .await
                    .map_err(sftp_error)?;
            }
            if read_handle(sftp, &h, bytes.len()).await?.as_slice() != bytes {
                return Err("Could not verify the staged text.");
            }
            if let Some(file) = original {
                if initial.uid != file.attrs.uid || initial.gid != file.attrs.gid {
                    return Err(STAGE);
                }
                if !same_owner_and_mode(&initial, &file.attrs) {
                    sftp.fsetstat(h.clone(), permissions(file.permissions()))
                        .await
                        .map_err(sftp_error)?;
                }
            }
            Ok(initial)
        }
        .await;
        let opened = opened(sftp, &h).await;
        let closed = sftp.close(h).await;
        let handle = opened?;
        let stage_attrs = stat(sftp, &stage).await?;
        if !closed_file(&handle, &stage_attrs) {
            return Err(STAGE);
        }
        owned = Some(stage_attrs.clone());
        let initial = written?;
        closed.map_err(sftp_error)?;
        if handle.size != Some(bytes.len() as u64)
            || !same_owner_and_mode(&handle, original.map_or(&initial, |f| &f.attrs))
        {
            return Err(STAGE);
        }

        folder_ok(sftp, parent, &folder).await?;
        folder_ok(sftp, &temp, &dir).await?;
        if !same_file(&stage_attrs, &stat(sftp, &stage).await?) {
            return Err(STAGE);
        }
        if let Some(file) = original {
            // SFTP v3 mtime has one-second resolution. Check every original
            // byte too. There is no server-side compare-and-swap primitive.
            let (current, _) = read(sftp, path, &file.attrs, false)
                .await
                .map_err(|_| CONFLICT)?;
            if current.as_slice() != file.original.as_ref().ok_or(CONFLICT)?.bytes.as_slice() {
                return Err(CONFLICT);
            }
            sftp.posix_rename(&stage[..], path)
                .await
                .map_err(|e| match e {
                    super::Error::Status(status)
                        if status.status_code == super::StatusCode::OpUnsupported =>
                    {
                        "Server does not support atomic replacement. Use Save a copy."
                    }
                    other => sftp_error(other),
                })?;
        } else {
            vacant(sftp, path).await?;
            sftp.rename(&stage[..], path).await.map_err(sftp_error)?;
        }
        owned = None;
        if !same_file(
            &stage_attrs,
            &stat(sftp, path).await.map_err(|_| UNCONFIRMED)?,
        ) {
            return Err(UNCONFIRMED);
        }
        Ok(())
    }
    .await;
    if folder_ok(sftp, &temp, &dir).await.is_ok() {
        if let Some(expected) = owned
            && stat(sftp, &stage)
                .await
                .is_ok_and(|actual| same_file(&expected, &actual))
        {
            let _ = sftp.remove(&stage[..]).await;
        }
        let _ = sftp.rmdir(&temp[..]).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_permission_variance_is_limited_to_read_only_previews() {
        let path = FileAttributes {
            permissions: Some(0o100600),
            size: Some(23),
            uid: Some(0),
            gid: Some(0),
            mtime: Some(123),
            ..Default::default()
        };
        let mut handle = path.clone();
        handle.permissions = Some(0o100666);
        assert_eq!(preview_handle(&path, &path, false), Ok(false));
        assert_eq!(preview_handle(&path, &path, true), Ok(false));
        assert_eq!(preview_handle(&path, &handle, false), Err(CHANGED));
        assert_eq!(preview_handle(&path, &handle, true), Ok(true));
        assert!(!same_file(&path, &handle));
        for changed in [
            FileAttributes {
                permissions: Some(0o120666),
                ..handle.clone()
            },
            FileAttributes {
                permissions: Some(0o100777),
                ..handle.clone()
            },
            FileAttributes {
                uid: Some(1),
                ..handle.clone()
            },
            FileAttributes {
                gid: Some(1),
                ..handle.clone()
            },
            FileAttributes {
                mtime: Some(456),
                ..handle.clone()
            },
            FileAttributes {
                size: Some(24),
                ..handle.clone()
            },
        ] {
            assert_eq!(preview_handle(&path, &changed, true), Err(CHANGED));
        }
    }

    #[test]
    fn tool_targets_are_canonical_siblings() {
        assert_eq!(child("/", "report").unwrap(), "/report");
        assert_eq!(child("/srv/app", "report").unwrap(), "/srv/app/report");
        for (path, name) in [
            ("", "report"),
            ("/srv", "../other"),
            ("/srv/", "report"),
            ("/", ".hopterm-x.part"),
            ("/srv", "a\\b"),
            ("/srv", "line\nbreak"),
            ("/srv", "."),
            ("/srv", ".."),
        ] {
            assert!(child(path, name).is_err());
        }
    }
}
