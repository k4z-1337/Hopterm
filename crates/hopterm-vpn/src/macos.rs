//! Entry point for the separately installed macOS client. All arguments except
//! two fixed-length tokens are constants. Only public pairing data crosses the
//! authorization boundary. No files from a user's home are interpreted as code.
use crate::common::{handshake, private_dir, private_file, stage};
use hopterm_vpn::{Identity, LIMIT, Plan, Role, Setup};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
#[path = "daemon/keys.rs"]
mod keys;
mod network;
mod service;
#[cfg(test)]
mod tests;
mod worker;

const PARENT: &str = "/Library/PrivilegedHelperTools";
const HELPER: &str = "/Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn";
const TOOLS: &str = "/Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn-tools";
const TOOL_PATH: &str = "/Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn-tools:/usr/bin:/bin:/usr/sbin:/sbin";
const ROOT: &str = "/private/var/run/hopterm-vpn";
const SESSION: &str = "/private/var/run/hopterm-vpn/session";
const PREFIX: &str = "io.github.mclol0.hopterm.vpn.";
const INSTALL: &str = "Check the root-owned Mac VPN helper and tools. See the setup guide.";

fn owned(path: impl AsRef<Path>, directory: bool) -> Result<(), String> {
    let file = fs::symlink_metadata(path).map_err(|_| INSTALL)?;
    if file.uid() != 0
        || file.mode() & 0o6022 != 0
        || file.mode() & 0o100 == 0
        || if directory {
            !file.is_dir()
        } else {
            !file.is_file() || file.nlink() != 1
        }
    {
        return Err(INSTALL.into());
    }
    Ok(())
}

fn tools() -> Result<(), String> {
    owned(TOOLS, true)?;
    for name in ["wg", "wireguard-go", "rosenpass"] {
        owned(Path::new(TOOLS).join(name), false)?;
    }
    Ok(())
}

fn program(path: impl AsRef<Path>) -> Command {
    let mut command = Command::new(path.as_ref());
    command
        .env_clear()
        .env("PATH", TOOL_PATH)
        .env("HOME", "/var/root")
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn command(name: &str) -> Result<Command, String> {
    if !matches!(name, "wg" | "rosenpass" | "wireguard-go") {
        return Err(INSTALL.into());
    }
    let path = Path::new(TOOLS).join(name);
    owned(&path, false)?;
    Ok(program(path))
}

fn token(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|n| n.is_ascii_digit() || (b'a'..=b'f').contains(&n))
}

fn pairing(path: &Path, digest: &str) -> Result<Setup, String> {
    use rustix::fs::{Mode, OFlags, open};
    use sha2::{Digest, Sha256};
    let bad = "Invalid or replaced public pairing request";
    let file = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| bad)?,
    );
    let meta = file.metadata().map_err(|_| bad)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() == 0
        || meta.mode() & 0o7777 != 0o600
        || meta.len() > LIMIT
    {
        return Err(bad.into());
    }
    let mut buf = vec![];
    file.take(LIMIT + 1)
        .read_to_end(&mut buf)
        .map_err(|_| bad)?;
    if buf.len() as u64 != meta.len() || digest != hex::encode(Sha256::digest(&buf)) {
        return Err(bad.into());
    }
    client(&buf)
}

fn client(bytes: &[u8]) -> Result<Setup, String> {
    let data: Setup = serde_json::from_slice(bytes).map_err(|_| "Invalid client setup")?;
    data.validate()?;
    if data.plan.role != Role::Client {
        return Err("The Mac helper is client-only".into());
    }
    Ok(data)
}

fn request(s: &str) -> Result<(PathBuf, &str), String> {
    let bad = "Invalid pairing request";
    let (id, hash) = s.split_once('-').ok_or(bad)?;
    if !token(id, 32) || !token(hash, 64) {
        return Err(bad.into());
    }
    Ok((
        PathBuf::from(format!("/private/tmp/hopterm-vpn-{id}.json")),
        hash,
    ))
}

pub(super) fn run() -> Result<(), String> {
    // Unprivileged, read-only feature probe. See hopterm_vpn::CAPABILITIES.
    let mut probe = std::env::args_os().skip(1);
    if probe.next().as_deref() == Some(std::ffi::OsStr::new("capabilities"))
        && probe.next().is_none()
    {
        println!("{}", hopterm_vpn::CAPABILITIES);
        return Ok(());
    }
    if rustix::process::getuid().as_raw() != 0 || rustix::process::geteuid().as_raw() != 0 {
        return Err("Administrator approval is required.".into());
    }
    let mut args = std::env::args_os().skip(1);
    let action = args
        .next()
        .and_then(|s| s.into_string().ok())
        .ok_or(INSTALL)?;
    if args.next().is_some() {
        return Err("Expected one client operation".into());
    }
    owned(PARENT, true)?;
    owned(HELPER, false)?;
    if std::env::current_exe().ok().as_deref() != Some(Path::new(HELPER)) {
        return Err(INSTALL.into());
    }
    private_dir(ROOT, true)?;
    if let Some(marker) = action.strip_prefix("supervise-") {
        if !token(marker, 32) {
            return Err("Invalid session".into());
        }
        return worker::run(marker);
    }
    let lock = File::open(ROOT).map_err(|_| "Cannot open session directory")?;
    lock.try_lock()
        .map_err(|_| "Another VPN operation is in progress")?;
    match action.as_str() {
        "client-identity" => {
            tools()?;
            let public = keys::identity()?;
            serde_json::to_writer(std::io::stdout(), &public)
                .map_err(|_| "Cannot return public keys")?;
        }
        "client-status" => println!("{}", service::status()?),
        "client-stop" => {
            service::stop()?;
            println!("stopped");
        }
        op if op.starts_with("client-start-") => {
            let (path, hash) = request(&op["client-start-".len()..])?;
            tools()?;
            service::start(pairing(&path, hash)?)?;
            println!("started");
        }
        _ => return Err("Unknown VPN operation".into()),
    }
    Ok(())
}
