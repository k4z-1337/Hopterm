//! Client-side encrypted snapshots, with a synchronous API for desktop workers.
//! The caller owns serialization, consent and wiping its input and restored bytes.
//! Remote storage uses a dedicated SSH channel or a loopback-only tunnel.

mod crypto;
mod wire;

#[cfg(feature = "server")]
#[doc(hidden)]
pub mod server;
#[cfg(feature = "direct")]
pub use server::direct;

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub const DEFAULT_PORT: u16 = 8741;
pub const MAX_PLAINTEXT: usize = 4 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

/// Independent of any device vault or service token. Store a separate copy.
pub fn generate_recovery_code() -> Result<String> {
    crypto::generate(crypto::RECOVERY)
}

/// Checks encoding and checksum. Only a successful restore proves key ownership.
pub fn validate_recovery_code(code: &str) -> Result<()> {
    crypto::decode(code, crypto::RECOVERY).map(drop)
}

/// Create a new encrypted file. Never truncate an existing file.
pub fn save_file(path: &Path, code: &str, data: &[u8]) -> Result<()> {
    let bytes = crypto::seal(code, 0, data)?;
    write_new(path, &bytes)?;
    let restored = Zeroizing::new(load_file(path, code)?);
    if restored.as_slice() != data {
        return Err("The saved backup did not pass verification.");
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => "File already exists. Choose a new name.",
        _ => "Cannot create the backup file.",
    })?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "Backup write failed. Discard the incomplete file.")
}

/// Authenticate before returning any plaintext. Also accepts server exports.
pub fn load_file(path: &Path, code: &str) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path).map_err(|_| "Cannot inspect the backup file.")?;
    if !meta.is_file() || meta.len() > crypto::MAX_BYTES as u64 {
        return Err("Select a regular HopTerm backup file up to 4 MiB plus its header.");
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(crypto::MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "Cannot read the backup file.")?;
    crypto::open(code, None, &bytes)
}

/// Append at the next revision, then fetch and authenticate the saved bytes.
pub fn upload(port: u16, token: &str, code: &str, data: &[u8]) -> Result<u64> {
    upload_via(|| wire::loopback(port), token, code, data)
}

/// Call `open` twice on the same trusted, timeout-bounded transport. The second
/// channel reads back exactly the revision written on the first.
pub fn upload_via<S: Read + Write>(
    mut open: impl FnMut() -> Result<S>,
    token: &str,
    code: &str,
    data: &[u8],
) -> Result<u64> {
    validate_recovery_code(code)?;
    crypto::check_size(data)?;
    let mut io = wire::connect(&mut open, token, wire::PUT)?;
    let revision = wire::read_revision(&mut io)?;
    let bytes = crypto::seal(code, revision, data)?;
    wire::send_blob(&mut io, &bytes)?;
    wire::status(&mut io)?;
    drop(io);
    let restored = Zeroizing::new(
        restore_via(open, token, code, Some(revision))
            .map_err(|_| "Snapshot stored but readback failed. Check history before retrying.")?,
    );
    if restored.as_slice() != data {
        return Err("Stored snapshot did not pass verification.");
    }
    Ok(revision)
}

/// Fetch an exact revision, or the latest if no revision is specified.
pub fn restore(port: u16, token: &str, code: &str, revision: Option<u64>) -> Result<Vec<u8>> {
    restore_via(|| wire::loopback(port), token, code, revision)
}

/// Restore from one fresh channel on a trusted, timeout-bounded transport.
pub fn restore_via<S: Read + Write>(
    open: impl FnOnce() -> Result<S>,
    token: &str,
    code: &str,
    revision: Option<u64>,
) -> Result<Vec<u8>> {
    validate_recovery_code(code)?;
    if let Some(n) = revision {
        wire::check_revision(n)?;
    }
    let mut io = wire::connect(open, token, wire::GET)?;
    wire::write(&mut io, &revision.unwrap_or_default().to_be_bytes())?;
    wire::status(&mut io)?;
    let bytes = wire::read_blob(&mut io)?;
    let actual = crypto::revision(&bytes)?;
    wire::check_revision(actual)?;
    crypto::open(code, revision, &bytes)
}
