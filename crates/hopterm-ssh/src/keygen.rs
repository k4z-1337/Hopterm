//! Local Ed25519 key generation. Stage complete files with owner-only access
//! before publishing either name. The UI receives only the public half.
use crate::Outcome;
use russh::keys::{Algorithm, HashAlg, PrivateKey, ssh_key::LineEnding};
use std::{fs, io::Write, path::Path};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

pub struct GeneratedKey {
    pub public: String,
    pub fingerprint: String,
}

const OCCUPIED: &str = "A key file already exists. Choose another name.";
const WRITE: &str = "Could not create both key files in this folder.";
const ACCESS: &str = "Cannot limit access to this account. Choose a private local folder.";

// Set a protected ACL on the empty private staging file before it ever holds
// key bytes. Run only system tools with fixed arguments, without a shell.
#[cfg(windows)]
fn protect(file: &NamedTempFile) -> Outcome<()> {
    use std::{os::windows::process::CommandExt, process::Command};
    const HIDDEN: u32 = 0x08000000;
    let system =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or(ACCESS)?).join("System32");
    if !system.is_absolute() {
        return Err(ACCESS);
    }
    let user = Command::new(system.join("whoami.exe"))
        .creation_flags(HIDDEN)
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .map_err(|_| ACCESS)?;
    if !user.status.success() {
        return Err(ACCESS);
    }
    let sid = String::from_utf8_lossy(&user.stdout);
    let sid = sid
        .trim()
        .rsplit(',')
        .next()
        .ok_or(ACCESS)?
        .trim_matches('"');
    if !sid.starts_with("S-1-") || !sid[4..].bytes().all(|c| c.is_ascii_digit() || c == b'-') {
        return Err(ACCESS);
    }
    let out = Command::new(system.join("icacls.exe"))
        .creation_flags(HIDDEN)
        .arg(file.path())
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(F)")])
        .output()
        .map_err(|_| ACCESS)?;
    if !out.status.success() {
        return Err(ACCESS);
    }
    Ok(())
}

#[cfg(unix)]
fn protect(file: &NamedTempFile) -> Outcome<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = file
        .as_file()
        .metadata()
        .map_err(|_| ACCESS)?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(ACCESS);
    }
    Ok(())
}

fn vacant(path: &Path) -> Outcome<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(OCCUPIED),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(WRITE),
    }
}

/// Write a new private OpenSSH key to the requested path and a sibling with
/// ".pub" appended. The caller must choose a trusted, stable local directory.
pub fn generate_ed25519(
    path: &Path,
    passphrase: Option<Zeroizing<String>>,
) -> Outcome<GeneratedKey> {
    let Some(parent) = path.parent().filter(|p| p.is_absolute()) else {
        return Err(ACCESS);
    };
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(WRITE)?;
    if name.to_ascii_lowercase().ends_with(".pub") || name.contains([':', '\r', '\n']) {
        return Err("Choose a private key name without a .pub suffix.");
    }
    #[cfg(windows)]
    if path.to_string_lossy().starts_with(r"\\") || name.ends_with(['.', ' ']) {
        return Err(ACCESS);
    }
    let public_path = parent.join(format!("{name}.pub"));
    vacant(path)?;
    vacant(&public_path)?;
    if let Some(secret) = &passphrase
        && (secret.trim().is_empty() || secret.len() > 1024 || secret.contains(['\0', '\r', '\n']))
    {
        return Err("Enter a single-line passphrase of up to 1,024 bytes.");
    }
    let mut rng = rand::rng();
    let key = PrivateKey::random(&mut rng, Algorithm::Ed25519)
        .map_err(|_| "Cannot generate an Ed25519 key.")?;
    let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let public = key.public_key().to_openssh().map_err(|_| WRITE)?;
    let key = if let Some(secret) = passphrase {
        key.encrypt(&mut rng, secret.as_bytes())
            .map_err(|_| "Cannot encrypt this key.")?
    } else {
        key
    };
    let pem = key.to_openssh(LineEnding::LF).map_err(|_| WRITE)?;
    let mut private_file = NamedTempFile::new_in(parent).map_err(|_| WRITE)?;
    protect(&private_file)?;
    private_file.write_all(pem.as_bytes()).map_err(|_| WRITE)?;
    private_file.as_file().sync_all().map_err(|_| WRITE)?;
    let mut public_file = NamedTempFile::new_in(parent).map_err(|_| WRITE)?;
    writeln!(public_file, "{public}").map_err(|_| WRITE)?;
    public_file.as_file().sync_all().map_err(|_| WRITE)?;
    // Publish the non-secret half first. Never delete an unverified path on
    // a race or error, even if that leaves the user an unused public key.
    public_file
        .persist_noclobber(&public_path)
        .map_err(|_| WRITE)?;
    private_file
        .persist_noclobber(path)
        .map_err(|_| "Private key was not saved. An unused .pub file remains.")?;
    Ok(GeneratedKey {
        public,
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_pair_and_encrypted_key_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("test key");
        let public = root.path().join("test key.pub");
        let phrase = "fixture passphrase";
        let generated = generate_ed25519(&dest, Some(Zeroizing::new(phrase.to_owned()))).unwrap();
        let private = fs::read(&dest).unwrap();
        let locked = PrivateKey::from_openssh(&private).unwrap();
        assert!(locked.is_encrypted());
        let opened = locked.decrypt(phrase).unwrap();
        assert_eq!(opened.public_key().to_openssh().unwrap(), generated.public);
        assert_eq!(
            opened.public_key().fingerprint(HashAlg::Sha256).to_string(),
            generated.fingerprint
        );
        assert!(generate_ed25519(&dest, None).is_err());
        assert!(generate_ed25519(&public, None).is_err());
        assert_eq!(fs::read(&dest).unwrap(), private);
        fs::remove_file(&dest).unwrap();
        assert!(generate_ed25519(&dest, None).is_err());
        assert!(!dest.exists());
        assert_eq!(fs::read_to_string(public).unwrap().trim(), generated.public);
    }

    #[test]
    fn key_without_passphrase_is_explicit_and_private() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("fixture");
        assert!(generate_ed25519(&dest, Some(Zeroizing::default())).is_err());
        assert!(!dest.exists());
        let generated = generate_ed25519(&dest, None).unwrap();
        let key = PrivateKey::from_openssh(fs::read(&dest).unwrap()).unwrap();
        assert!(!key.is_encrypted());
        assert_eq!(key.public_key().to_openssh().unwrap(), generated.public);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o077, 0);
        }
    }
}
