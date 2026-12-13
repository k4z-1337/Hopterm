//! Local tab layout only. The workspace lock gives the app one writer.
use super::Layout;
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::Path,
};

const NAME: &str = "resume-v1.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const INVALID: &str = "Cannot read the saved layout. Check resume-v1.json before trying again. The file was preserved.";
const FAILED: &str = "Cannot save the tab layout. Check free space and workspace permissions.";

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

pub(super) fn read(dir: &Path) -> Result<Option<Layout>, &'static str> {
    let Some(data) = read_bytes(dir, NAME)? else {
        return Ok(None);
    };
    let layout: Layout = serde_json::from_slice(&data).map_err(|_| INVALID)?;
    if !layout.valid() {
        return Err(INVALID);
    }
    Ok(Some(layout))
}

pub(super) fn read_bytes(dir: &Path, name: &str) -> Result<Option<Vec<u8>>, &'static str> {
    let parent = dir.symlink_metadata().map_err(|_| INVALID)?;
    if !plain(&parent) || !parent.is_dir() {
        return Err(INVALID);
    }
    let path = dir.join(name);
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(meta) if plain(&meta) && meta.is_file() && meta.len() <= MAX_BYTES => {}
        _ => return Err(INVALID),
    }
    let mut options = File::options();
    options.read(true);
    // Don't follow a symlink or block on a pipe substituted after inspection.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        options.custom_flags(0x20000 | 0x800); // O_NOFOLLOW | O_NONBLOCK
        #[cfg(target_os = "macos")]
        options.custom_flags(0x100 | 0x4);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(|_| INVALID)?;
    let meta = file.metadata().map_err(|_| INVALID)?;
    if !plain(&meta) || !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(INVALID);
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| INVALID)?;
    if data.len() as u64 != meta.len() {
        return Err(INVALID);
    }
    Ok(Some(data))
}

pub(super) fn write(dir: &Path, layout: &Layout) -> Result<(), &'static str> {
    if !layout.valid() {
        return Err("This tab layout cannot be saved.");
    }
    let bytes = serde_json::to_vec(layout).map_err(|_| FAILED)?;
    let existed = read(dir)?.is_some();
    write_bytes(dir, NAME, &bytes, existed)
}

pub(super) fn write_bytes(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    existed: bool,
) -> Result<(), &'static str> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The tab layout exceeds 4 MiB.");
    }
    // Same volume for atomic replacement. tempfile defaults to 0600 on Unix.
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| FAILED)?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| FAILED)?;
    let path = dir.join(name);
    if existed {
        temp.persist(path).map_err(|_| FAILED)?;
    } else {
        temp.persist_noclobber(path).map_err(|_| FAILED)?;
    }
    Ok(())
}

pub(super) fn clear(dir: &Path) -> Result<(), &'static str> {
    if read(dir)?.is_some() {
        fs::remove_file(dir.join(NAME)).map_err(|_| "Cannot remove the saved tab layout.")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absence_disables_restore_and_updates_replace_one_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(read(root).unwrap().is_none());
        write(root, &Layout::default()).unwrap();
        let layout = Layout {
            sidebar: true,
            ..Layout::default()
        };
        write(root, &layout).unwrap();
        assert!(read(root).unwrap().as_ref() == Some(&layout));
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = root.join(NAME).metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
        clear(root).unwrap();
        clear(root).unwrap();
        assert!(read(root).unwrap().is_none());
    }

    #[test]
    fn reject_invalid_layouts_and_preserve_unreadable_or_unsupported_data() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(NAME);
        let invalid = Layout {
            active: usize::MAX,
            ..Layout::default()
        };
        assert!(write(root, &invalid).is_err());
        assert!(!path.exists());
        for bytes in [
            b"{".to_vec(),
            serde_json::to_vec(&invalid).unwrap(),
            vec![b' '; MAX_BYTES as usize + 1],
        ] {
            fs::write(&path, &bytes).unwrap();
            assert!(read(root).is_err());
            assert!(write(root, &Layout::default()).is_err());
            assert!(clear(root).is_err());
            assert!(fs::read(&path).unwrap() == bytes);
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuse_links_to_valid_layouts_and_dangling_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let original = root.join("original.json");
        std::os::unix::fs::symlink(&original, root.join(NAME)).unwrap();
        for exists in [false, true] {
            if exists {
                fs::write(&original, serde_json::to_vec(&Layout::default()).unwrap()).unwrap();
            }
            assert!(read(root).is_err());
            assert!(write(root, &Layout::default()).is_err());
            assert!(clear(root).is_err());
            assert!(root.join(NAME).is_symlink());
            assert_eq!(original.exists(), exists);
        }
    }
}
