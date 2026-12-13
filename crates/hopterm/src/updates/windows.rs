//! Windows setup and portable packages ship the same binaries. Use the signed
//! ZIP for both so setup never runs again or changes the user's Explorer verbs.
use super::Target;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::OnceLock,
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY},
};

const EXE: &str = "hopterm.exe";
const MCP: &str = "hopterm-mcp.exe";
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
const HEADER: &[u8] =
    b"HopTerm third-party notices\n===========================\n\nTarget: x86_64-pc-windows-msvc\n";
const INSTALL: &str = "HopTerm.install";
const OWNER: &str = "Owner=io.github.mclol0.hopterm";
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\HopTerm";
const PREVIOUS: &str = ".hopterm-previous";
const COMMITTED: &str = "io.github.mclol0.hopterm.complete";
const PACKAGE: &str = "Expected the complete Windows x64 HopTerm release package.";
const WRITE: &str =
    "Cannot update this folder. Check permissions and close other copies of HopTerm.";
const RECOVER: &str = "The old files are in .hopterm-previous. Restore them before updating again.";

fn plain(path: &Path, directory: bool) -> bool {
    path.symlink_metadata().is_ok_and(|m| {
        // FILE_ATTRIBUTE_REPARSE_POINT includes junctions as well as symlinks.
        m.file_attributes() & 0x400 == 0 && if directory { m.is_dir() } else { m.is_file() }
    })
}

fn notices(path: &Path) -> bool {
    let mut header = [0; HEADER.len()];
    plain(path, false)
        && File::open(path)
            .and_then(|mut f| f.read_exact(&mut header))
            .is_ok()
        && header == HEADER
}

fn packaged(root: &Path) -> bool {
    root.is_absolute()
        && matches!(root.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && root.ancestors().all(|path| plain(path, true))
        && plain(&root.join(EXE), false)
        && plain(&root.join(MCP), false)
        && notices(&root.join(NOTICES))
}

struct Installation {
    root: PathBuf,
    original: (u64, u64, u64),
}

fn identity(path: &Path) -> Option<(u64, u64, u64)> {
    let m = path.symlink_metadata().ok()?;
    Some((m.creation_time(), m.last_write_time(), m.file_size()))
}

fn location() -> Option<&'static Installation> {
    static ROOT: OnceLock<Option<Installation>> = OnceLock::new();
    ROOT.get_or_init(|| {
        if !cfg!(all(
            target_arch = "x86_64",
            target_env = "msvc",
            not(debug_assertions)
        )) {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let root = exe.parent()?;
        if !exe.file_name()?.eq_ignore_ascii_case(EXE) || !packaged(root) {
            return None;
        }
        let previous = root.join(PREVIOUS);
        cleanup(&previous);
        // An uncommitted backup can contain the only remaining copy of
        // a file. Require a manual recovery before offering another swap.
        if previous.try_exists().ok()? && !plain(&previous.join(COMMITTED), false) {
            return None;
        }
        Some(Installation {
            root: root.to_owned(),
            original: identity(&exe)?,
        })
    })
    .as_ref()
}

pub(super) fn target() -> Option<Target> {
    location().map(|_| Target::WindowsZip)
}

pub(super) fn apply(target: Target, asset: File, version: &str) -> Result<(), &'static str> {
    let app = location().ok_or(PACKAGE)?;
    let root = &app.root;
    if target != Target::WindowsZip || !packaged(root) {
        return Err(PACKAGE);
    }
    let registration = installed(root)?;
    let stage = tempfile::Builder::new()
        .prefix(".hopterm-update-")
        .tempdir_in(root)
        .map_err(|_| WRITE)?;
    unpack(asset, stage.path(), version)?;
    let mut files = vec![MCP, NOTICES];
    if registration.is_some() {
        let marker = format!("[HopTerm]\r\n{OWNER}\r\nVersion={version}\r\n");
        File::create_new(stage.path().join(INSTALL))
            .and_then(|mut f| f.write_all(marker.as_bytes()).and_then(|_| f.sync_all()))
            .map_err(|_| WRITE)?;
        files.push(INSTALL);
    }
    // Replace the entry point last. A fresh launch sees all its companions.
    files.push(EXE);
    if identity(&root.join(EXE)) != Some(app.original) {
        return Err("HopTerm changed on disk. Reopen it and check for updates.");
    }
    replace(root, stage.path(), &files, || {
        if let Some(key) = registration {
            key.set_value("DisplayVersion", &version)?;
        }
        Ok(())
    })
}

// Only an NSIS installation at its registered location may touch HKCU. An
// extracted ZIP, even if run alongside setup, never changes the registry.
fn installed(root: &Path) -> Result<Option<RegKey>, &'static str> {
    let marker = root.join(INSTALL);
    if !marker.try_exists().map_err(|_| WRITE)? {
        return Ok(None);
    }
    if !plain(&marker, false)
        || !plain(&root.join("Uninstall.exe"), false)
        || marker.metadata().map_err(|_| WRITE)?.len() > 1024
    {
        return Err(PACKAGE);
    }
    let text = fs::read_to_string(marker).map_err(|_| PACKAGE)?;
    let mut lines = text.lines();
    if lines.next() != Some("[HopTerm]") || lines.next() != Some(OWNER) {
        return Err(PACKAGE);
    }
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(UNINSTALL, KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY)
        .map_err(|_| WRITE)?;
    let location: String = key.get_value("InstallLocation").map_err(|_| PACKAGE)?;
    if !root.as_os_str().eq_ignore_ascii_case(&location) {
        return Err(PACKAGE);
    }
    Ok(Some(key))
}

fn unpack(asset: File, stage: &Path, version: &str) -> Result<(), &'static str> {
    // Keep reading the verified handle even if its path changes.
    let mut zip = zip::ZipArchive::new(asset).map_err(|_| PACKAGE)?;
    let name = Target::WindowsZip.filename(version);
    let root = name.strip_suffix(".zip").ok_or(PACKAGE)?;
    // No archive-supplied path is ever used for filesystem access.
    for name in [EXE, MCP, NOTICES] {
        let entry = format!("{root}/{name}");
        let file = zip.by_name(&entry).map_err(|_| PACKAGE)?;
        let size = file.size();
        if file.name_raw() != entry.as_bytes()
            || !file.is_file()
            || file.is_symlink()
            || !(1..=256 * 1024 * 1024).contains(&size)
        {
            return Err(PACKAGE);
        }
        let path = stage.join(name);
        let mut output = File::create_new(&path).map_err(|_| WRITE)?;
        if io::copy(&mut file.take(size + 1), &mut output).map_err(|_| PACKAGE)? != size {
            return Err(PACKAGE);
        }
        output.sync_all().map_err(|_| WRITE)?;
        drop(output);
        if name == NOTICES {
            if !notices(&path) {
                return Err(PACKAGE);
            }
        } else if !windows_x64(&path).unwrap_or(false) {
            return Err(PACKAGE);
        }
    }
    Ok(())
}

// A filename is insufficient to distinguish a mislabeled x86 or ARM build.
fn windows_x64(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..].try_into().unwrap());
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe)?;
    Ok(&dos[..2] == b"MZ"
        && &pe[..6] == b"PE\0\0\x64\x86"
        && pe[22] & 2 != 0
        && pe[23] & 0x20 == 0
        && pe[24..] == [0x0b, 0x02])
}

// Windows lets a running image be renamed on the same volume but prevents
// deleting it. Keep the original files until every swap and HKCU write succeeds.
fn replace(
    root: &Path,
    stage: &Path,
    files: &[&str],
    finish: impl FnOnce() -> io::Result<()>,
) -> Result<(), &'static str> {
    let previous = root.join(PREVIOUS);
    // The previous MCP process may have closed since this launch.
    cleanup(&previous);
    fs::create_dir(&previous).map_err(|_| WRITE)?;
    let mut saved = Vec::new();
    let result = (|| {
        for name in files {
            let live = root.join(name);
            let old = previous.join(name);
            fs::rename(&live, &old)?;
            saved.push((old, live.clone()));
            fs::rename(stage.join(name), live)?;
        }
        finish()
    })();
    if result.is_err() {
        let mut restored = true;
        for (old, live) in saved.into_iter().rev() {
            restored &= fs::rename(old, live).is_ok();
        }
        let _ = fs::remove_dir(previous);
        return Err(if restored { WRITE } else { RECOVER });
    }
    if File::create_new(previous.join(COMMITTED)).is_ok() {
        cleanup(&previous);
    }
    Ok(())
}

// Retry once the previous process has exited. Never recurse into user data or
// remove incomplete rollback copies, even following a crash during installation.
fn cleanup(previous: &Path) {
    let marker = previous.join(COMMITTED);
    if !plain(previous, true) || !plain(&marker, false) {
        return;
    }
    let mut done = true;
    for name in [EXE, MCP, NOTICES, INSTALL] {
        let old = previous.join(name);
        if plain(&old, false) {
            done &= fs::remove_file(old).is_ok();
        }
    }
    if done {
        let _ = fs::remove_file(marker);
        let _ = fs::remove_dir(previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    #[ignore = "requires the freshly packaged desktop archive"]
    fn native_update_payload() {
        let version = env!("CARGO_PKG_VERSION");
        let package = Path::new("../../dist").join(Target::WindowsZip.filename(version));
        let stage = tempfile::tempdir().unwrap();
        unpack(File::open(package).unwrap(), stage.path(), version).unwrap();
        assert!(packaged(stage.path()));
    }

    // Just the parts of a PE image checked by the updater. Never executed.
    fn fixture(root: &Path, machine: u16, symlink: bool) -> PathBuf {
        let mut pe = [0; 90];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..66].copy_from_slice(b"PE");
        pe[68..70].copy_from_slice(&machine.to_le_bytes());
        pe[86] = 2;
        pe[88..].copy_from_slice(&[11, 2]);
        let asset = root.join("update.zip");
        let mut zip = ZipWriter::new(File::create_new(&asset).unwrap());
        let options = SimpleFileOptions::default();
        for name in [EXE, MCP, NOTICES] {
            let entry = format!("hopterm-v1.2.1-x86_64-pc-windows-msvc/{name}");
            if symlink && name == MCP {
                zip.add_symlink(entry, "../other", options).unwrap();
            } else {
                zip.start_file(entry, options).unwrap();
                zip.write_all(if name == NOTICES { HEADER } else { &pe })
                    .unwrap();
            }
        }
        zip.start_file("../escaped", options).unwrap();
        zip.write_all(b"ignored").unwrap();
        zip.finish().unwrap();
        asset
    }

    #[test]
    fn only_exact_package_members_are_extracted() {
        let dir = tempfile::tempdir().unwrap();
        let asset = fixture(dir.path(), 0x8664, false);
        let stage = tempfile::tempdir_in(dir.path()).unwrap();
        assert!(unpack(File::open(&asset).unwrap(), stage.path(), "1.2.0").is_err());
        let verified = File::open(&asset).unwrap();
        fs::rename(&asset, dir.path().join("moved.zip")).unwrap();
        fs::write(&asset, b"unverified replacement").unwrap();
        unpack(verified, stage.path(), "1.2.1").unwrap();
        assert!(!dir.path().join("escaped").exists());
        assert!(packaged(stage.path()));
        assert!(installed(stage.path()).unwrap().is_none());
        fs::write(stage.path().join(NOTICES), b"some other app").unwrap();
        assert!(!packaged(stage.path()));
    }

    #[test]
    fn wrong_architecture_or_symlink_cannot_install() {
        for (machine, symlink) in [(0xaa64, false), (0x14c, false), (0x8664, true)] {
            let dir = tempfile::tempdir().unwrap();
            let asset = fixture(dir.path(), machine, symlink);
            let stage = tempfile::tempdir_in(dir.path()).unwrap();
            assert!(unpack(File::open(asset).unwrap(), stage.path(), "1.2.1").is_err());
            assert!(!stage.path().join("other").exists());
        }
    }

    #[test]
    fn rollback_restores_all_files_on_lock_or_registration_error() {
        for locked in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let stage = tempfile::tempdir_in(root.path()).unwrap();
            let files = [MCP, NOTICES, INSTALL, EXE];
            for name in files {
                fs::write(root.path().join(name), b"old").unwrap();
                fs::write(stage.path().join(name), b"new").unwrap();
            }
            let lock = locked.then(|| {
                File::options()
                    .read(true)
                    .share_mode(0)
                    .open(root.path().join(EXE))
                    .unwrap()
            });
            let result = replace(root.path(), stage.path(), &files, || {
                assert!(!locked);
                Err(io::ErrorKind::PermissionDenied.into())
            });
            drop(lock);
            assert_eq!(result, Err(WRITE));
            assert!(!root.path().join(PREVIOUS).exists());
            for name in files {
                assert_eq!(fs::read(root.path().join(name)).unwrap(), b"old");
            }
        }
    }

    #[test]
    fn deferred_cleanup_requires_commit_and_preserves_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join(EXE);
        let extra = dir.path().join("user.txt");
        fs::write(&old, b"old desktop").unwrap();
        fs::write(&extra, b"user").unwrap();
        cleanup(dir.path());
        assert!(old.exists());
        File::create_new(dir.path().join(COMMITTED)).unwrap();
        let lock = File::options().read(true).share_mode(1).open(&old).unwrap();
        cleanup(dir.path());
        assert!(old.exists());
        drop(lock);
        cleanup(dir.path());
        assert!(!old.exists());
        assert_eq!(fs::read(extra).unwrap(), b"user");
    }
}
