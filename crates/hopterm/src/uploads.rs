//! Local transfer receipts. The original journal name and upload records remain
//! readable across upgrades. Downloads pair a durable offset with its SHA-256
//! digest. An upload offset is only a hint, verified against the server on resume.
use crate::{
    model::{Address, Profile, Result, decode},
    session::{Direction, State, Tab},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const LIMIT: u64 = 4 * 1024 * 1024;
const MAX_TRANSFERS: usize = 256;
const INVALID: &str = "Cannot read pending-uploads.json. It has been preserved. Review it before enabling transfer recovery.";
const FAILED: &str =
    "Could not save transfer recovery data. Check free space and workspace permissions.";
const DIFFERENT: &str =
    "The local file changed or moved. Inspect the partial file and start a new upload.";
const TARGET: &str = "Connect to the same account, server, port and trusted host key first.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub token: Uuid,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub fingerprint: String,
    pub local: PathBuf,
    pub remote: String,
    pub total: u64,
    pub modified: SystemTime,
    pub bytes: u64,
    // Absent for uploads, including all receipts written before 1.4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_sha256: Option<[u8; 32]>,
}

fn regular(path: &Path) -> Result<fs::Metadata> {
    let meta = path.symlink_metadata().map_err(|_| DIFFERENT)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(DIFFERENT);
        }
    }
    Ok(meta)
}

fn printable(s: &str) -> bool {
    !s.chars().any(|ch| {
        ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

impl Receipt {
    pub fn direction(&self) -> Direction {
        if self.download_sha256.is_some() {
            Direction::Download
        } else {
            Direction::Upload
        }
    }

    pub fn command(
        self,
        id: u64,
        resume: bool,
        verify_remote: bool,
        replace: bool,
    ) -> hopterm_ssh::Command {
        use hopterm_ssh::Command;
        match self.download_sha256 {
            Some(digest) => Command::DownloadResumable {
                verify_remote,
                id,
                resume,
                digest,
                local: self.local,
                remote: self.remote,
                token: self.token,
                expected_size: self.total,
                offset: self.bytes,
                expected_modified: self
                    .modified
                    .duration_since(UNIX_EPOCH)
                    .expect("validated download time")
                    .as_secs(),
            },
            None => Command::UploadResumable {
                id,
                resume,
                replace,
                local: self.local,
                remote: self.remote,
                token: self.token,
                expected_size: self.total,
                expected_modified: self.modified,
            },
        }
    }

    fn valid(&self) -> bool {
        let mut a = Address {
            host: self.host.clone(),
            port: self.port,
            user: self.user.clone(),
            ..Address::default()
        };
        a.normalize().is_ok()
            && a.host == self.host
            && a.user == self.user
            && self.token.get_version_num() == 4
            && decode(&self.fingerprint).is_ok()
            && self.bytes <= self.total
            && self.download_sha256.is_none_or(|digest| {
                (self.bytes == 0) == (digest == [0; 32])
                    && self.modified.duration_since(UNIX_EPOCH).is_ok_and(|time| {
                        time.subsec_nanos() == 0 && time.as_secs() <= u32::MAX as u64
                    })
            })
            && self.remote.len() <= 8192
            && self.remote.starts_with('/')
            && printable(&self.remote)
            && !self.remote.contains('\\')
            && self
                .remote
                .split('/')
                .skip(1)
                .all(|p| !matches!(p, "" | "." | ".."))
            && self.local.is_absolute()
            && self
                .local
                .to_str()
                .is_some_and(|s| s.len() <= 32768 && printable(s))
            && !self
                .local
                .components()
                .any(|p| matches!(p, std::path::Component::ParentDir))
            && self.local.file_name().and_then(|p| p.to_str()) == self.remote.rsplit('/').next()
    }

    pub fn matches(&self, p: &Profile) -> bool {
        p.address.user == self.user && p.address.host == self.host && p.address.port == self.port
    }

    pub fn endpoint(&self) -> String {
        format!("[{}]:{}", self.host, self.port)
    }

    /// The local source still has the recorded size and time.
    pub fn unchanged(&self) -> bool {
        regular(&self.local).is_ok_and(|meta| {
            meta.is_file()
                && meta.len() == self.total
                && meta.modified().ok() == Some(self.modified)
        })
    }

    pub fn available(&self, t: &Tab) -> bool {
        t.pinned_at_connect && self.same_session(t)
    }

    fn same_session(&self, t: &Tab) -> bool {
        t.state == State::Live
            && t.profile.as_ref().is_some_and(|p| self.matches(p))
            && t.key.as_ref() == Some(&self.fingerprint)
    }

    pub fn check(&self, t: &Tab, trust: &BTreeMap<String, String>) -> Result<()> {
        if !self.valid()
            || !self.available(t)
            || trust.get(&self.endpoint()) != Some(&self.fingerprint)
        {
            return Err(TARGET);
        }
        if t.files.count() >= 64 {
            return Err("Wait for another transfer to finish.");
        }
        // Reject devices and network paths before inspecting any local metadata.
        if !hopterm_ssh::valid_local_path(&self.local) {
            return Err("Unsupported local path. Choose a local folder.");
        }
        if self.direction() == Direction::Download {
            return check_destination(&self.local);
        }
        let meta = regular(&self.local)?;
        if !meta.is_file()
            || meta.len() != self.total
            || meta.modified().ok() != Some(self.modified)
        {
            return Err(DIFFERENT);
        }
        Ok(())
    }
}

fn check_destination(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(_) => Err("A file already exists at the download destination. Nothing was replaced."),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("Check access to the download folder."),
    }
}

#[derive(Clone)]
pub struct Journal(Rc<RefCell<Index>>);
struct Index {
    path: PathBuf,
    items: BTreeMap<Uuid, Receipt>,
    updated: Instant,
}

impl Index {
    fn write(&mut self) -> Result<()> {
        let bytes = serde_json::to_vec(&self.items).map_err(|_| FAILED)?;
        if bytes.len() as u64 > LIMIT {
            return Err("Too much recovery data. Review interrupted transfers first.");
        }
        let mut temp = tempfile::NamedTempFile::new_in(self.path.parent().ok_or(FAILED)?)
            .map_err(|_| FAILED)?;
        temp.write_all(&bytes)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| FAILED)?;
        temp.persist(&self.path).map_err(|_| FAILED)?;
        self.updated = Instant::now();
        Ok(())
    }
}

impl Journal {
    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join("pending-uploads.json");
        let items: BTreeMap<Uuid, Receipt> = match fs::File::open(&path) {
            Ok(file) => {
                let mut data = Vec::new();
                file.take(LIMIT + 1)
                    .read_to_end(&mut data)
                    .map_err(|_| INVALID)?;
                if data.len() as u64 > LIMIT {
                    return Err(INVALID);
                }
                serde_json::from_slice(&data).map_err(|_| INVALID)?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            _ => return Err(INVALID),
        };
        if items.len() > MAX_TRANSFERS
            || items
                .iter()
                .any(|(id, item)| *id != item.token || !item.valid())
        {
            return Err(INVALID);
        }
        Ok(Self(Rc::new(RefCell::new(Index {
            path,
            items,
            updated: Instant::now(),
        }))))
    }

    pub fn all(&self) -> Vec<Receipt> {
        self.0.borrow().items.values().cloned().collect()
    }

    pub fn begin(
        &self,
        t: &Tab,
        direction: Direction,
        local: &Path,
        remote: &str,
    ) -> Result<Option<Receipt>> {
        if !hopterm_ssh::valid_local_path(local) {
            return Err("Unsupported local path. Choose a local folder.");
        }
        let (total, modified, download_sha256) = match direction {
            Direction::Upload => {
                let meta = regular(local)?;
                if meta.is_dir() {
                    return Ok(None);
                }
                if !meta.is_file() {
                    return Err(DIFFERENT);
                }
                (meta.len(), meta.modified().map_err(|_| DIFFERENT)?, None)
            }
            Direction::Download => {
                let (size, seconds) = t
                    .files
                    .download_source(remote)
                    .ok_or("Refresh the source folder before retrying this download.")?;
                check_destination(local)?;
                let time = UNIX_EPOCH
                    .checked_add(Duration::from_secs(seconds))
                    .ok_or("Invalid remote modification time.")?;
                (size, time, Some([0; 32]))
            }
            Direction::Stage | Direction::Relay => return Ok(None),
        };
        let p = t.profile.as_ref().ok_or(TARGET)?;
        let token = Uuid::new_v4();
        let item = Receipt {
            token,
            local: local.to_owned(),
            remote: remote.to_owned(),
            total,
            bytes: 0,
            host: p.address.host.clone(),
            user: p.address.user.clone(),
            port: p.address.port,
            fingerprint: t.key.clone().ok_or(TARGET)?,
            modified,
            download_sha256,
        };
        if !item.valid() || !item.same_session(t) {
            return Err("This file cannot be tracked safely. Check its path and server identity.");
        }
        let mut index = self.0.borrow_mut();
        if index.items.len() >= MAX_TRANSFERS {
            return Err("Review interrupted transfers to make room for new transfers.");
        }
        if index.items.values().any(|old| {
            old.direction() == direction
                && if direction == Direction::Download {
                    old.local == local
                } else {
                    old.matches(p) && old.fingerprint == item.fingerprint && old.remote == remote
                }
        }) {
            return Err(
                "A transfer to this destination is already recorded. Check Tools → Transfers.",
            );
        }
        // Do not dispatch the transfer until the receipt is on disk.
        index.items.insert(token, item.clone());
        if let Err(reason) = index.write() {
            index.items.remove(&token);
            return Err(reason);
        }
        Ok(Some(item))
    }

    // Only a worker checkpoint can move a download offset. Never mix
    // ordinary progress events with a digest from an earlier file prefix.
    pub fn download_checkpoint(&self, id: Uuid, bytes: u64, digest: [u8; 32]) -> Result<()> {
        let mut index = self.0.borrow_mut();
        let item = index.items.get_mut(&id).ok_or(FAILED)?;
        let previous = item.download_sha256.ok_or(FAILED)?;
        if bytes > item.total || (bytes == 0) != (digest == [0; 32]) {
            return Err(FAILED);
        }
        let offset = item.bytes;
        item.bytes = bytes;
        item.download_sha256 = Some(digest);
        if let Err(reason) = index.write() {
            if let Some(item) = index.items.get_mut(&id) {
                item.bytes = offset;
                item.download_sha256 = Some(previous);
            }
            return Err(reason);
        }
        Ok(())
    }

    /// True only when the updated progress was committed to disk.
    pub fn progress(&self, id: Uuid, bytes: u64, force: bool) -> Result<bool> {
        let mut index = self.0.borrow_mut();
        if let Some(item) = index.items.get_mut(&id)
            && item.direction() == Direction::Upload
        {
            item.bytes = bytes.min(item.total);
            if force || index.updated.elapsed() >= Duration::from_secs(3) {
                index.write()?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[cfg(test)]
    pub fn set_last_write_for_test(&self, at: Instant) {
        self.0.borrow_mut().updated = at;
    }

    pub fn forget(&self, id: Uuid) -> Result<()> {
        let mut index = self.0.borrow_mut();
        if let Some(item) = index.items.remove(&id)
            && let Err(e) = index.write()
        {
            index.items.insert(id, item);
            return Err(e);
        }
        Ok(())
    }
}
