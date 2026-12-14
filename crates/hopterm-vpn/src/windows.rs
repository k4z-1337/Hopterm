//! One elevated client process per connected session. It owns the temporary
//! WireGuard adapter and the Rosenpass job. The guard is removed only by an
//! explicit, separately authorized stop. The GUI never runs as administrator.
use hopterm_vpn::{Identity, LIMIT, Plan, Role, Setup};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

mod keys;
mod network;
mod session;
#[cfg(test)]
mod tests;
type Result<T> = std::result::Result<T, String>;
const ROOT: &str = r"C:\Program Files\HopTerm VPN";
const PRIVATE: &str = r"C:\Program Files\HopTerm VPN\private";
const REPLIES: &str = r"C:\Program Files\HopTerm VPN\responses";
const INSTALL: &str = "Check the Windows VPN installation and administrator permissions";
const BUSY: &str = "Another VPN action is running. Check local status.";
const INVALID: &str = "Invalid or changed VPN pairing request";
const RETRY: &str = "VPN protection incomplete. Disconnect and retry";
const STOPPED: &str = "Stopped";

fn private(name: &str) -> PathBuf {
    Path::new(PRIVATE).join(name)
}

fn regular(path: &Path, dir: bool) -> Result<()> {
    let meta = path.symlink_metadata().map_err(|_| INSTALL)?;
    if meta.file_attributes() & 0x400 != 0 || if dir { !meta.is_dir() } else { !meta.is_file() } {
        return Err(INSTALL.into());
    }
    Ok(())
}

fn installation() -> Result<()> {
    if std::env::current_exe().map_err(|_| INSTALL)? != Path::new(ROOT).join("hopterm-vpn.exe") {
        return Err(INSTALL.into());
    }
    for d in [ROOT, PRIVATE, REPLIES] {
        regular(Path::new(d), true)?;
    }
    regular(&Path::new(ROOT).join("hopterm-vpn.exe"), false)?;
    Ok(())
}

fn exclusive(name: &str) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(private(name))
        .map_err(|_| INSTALL)?;
    file.try_lock().map_err(|_| BUSY)?;
    Ok(file)
}

fn write_once(path: &Path, content: &[u8]) -> Result<()> {
    let mut f = File::create_new(path).map_err(|_| INSTALL)?;
    f.write_all(content)
        .and_then(|_| f.sync_all())
        .map_err(|_| INSTALL.into())
}

fn replace(path: &Path, content: &[u8]) -> Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(INSTALL)?).map_err(|_| INSTALL)?;
    file.write_all(content)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| INSTALL)?;
    file.persist(path).map_err(|_| INSTALL)?;
    Ok(())
}

fn token(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

struct Action<'a> {
    name: &'a str,
    id: Option<&'a str>,
    hash: Option<&'a str>,
}

impl<'a> Action<'a> {
    fn parse(value: &'a str) -> Result<Self> {
        let mut args = value.split('.');
        let name = args.next().ok_or(INVALID)?;
        let id = args.next();
        let hash = args.next();
        if args.next().is_some()
            || id.is_some_and(|s| !token(s, 32))
            || hash.is_some_and(|s| !token(s, 64))
            || !matches!(
                name,
                "client-identity" | "client-status" | "client-start" | "client-stop"
            )
            || (name == "client-start") != hash.is_some()
        {
            return Err(INVALID.into());
        }
        Ok(Self { name, id, hash })
    }

    fn pairing(&self) -> Result<Setup> {
        use sha2::{Digest, Sha256};
        let id = self.id.ok_or(INVALID)?;
        let path = PathBuf::from(format!(r"C:\Windows\Temp\hopterm-{id}.json"));
        // No arbitrary paths. Open the final component without following
        // links and deny concurrent writers through the entire digest check.
        let f = File::options()
            .read(true)
            .custom_flags(0x0020_0000)
            .share_mode(1)
            .open(path)
            .map_err(|_| INVALID)?;
        let meta = f.metadata().map_err(|_| INVALID)?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() > LIMIT {
            return Err(INVALID.into());
        }
        let mut input = Vec::new();
        f.take(LIMIT + 1)
            .read_to_end(&mut input)
            .map_err(|_| INVALID)?;
        if input.len() as u64 != meta.len()
            || self.hash != Some(hex::encode(Sha256::digest(&input)).as_str())
        {
            return Err(INVALID.into());
        }
        let pair: Setup = serde_json::from_slice(&input).map_err(|_| INVALID)?;
        pair.validate()?;
        if pair.plan.role != Role::Client {
            return Err(INVALID.into());
        }
        Ok(pair)
    }

    fn answer(&self, mut bytes: Vec<u8>) -> Result<()> {
        bytes.push(b'\n');
        if let Some(id) = self.id {
            let dest = Path::new(REPLIES).join(id);
            if dest.try_exists().map_err(|_| INSTALL)? {
                return Err(INVALID.into());
            }
            // Only public identities and fixed operation results live here.
            replace(&dest, &bytes)
        } else {
            std::io::stdout()
                .write_all(&bytes)
                .map_err(|_| INSTALL.into())
        }
    }
    fn perform(&self) -> Result<()> {
        verify_acl(matches!(self.name, "client-identity" | "client-start"))?;
        let lock = exclusive("control.lock")?;
        keys::cleanup_staging()?;
        match self.name {
            "client-status" => self.answer(session::status()?.into_bytes()),
            "client-stop" => {
                session::stop()?;
                self.answer(b"stopped".to_vec())
            }
            "client-identity" => {
                if session::exists()? {
                    return Err("Disconnect the existing VPN first".into());
                }
                let public = keys::identity()?;
                self.answer(serde_json::to_vec(&public).map_err(|_| INSTALL)?)
            }
            "client-start" => session::start(self.pairing()?, self, lock),
            _ => Err(INVALID.into()),
        }
    }
}

pub(super) fn run() -> Result<()> {
    // Unprivileged, read-only feature probe. See hopterm_vpn::CAPABILITIES.
    let probe = std::env::args().skip(1).collect::<Vec<_>>();
    if probe == ["capabilities"] {
        println!("{}", hopterm_vpn::CAPABILITIES);
        return Ok(());
    }
    if probe == ["tools"] {
        println!("{}", hopterm_vpn::TOOLS);
        return Ok(());
    }
    installation()?;
    let mut args = std::env::args().skip(1);
    let arg = args.next().ok_or(INVALID)?;
    if args.next().is_some() {
        return Err(INVALID.into());
    }
    let action = Action::parse(&arg)?;
    if let Ok(entries) = fs::read_dir(REPLIES) {
        for e in entries.flatten() {
            if token(&e.file_name().to_string_lossy(), 32)
                && e.metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|t| t.as_secs() > 300)
            {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    if let Err(error) = action.perform() {
        if action.id.is_some() {
            let _ = action.answer(failure(&error, || {
                action.name == "client-start" && session::exists().unwrap_or(true)
            }));
        }
        return Err(error);
    }
    Ok(())
}

/// The first line is the fixed outcome that every desktop since 1.6.0 reads.
/// A second line carries the helper's own error, reduced to bounded printable
/// ASCII. Helper errors are fixed texts and status codes: they never contain
/// subprocess output, user paths or key material.
fn failure(error: &str, guarded: impl FnOnce() -> bool) -> Vec<u8> {
    // A preflight conflict appends the specific network check to CONFLICT.
    let (outcome, detail): (&[u8], &str) = match error.strip_prefix(CONFLICT) {
        Some(detail) => (b"conflict", detail),
        None if guarded() => (b"guarded", error),
        None => (b"failed", error),
    };
    let mut reply = outcome.to_vec();
    if let Some(reason) = hopterm_vpn::reason(detail) {
        reply.push(b'\n');
        reply.extend(reason.as_bytes());
    }
    reply
}

const CONFLICT: &str =
    "Windows network preflight failed. Check forwarding, Wi-Fi, Ethernet and existing routes.";
fn verify_acl(require_tools: bool) -> Result<()> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let mut code = include_str!("windows/permissions.ps1").to_owned();
    code.push_str(&format!(
        r#"
Confirm-HopTermPath '{ROOT}' $true $true
Confirm-HopTermPath '{PRIVATE}' $true $false
Confirm-HopTermPath '{REPLIES}' $true $true
Confirm-HopTermPath '{ROOT}\hopterm-vpn.exe' $false $true
"#
    ));
    if require_tools {
        code.push_str(&format!(
            r#"
Confirm-HopTermPath '{ROOT}\rosenpass.exe' $false $true
Confirm-HopTermPath '{ROOT}\wireguard.dll' $false $true
Confirm-HopTermPath '{ROOT}\HopTerm.install' $false $true
"#
        ));
    }
    let status = Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        .env_clear()
        .env("SystemRoot", r"C:\Windows")
        .env("WINDIR", r"C:\Windows")
        .env("PATH", r"C:\Windows\System32")
        .current_dir(r"C:\Windows\System32")
        .args(["-NoProfile", "-NonInteractive", "-Command", &code])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| INSTALL)?;
    if !status.success() {
        return Err(INSTALL.into());
    }
    Ok(())
}
