//! Private material stays under the root-owned key directory or in a pipe.
//! No CLI accepts a private key or shared secret from the desktop.
use super::{Identity, command, private_dir, private_file, stage};
use base64ct::{Base64, Encoding};
use std::{
    fs::{self, File},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::Stdio,
};
use zeroize::Zeroizing;

const ROOT: &str = "/etc/hopterm-vpn";
const KEYS: &str = "/etc/hopterm-vpn/keys";
pub(super) const WG: &str = "/etc/hopterm-vpn/keys/wg.key";
pub(super) const RP: &str = "/etc/hopterm-vpn/keys/rp.key";
pub(super) const PUBLIC: &str = "/etc/hopterm-vpn/keys/rp.pub";
const INVALID: &str = "Unsafe or incomplete VPN keys in /etc/hopterm-vpn/keys. Check ownership, permissions and key files.";

fn read(dir: &Path) -> Result<Identity, String> {
    private_dir(dir, false)?;
    let wg = dir.join("wg.key");
    let rp = dir.join("rp.pub");
    for (file, length) in [
        (&wg, 45),
        (&rp, hopterm_vpn::RP_BYTES as u64),
        // The pinned 0.2.3 build uses liboqs 0.8's Classic McEliece
        // 460896 secret layout. Newer liboqs builds have a different size.
        (&dir.join("rp.key"), 13568),
    ] {
        let m = fs::symlink_metadata(file).map_err(|_| INVALID)?;
        if !m.is_file()
            || m.nlink() != 1
            || m.uid() != 0
            || m.mode() & 0o7777 != 0o600
            || m.len() != length
        {
            return Err(INVALID.into());
        }
    }
    let output = command("wg")?
        .arg("pubkey")
        .stdin(File::open(wg).map_err(|_| INVALID)?)
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| INVALID)?;
    if !output.status.success() {
        return Err(INVALID.into());
    }
    let public = Identity {
        wg: String::from_utf8(output.stdout)
            .map_err(|_| INVALID)?
            .trim()
            .to_owned(),
        rp: Base64::encode_string(&fs::read(rp).map_err(|_| INVALID)?),
    };
    public.validate()?;
    Ok(public)
}

/// The WireGuard private key, read by this helper (not by wg) for a pipe.
/// The macOS helper shares this module but configures wg differently.
#[cfg(target_os = "linux")]
pub(super) fn private_key() -> Result<Zeroizing<Vec<u8>>, String> {
    use std::io::Read;
    private_dir(ROOT, false)?;
    private_dir(KEYS, false)?;
    let m = fs::symlink_metadata(WG).map_err(|_| INVALID)?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != 0 || m.mode() & 0o7777 != 0o600 || m.len() != 45
    {
        return Err(INVALID.into());
    }
    let mut key = Zeroizing::new(Vec::with_capacity(46));
    File::open(WG)
        .map_err(|_| INVALID)?
        .take(46)
        .read_to_end(&mut key)
        .map_err(|_| INVALID)?;
    if key.len() != 45 || key[44] != b'\n' {
        return Err(INVALID.into());
    }
    Ok(key)
}

pub(super) fn existing() -> Result<Identity, String> {
    private_dir(ROOT, false)?;
    read(Path::new(KEYS))
}

pub(super) fn identity() -> Result<Identity, String> {
    private_dir(ROOT, true)?;
    // A partial or damaged installation must never cause silent key rotation.
    match fs::symlink_metadata(KEYS) {
        Ok(_) => return existing(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(INVALID.into()),
    }
    let mut rosenpass = command("rosenpass")?;
    let temp = stage(ROOT)?;
    let dir = temp.path();
    let key = private_file(&dir.join("wg.key"))?;
    let failed = "Could not generate the local WireGuard and Rosenpass keys";
    if !command("wg")?
        .arg("genkey")
        .stdout(key)
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err(failed.into());
    }
    let sk = dir.join("rp.key");
    let pk = dir.join("rp.pub");
    if !rosenpass
        .args(["gen-keys", "--secret-key"])
        .arg(&sk)
        .arg("--public-key")
        .arg(&pk)
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err(failed.into());
    }
    for file in [&sk, &pk] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).map_err(|_| failed)?;
    }
    let public = read(dir)?;
    fs::rename(dir, KEYS).map_err(|_| "Cannot save the local VPN keys")?;
    Ok(public)
}

// Each system initializes its peer with an independent random secret. Never
// bring a peer up with the WireGuard default (no PSK) pending key exchange.
pub(super) fn initial_psk() -> Result<Zeroizing<Vec<u8>>, String> {
    let failed = "Could not generate the initial WireGuard secret";
    let out = command("wg")?
        .arg("genpsk")
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| failed)?;
    let key = Zeroizing::new(out.stdout);
    let mut bytes = Zeroizing::new([0u8; 32]);
    if !out.status.success()
        || key.len() != 45
        || key[44] != b'\n'
        || Base64::decode(&key[..44], &mut *bytes)
            .map_err(|_| failed)?
            .len()
            != 32
        || bytes.iter().all(|&b| b == 0)
    {
        return Err(failed.into());
    }
    Ok(key)
}
