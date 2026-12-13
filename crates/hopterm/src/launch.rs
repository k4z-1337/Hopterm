//! One transient directory request per invocation. The workspace owner alone
//! polls this mailbox. No command line, shell text or environment is accepted.
use std::{
    ffi::OsString,
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(3);
const MAX_BYTES: u64 = 256 * 1024;
const MAX_ENTRIES: usize = 64;
const INVALID: &str = "Choose an existing local folder using its absolute path.";
const FAILED: &str = "Cannot send the folder to the running HopTerm window.";
const TIMEOUT: &str = "The running HopTerm window did not acknowledge the folder in time.";
const REJECTED: &str = "The running HopTerm window could not open this folder.";

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false; // Includes directory junctions.
        }
    }
    !meta.is_symlink()
}

pub(super) fn directory(path: &Path) -> bool {
    if !path.is_absolute()
        || path.as_os_str().len() > 65_536
        || path.components().any(|part| part == Component::ParentDir)
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        // A local directory request must not initiate a UNC or device lookup.
        if !matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return false;
        }
    }
    // Inspect only the selected directory, ignoring trailing separators.
    // Its parents may be redirected, e.g. macOS /var or a OneDrive Desktop.
    // Cloud placeholders can be reparse points without being symlinks.
    path.components()
        .collect::<PathBuf>()
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !m.is_symlink())
}

fn mailbox(dir: &Path, create: bool) -> Option<PathBuf> {
    let parent = dir.symlink_metadata().ok()?;
    if !parent.is_dir() || !plain(&parent) {
        return None;
    }
    let root = dir.join("launch-v1");
    if create {
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(e) = builder.create(&root)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return None;
        }
    }
    let meta = root.symlink_metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.uid() != parent.uid() || parent.mode() & 0o022 != 0 {
            return None;
        }
    }
    (meta.is_dir() && plain(&meta)).then_some(root)
}

fn regular(path: &Path) -> Option<fs::Metadata> {
    path.symlink_metadata()
        .ok()
        .filter(|m| m.is_file() && plain(m))
}

fn fresh(meta: &fs::Metadata) -> bool {
    meta.modified()
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < WAIT)
}

fn expired(path: &Path, meta: &fs::Metadata) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("open" | "busy" | "ok" | "failed")
    ) && !fresh(meta)
}

struct Request {
    path: PathBuf,
    _live: File,
}

impl Drop for Request {
    fn drop(&mut self) {
        // Remove in transition order. If delivery has not claimed the request
        // yet, a timeout wins the race and the callback cannot run later.
        for state in ["open", "busy", "ok", "failed"] {
            let _ = fs::remove_file(self.path.with_extension(state));
        }
    }
}

impl Request {
    fn publish(dir: &Path, target: &Path) -> Result<Self, &'static str> {
        if !directory(target) {
            return Err(INVALID);
        }
        let root = mailbox(dir, true).ok_or(FAILED)?;
        let full = || fs::read_dir(&root).map(|list| list.take(MAX_ENTRIES).count() == MAX_ENTRIES);
        if full().map_err(|_| FAILED)? {
            // Senders may have crashed after the window already acknowledged
            // them. Such requests cannot wake the window for cleanup.
            for path in entries(dir) {
                if regular(&path).is_some_and(|meta| expired(&path, &meta)) {
                    let _ = fs::remove_file(path);
                }
            }
            if full().map_err(|_| FAILED)? {
                return Err(FAILED);
            }
        }
        let path = root.join(format!("{}.open", Uuid::new_v4()));
        // Serde's native OsStr representation also preserves non-UTF-8 Unix
        // names and unpaired UTF-16 code units on Windows.
        let data = serde_json::to_vec(target.as_os_str()).map_err(|_| FAILED)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(INVALID);
        }
        let mut file = tempfile::NamedTempFile::new_in(&root).map_err(|_| FAILED)?;
        file.write_all(&data).map_err(|_| FAILED)?;
        file.as_file().try_lock_shared().map_err(|_| FAILED)?;
        let live = file.persist_noclobber(&path).map_err(|_| FAILED)?;
        Ok(Self { path, _live: live })
    }

    fn wait(self, timeout: Duration) -> Result<(), &'static str> {
        let start = Instant::now();
        loop {
            if regular(&self.path.with_extension("ok")).is_some() {
                return Ok(());
            }
            if regular(&self.path.with_extension("failed")).is_some() {
                return Err(REJECTED);
            }
            if start.elapsed() >= timeout {
                return Err(TIMEOUT);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

pub fn send(dir: &Path, target: &Path) -> Result<(), &'static str> {
    Request::publish(dir, target)?.wait(WAIT)
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    mailbox(dir, false)
        .and_then(|root| fs::read_dir(root).ok())
        .into_iter()
        .flatten()
        .take(MAX_ENTRIES)
        .filter_map(Result::ok)
        .map(|item| item.path())
        .filter(|path| {
            path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| {
                s.len() == 36 && Uuid::try_parse(s).is_ok_and(|id| id.get_version_num() == 4)
            })
        })
}

/// Cheap wake-up probe. Only the owner calls poll and opens a tab.
pub fn pending(dir: &Path) -> bool {
    entries(dir)
        .any(|path| path.extension().is_some_and(|e| e == "open") && regular(&path).is_some())
}

fn read_live(path: &Path) -> Option<PathBuf> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW | O_NONBLOCK, including if the entry was replaced.
        #[cfg(target_os = "linux")]
        options.custom_flags(0x20000 | 0x800);
        #[cfg(target_os = "macos")]
        options.custom_flags(0x100 | 0x4);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !plain(&meta) || !meta.is_file() || meta.len() > MAX_BYTES || !fresh(&meta) {
        return None;
    }
    // An abandoned sender releases its shared lock even after a crash.
    if !matches!(file.try_lock(), Err(TryLockError::WouldBlock)) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != meta.len() {
        return None;
    }
    let name: OsString = serde_json::from_slice(&bytes).ok()?;
    Some(PathBuf::from(name))
}

/// One bounded pass, with no waits for the sending process. A rename claims
/// the request once. The sender receives success only after open returns true.
pub fn poll(dir: &Path, mut open: impl FnMut(&Path) -> bool) {
    for path in entries(dir) {
        let Some(meta) = regular(&path) else { continue };
        let state = path.extension().and_then(|s| s.to_str());
        if expired(&path, &meta) {
            let _ = fs::remove_file(&path);
            continue;
        }
        if state != Some("open") {
            continue;
        }
        let busy = path.with_extension("busy");
        if fs::rename(&path, &busy).is_err() {
            continue;
        }
        let opened = read_live(&busy).is_some_and(|target| {
            directory(&target) && regular(&busy).is_some_and(|m| fresh(&m)) && open(&target)
        });
        let _ = fs::rename(
            &busy,
            path.with_extension(if opened { "ok" } else { "failed" }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acknowledgement_follows_one_successful_open() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let folder = dir.join("工具 & café (demo) $x");
        fs::create_dir(&folder).unwrap();
        assert!(!pending(&dir));
        thread::scope(|scope| {
            let sender = scope.spawn(|| send(&dir, &folder));
            let start = Instant::now();
            while !pending(&dir) {
                assert!(start.elapsed() < WAIT);
                thread::sleep(Duration::from_millis(5));
            }
            let mut count = 0;
            poll(&dir, |target| {
                assert_eq!(target, folder);
                assert!(!sender.is_finished());
                count += 1;
                true
            });
            assert_eq!(sender.join().unwrap(), Ok(()));
            assert_eq!(count, 1);
        });
        poll(&dir, |_| panic!("request replayed"));
        assert_eq!(entries(&dir).count(), 0);
    }

    #[test]
    fn cancellation_and_rejected_open_are_not_success() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let cancelled = Request::publish(&dir, &dir).unwrap();
        assert_eq!(cancelled.wait(Duration::ZERO), Err(TIMEOUT));
        poll(&dir, |_| panic!("cancelled request"));
        let rejected = Request::publish(&dir, &dir).unwrap();
        poll(&dir, |_| false);
        assert_eq!(rejected.wait(Duration::ZERO), Err(REJECTED));
        assert_eq!(entries(&dir).count(), 0);
    }

    #[test]
    fn only_existing_absolute_directories_are_delivered() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let file = dir.join("file");
        fs::write(&file, b"untouched").unwrap();
        for bad in [
            PathBuf::from("."),
            file.clone(),
            dir.join("absent"),
            // Windows may normalize ".." away when joining verbatim paths.
            PathBuf::from(format!("{}{}..", dir.display(), std::path::MAIN_SEPARATOR)),
        ] {
            assert_eq!(send(&dir, &bad), Err(INVALID));
        }
        let gone = dir.join("gone");
        fs::create_dir(&gone).unwrap();
        let request = Request::publish(&dir, &gone).unwrap();
        fs::remove_dir(&gone).unwrap();
        poll(&dir, |_| panic!("vanished folder"));
        assert_eq!(request.wait(Duration::ZERO), Err(REJECTED));
        assert_eq!(fs::read(file).unwrap(), b"untouched");
    }

    #[test]
    fn abandoned_acknowledgements_do_not_block_future_launches() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let root = mailbox(&dir, true).unwrap();
        for _ in 0..MAX_ENTRIES {
            File::create_new(root.join(format!("{}.ok", Uuid::new_v4())))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - WAIT * 2)
                .unwrap();
        }
        let request = Request::publish(&dir, &dir).unwrap();
        assert_eq!(entries(&dir).count(), 1);
        poll(&dir, |_| true);
        assert_eq!(request.wait(Duration::ZERO), Ok(()));
    }

    #[test]
    fn stale_or_abandoned_requests_cannot_run() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let stale = Request::publish(&dir, &dir).unwrap();
        stale
            ._live
            .set_modified(std::time::SystemTime::now() - WAIT * 2)
            .unwrap();
        let abandoned = Request::publish(&dir, &dir).unwrap();
        abandoned._live.unlock().unwrap();
        poll(&dir, |_| panic!("dead or stale sender"));
        assert!(!pending(&dir));
        drop((abandoned, stale));
        assert_eq!(entries(&dir).count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_ignored_and_native_bytes_round_trip() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        // APFS requires a Unicode filename. Exercise non-UTF-8 paths on
        // filesystems that accept them and retain link checks on macOS.
        #[cfg(target_os = "linux")]
        let target = {
            use std::os::unix::ffi::OsStringExt;
            dir.join(OsString::from_vec(vec![b'a', 0xff]))
        };
        #[cfg(not(target_os = "linux"))]
        let target = dir.join("本地 文件");
        fs::create_dir(&target).unwrap();
        let alias = dir.join("alias");
        symlink(&target, &alias).unwrap();
        assert_eq!(send(&dir, &alias), Err(INVALID));
        let redirected = alias.join("child");
        fs::create_dir(&redirected).unwrap();
        let request = Request::publish(&dir, &redirected).unwrap();
        poll(&dir, |t| t == redirected);
        assert_eq!(request.wait(Duration::ZERO), Ok(()));
        let request = Request::publish(&dir, &target).unwrap();
        let fake = request
            .path
            .with_file_name(format!("{}.open", Uuid::new_v4()));
        symlink(&request.path, &fake).unwrap();
        poll(&dir, |t| t == target);
        assert_eq!(request.wait(Duration::ZERO), Ok(()));
        assert!(fake.is_symlink());
        assert!(!pending(&dir));
    }
}
