//! Shared protection for root-owned key files and per-connection records.
use std::{
    fs::{self, DirBuilder, File},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
pub(crate) fn private_dir(path: impl AsRef<Path>, create: bool) -> Result<(), String> {
    let path = path.as_ref();
    let err = || {
        format!(
            "Expected root-owned directory {} with mode 0700",
            path.display()
        )
    };
    if create
        && let Err(e) = DirBuilder::new().mode(0o700).create(path)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(err());
    }
    let m = fs::symlink_metadata(path).map_err(|_| err())?;
    if !m.is_dir() || m.uid() != 0 || m.mode() & 0o7777 != 0o700 {
        return Err(err());
    }
    Ok(())
}

pub(crate) fn stage(dir: &str) -> Result<tempfile::TempDir, String> {
    let err = "Cannot stage VPN configuration";
    let temp = tempfile::Builder::new()
        .prefix("pair-")
        .rand_bytes(20)
        .tempdir_in(dir)
        .map_err(|_| err)?;
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).map_err(|_| err)?;
    Ok(temp)
}

pub(crate) fn private_file(path: &Path) -> Result<File, String> {
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "Cannot create protected VPN file".into())
}

pub(crate) fn handshake(output: &str, peer: &str, now: u64) -> Result<String, String> {
    let mut fields = output.split_ascii_whitespace();
    let err = "Unexpected WireGuard peer or handshake data";
    if fields.next() != Some(peer) {
        return Err(err.into());
    }
    let stamp = fields
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or(err)?;
    if fields.next().is_some() || stamp > now {
        return Err(err.into());
    }
    Ok(match stamp {
        0 => "Waiting for handshake",
        _ if now - stamp <= 180 => "Connected",
        _ => "WireGuard handshake is stale",
    }
    .into())
}
