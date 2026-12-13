//! Install an authenticated release from a private directory on the destination volume.
use super::Target;
use flate2::read::GzDecoder;
use rustix::fs::{Access, AtFlags, CWD, RenameFlags, accessat, renameat_with};
use rustix::process::{geteuid, getuid};
use std::fs::{self, File, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const APP: &str = "HopTerm.app";
const MAC_EXE: &str = "HopTerm.app/Contents/MacOS/hopterm";
const BUNDLE: &[&str] = &[
    MAC_EXE,
    "HopTerm.app/Contents/Info.plist",
    "HopTerm.app/Contents/Resources/HopTerm.icns",
    "HopTerm.app/Contents/_CodeSignature/CodeResources",
];
// Directories and the exact number of children in the packaged macOS app.
const BUNDLE_DIRS: &[(&str, usize)] = &[
    (APP, 1),
    ("HopTerm.app/Contents", 4),
    ("HopTerm.app/Contents/MacOS", 1),
    ("HopTerm.app/Contents/Resources", 1),
    ("HopTerm.app/Contents/_CodeSignature", 1),
];
const DESKTOP: &str = "hopterm";
const MCP: &str = "hopterm-mcp";
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
const CHANGED: &str = "HopTerm moved or changed. Reopen it and check for updates.";

#[derive(PartialEq, Eq)]
struct Installation {
    target: Target,
    root: PathBuf,
    identity: (u64, u64),
    portable: bool,
}

// Keep the identity from the check so a stale second window cannot overwrite an upgrade.
static ORIGINAL: OnceLock<Option<Installation>> = OnceLock::new();

pub(super) fn target() -> Option<Target> {
    ORIGINAL
        .get_or_init(installed)
        .as_ref()
        .map(|app| app.target)
}

fn installed() -> Option<Installation> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let meta = exe.metadata().ok()?;
    let identity = (meta.dev(), meta.ino());
    let (target, relative) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") if cfg!(target_env = "gnu") => {
            if exe == Path::new("/usr/bin/hopterm") {
                // Never modify files managed by the system package manager.
                return Some(Installation {
                    target: Target::LinuxDeb,
                    root: exe.parent()?.to_owned(),
                    identity,
                    portable: false,
                });
            }
            (Target::LinuxTar, DESKTOP)
        }
        ("macos", "aarch64") => (Target::MacArm, MAC_EXE),
        ("macos", "x86_64") => (Target::MacIntel, MAC_EXE),
        _ => return None,
    };
    if !exe.ends_with(relative) || geteuid().is_root() || geteuid() != getuid() {
        return None;
    }
    let root = exe
        .ancestors()
        .nth(Path::new(relative).components().count())?;
    let parent = root.metadata().ok()?;
    let own = parent.uid() == geteuid().as_raw() && parent.mode() & 0o022 == 0;
    let applications = cfg!(target_os = "macos")
        && root == Path::new("/Applications")
        && parent.uid() == 0
        && parent.mode() & 0o002 == 0;
    if !(own || applications) || !owned_file(&exe) || !native_file(&exe, target) {
        return None;
    }
    accessat(
        CWD,
        root,
        Access::WRITE_OK | Access::EXEC_OK,
        AtFlags::empty(),
    )
    .ok()?;
    let portable = own && portable_companions(root, target);
    if target == Target::LinuxTar {
        if !portable {
            return None;
        }
    } else if !known_bundle(root) {
        return None;
    }
    Some(Installation {
        target,
        root: root.into(),
        identity,
        portable,
    })
}

fn owned_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| {
        meta.is_file() && meta.uid() == geteuid().as_raw() && meta.mode() & 0o6022 == 0
    })
}

// Never overwrite a generic THIRD-PARTY-NOTICES.txt in a shared tools folder.
// Require the exact HopTerm header emitted by scripts/notices.py for this CPU.
fn portable_companions(root: &Path, target: Target) -> bool {
    let notices = root.join(NOTICES);
    let mcp = root.join(MCP);
    owned_file(&notices)
        && owned_file(&mcp)
        && matches_notices(&notices, target)
        && native_file(&mcp, target)
}

fn matches_notices(path: &Path, target: Target) -> bool {
    let Some(triple) = target.suffix().strip_suffix(".tar.gz") else {
        return false;
    };
    let expected =
        format!("HopTerm third-party notices\n===========================\n\nTarget: {triple}\n\n");
    let mut header = vec![0; expected.len()];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok()
        && header == expected.as_bytes()
}

// A directory exchange removes the previous bundle. Leave customized bundles alone.
fn known_bundle(root: &Path) -> bool {
    BUNDLE_DIRS.iter().all(|&(name, count)| {
        let path = root.join(name);
        path.symlink_metadata().is_ok_and(|meta| {
            meta.is_dir() && meta.uid() == geteuid().as_raw() && meta.mode() & 0o022 == 0
        }) && fs::read_dir(path).is_ok_and(|entries| entries.count() == count)
    }) && BUNDLE.iter().all(|name| owned_file(&root.join(name)))
}

pub(super) fn apply(target: Target, asset: File, version: &str) -> Result<(), &'static str> {
    let app = ORIGINAL.get().and_then(Option::as_ref).ok_or(CHANGED)?;
    if target != app.target || target == Target::LinuxDeb || installed().as_ref() != Some(app) {
        return Err(CHANGED);
    }
    let stage = tempfile::Builder::new()
        .prefix(".hopterm-update-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(&app.root)
        .map_err(|_| "HopTerm needs a writable installation folder to update.")?;
    extract(target, asset, version, stage.path())
        .map_err(|_| "The update archive failed its platform or file checks.")?;
    #[cfg(target_os = "macos")]
    if !std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(stage.path().join(APP))
        .status()
        .is_ok_and(|status| status.success())
    {
        return Err("The app bundle failed macOS signature verification.");
    }

    let lock = File::open(std::env::current_exe().map_err(|_| CHANGED)?).map_err(|_| CHANGED)?;
    lock.try_lock()
        .map_err(|_| "Another HopTerm instance is updating.")?;
    if installed().as_ref() != Some(app) {
        return Err(CHANGED);
    }
    let mut names = Vec::new();
    if app.portable {
        names.extend([NOTICES, MCP]);
    }
    names.push(if target == Target::LinuxTar {
        DESKTOP
    } else {
        APP
    });
    exchange(&app.root, stage, &names)
}

// Both renameat2 (Linux) and renameatx_np (macOS) can swap two existing entries
// atomically. Keep the previous copies in staging until the desktop is in place.
fn exchange(root: &Path, stage: tempfile::TempDir, names: &[&str]) -> Result<(), &'static str> {
    let current = File::open(root).map_err(|_| CHANGED)?;
    let next = File::open(stage.path()).map_err(|_| CHANGED)?;
    let swap = |name: &str| renameat_with(&next, name, &current, name, RenameFlags::EXCHANGE);
    for (index, name) in names.iter().enumerate() {
        if swap(name).is_err() {
            let mut restored = true;
            for previous in names[..index].iter().rev() {
                restored &= swap(previous).is_ok();
            }
            if !restored {
                // Preserve any old files that could not be restored.
                let _ = stage.keep();
                return Err("Rollback incomplete. Reinstall HopTerm from GitHub Releases.");
            }
            return Err("The installation could not be replaced. Install the update manually.");
        }
    }
    Ok(())
}

fn extract(target: Target, reader: impl Read, version: &str, stage: &Path) -> io::Result<()> {
    let name = target.filename(version);
    let root = name
        .strip_suffix(".tar.gz")
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut files = vec![MCP, NOTICES];
    if target == Target::LinuxTar {
        files.push(DESKTOP);
    } else {
        files.extend_from_slice(BUNDLE);
        for &(name, _) in BUNDLE_DIRS {
            let dir = stage.join(name);
            fs::create_dir(&dir)?;
            fs::set_permissions(dir, Permissions::from_mode(0o755))?;
        }
    }
    let mut archive = tar::Archive::new(GzDecoder::new(reader).take(256 * 1024 * 1024));
    for (index, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path = entry.path_bytes();
        let path = std::str::from_utf8(&path).map_err(|_| io::ErrorKind::InvalidData)?;
        let mut parts = path.trim_end_matches('/').split('/');
        if index >= 256
            || !(kind.is_dir() || kind.is_file())
            || parts.next() != Some(root)
            || parts.any(|p| matches!(p, "" | "." | "..") || p.contains('\\'))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if kind.is_dir() {
            continue;
        }
        let (_, relative) = path.split_once('/').ok_or(io::ErrorKind::InvalidData)?;
        // Never use a path, permissions, ownership or links supplied by tar.
        let Some(&file) = files.iter().find(|&&file| file == relative) else {
            if relative.starts_with("HopTerm.app/") {
                return Err(io::ErrorKind::InvalidData.into());
            }
            continue;
        };
        let path = stage.join(file);
        let mut out = File::create_new(&path)?;
        if entry.size() == 0 || io::copy(&mut entry, &mut out)? != entry.size() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if matches!(file, DESKTOP | MAC_EXE | MCP) {
            if !native_file(&path, target) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            out.set_permissions(Permissions::from_mode(0o755))?;
        } else {
            out.set_permissions(Permissions::from_mode(0o644))?;
        }
        out.sync_all()?;
    }
    let mut input = archive.into_inner();
    io::copy(&mut input, &mut io::sink())?;
    if input.limit() == 0
        || files.iter().any(|name| !stage.join(name).is_file())
        || !matches_notices(&stage.join(NOTICES), target)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn native_file(path: &Path, target: Target) -> bool {
    let mut header = [0; 20];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok()
        && native_binary(target, &header)
}

fn native_binary(target: Target, header: &[u8; 20]) -> bool {
    match target {
        Target::LinuxTar => header.starts_with(b"\x7fELF\x02\x01") && header[18..] == [62, 0],
        Target::MacArm => header.starts_with(b"\xcf\xfa\xed\xfe\x0c\0\0\x01"),
        Target::MacIntel => header.starts_with(b"\xcf\xfa\xed\xfe\x07\0\0\x01"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, EntryType, Header};
    use tempfile::tempdir;

    #[test]
    #[ignore = "requires the freshly packaged desktop archive"]
    fn native_update_payload() {
        let version = env!("CARGO_PKG_VERSION");
        let target = Target::manual().unwrap();
        let package = Path::new("../../dist").join(target.filename(version));
        let stage = tempdir().unwrap();
        extract(target, File::open(package).unwrap(), version, stage.path()).unwrap();
        assert!(portable_companions(stage.path(), target));
        #[cfg(target_os = "macos")]
        {
            assert!(known_bundle(stage.path()));
            assert!(
                std::process::Command::new("/usr/bin/codesign")
                    .args(["--verify", "--strict"])
                    .arg(stage.path().join(APP))
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }

    const ELF: &[u8] = b"\x7fELF\x02\x01____________\x3e\x00";
    const LINUX_NOTICES: &[u8] = b"HopTerm third-party notices\n===========================\n\nTarget: x86_64-unknown-linux-gnu\n\nExample";

    fn package(target: Target, entries: &[(&str, EntryType)]) -> Vec<u8> {
        let name = target.filename("1.2.3");
        let root = name.strip_suffix(".tar.gz").unwrap();
        let mut archive = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for &(file, kind) in entries {
            let mut header = Header::new_gnu();
            let name = format!("{root}/{file}");
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(kind);
            header.set_mode(0o6777);
            let contents = if file == NOTICES { LINUX_NOTICES } else { ELF };
            header.set_size(contents.len() as u64);
            header.set_cksum();
            archive.append(&header, contents).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn leave_unrelated_or_incompatible_portable_files_alone() {
        let root = tempdir().unwrap();
        let mcp = root.path().join(MCP);
        let notices = root.path().join(NOTICES);
        fs::write(&mcp, ELF).unwrap();
        fs::set_permissions(&mcp, Permissions::from_mode(0o755)).unwrap();
        fs::write(&notices, LINUX_NOTICES).unwrap();
        fs::set_permissions(&notices, Permissions::from_mode(0o644)).unwrap();
        assert!(portable_companions(root.path(), Target::LinuxTar));
        assert!(!matches_notices(&notices, Target::MacIntel));
        fs::write(&notices, b"Other app's notices").unwrap();
        assert!(!portable_companions(root.path(), Target::LinuxTar));
        fs::write(&notices, LINUX_NOTICES).unwrap();
        fs::write(&mcp, b"Unrelated tool, not an ELF executable").unwrap();
        assert!(!portable_companions(root.path(), Target::LinuxTar));
        fs::remove_file(&mcp).unwrap();
        let other = root.path().join("other");
        fs::write(&other, ELF).unwrap();
        std::os::unix::fs::symlink(&other, &mcp).unwrap();
        assert!(!portable_companions(root.path(), Target::LinuxTar));
    }

    #[test]
    fn extract_only_packaged_files_and_set_safe_permissions() {
        let stage = tempdir().unwrap();
        let entries = [DESKTOP, MCP, NOTICES, "README.md"].map(|name| (name, EntryType::Regular));
        let bytes = package(Target::LinuxTar, &entries);
        extract(Target::LinuxTar, bytes.as_slice(), "1.2.3", stage.path()).unwrap();
        assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 3);
        for (name, mode) in [(MCP, 0o755), (DESKTOP, 0o755), (NOTICES, 0o644)] {
            assert_eq!(
                fs::metadata(stage.path().join(name)).unwrap().mode() & 0o7777,
                mode
            );
        }
    }

    #[test]
    fn reject_links_traversal_duplicates_missing_files_and_incorrect_versions() {
        let valid = [DESKTOP, MCP, NOTICES].map(|name| (name, EntryType::Regular));
        let rejected = |entries: &[(&str, EntryType)], version: &str| {
            let stage = tempdir().unwrap();
            let bytes = package(Target::LinuxTar, entries);
            assert!(extract(Target::LinuxTar, bytes.as_slice(), version, stage.path()).is_err());
        };
        rejected(&valid[..2], "1.2.3");
        rejected(&valid, "1.2.4");
        for bad in [
            ("docs/link", EntryType::Symlink),
            ("docs/link", EntryType::Link),
            ("../escape", EntryType::Regular),
            (MCP, EntryType::Regular),
        ] {
            let mut entries = valid.to_vec();
            entries.push(bad);
            rejected(&entries, "1.2.3");
        }
    }

    #[test]
    fn reject_mislabeled_macos_executables() {
        let mut header = [0; 20];
        header[..8].copy_from_slice(b"\xcf\xfa\xed\xfe\x0c\0\0\x01");
        assert!(native_binary(Target::MacArm, &header));
        assert!(!native_binary(Target::MacIntel, &header));
        header[4] = 7;
        assert!(native_binary(Target::MacIntel, &header));
        assert!(!native_binary(Target::MacArm, &header));
        assert!(!native_binary(Target::LinuxTar, &header));
    }

    #[test]
    fn only_exchange_complete_unmodified_macos_bundles() {
        let root = tempdir().unwrap();
        let stage = tempfile::tempdir_in(root.path()).unwrap();
        for (base, value) in [(root.path(), b"old"), (stage.path(), b"new")] {
            for &(name, _) in BUNDLE_DIRS {
                let dir = base.join(name);
                fs::create_dir(&dir).unwrap();
                fs::set_permissions(dir, Permissions::from_mode(0o755)).unwrap();
            }
            for name in BUNDLE {
                let path = base.join(name);
                fs::write(&path, value).unwrap();
                fs::set_permissions(path, Permissions::from_mode(0o644)).unwrap();
            }
            assert!(known_bundle(base));
        }
        exchange(root.path(), stage, &[APP]).unwrap();
        assert_eq!(fs::read(root.path().join(MAC_EXE)).unwrap(), b"new");
        let extra = root.path().join(APP).join("custom");
        fs::write(extra, b"preserve").unwrap();
        assert!(!known_bundle(root.path()));
    }

    #[test]
    fn failed_desktop_swap_restores_the_existing_portable_files() {
        let root = tempdir().unwrap();
        let stage = tempfile::tempdir_in(root.path()).unwrap();
        for name in [MCP, NOTICES] {
            fs::write(root.path().join(name), b"old").unwrap();
            fs::write(stage.path().join(name), b"new").unwrap();
        }
        fs::write(root.path().join(DESKTOP), b"running").unwrap();
        assert!(exchange(root.path(), stage, &[NOTICES, MCP, DESKTOP]).is_err());
        assert_eq!(fs::read(root.path().join(MCP)).unwrap(), b"old");
        assert_eq!(fs::read(root.path().join(NOTICES)).unwrap(), b"old");
        assert_eq!(fs::read(root.path().join(DESKTOP)).unwrap(), b"running");
    }
}
