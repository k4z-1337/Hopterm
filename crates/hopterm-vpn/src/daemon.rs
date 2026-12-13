//! Linux host lifecycle. The caller holds an exclusive lock in /run and has
//! replaced the process environment with a fixed administrator PATH.
mod keys;
#[cfg(test)]
mod tests;

use crate::{Identity, Plan, Role, Setup, network};
use base64ct::{Base64, Encoding};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, DirBuilder, File},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const RUNTIME: &str = "/run/hopterm-vpn";
const SESSION: &str = "/run/hopterm-vpn/session";
const STATE: &str = "/run/hopterm-vpn/session/record.json";
const PEER_KEY: &str = "/run/hopterm-vpn/session/peer.pub";
const UNIT: &str = "hopterm-vpn-rosenpass.service";
const DEVICE: &str = "ht-vpn0";
const HELPER: &str = "/usr/bin/hopterm-vpn";

fn private_dir(path: impl AsRef<Path>, create: bool) -> Result<(), String> {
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

fn stage(dir: &str) -> Result<tempfile::TempDir, String> {
    let err = "Cannot stage VPN configuration";
    let temp = tempfile::Builder::new()
        .prefix("pair-")
        .rand_bytes(20)
        .tempdir_in(dir)
        .map_err(|_| err)?;
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).map_err(|_| err)?;
    Ok(temp)
}

fn private_file(path: &Path) -> Result<File, String> {
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "Cannot create protected VPN file".into())
}

fn tool(name: &str) -> Result<PathBuf, String> {
    let path = env::var_os("PATH").ok_or("Missing administrator PATH")?;
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        // Never skip an untrusted first match. Rosenpass resolves wg by
        // name inside its systemd service and must use the same executable.
        .find(|path| path.exists())
        .filter(|path| {
            path.is_absolute()
                && path.metadata().is_ok_and(|m| {
                    m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0
                })
        })
        .ok_or_else(|| format!("Install a root-owned copy of {name} in the administrator PATH"))
}

fn command(name: &str) -> Result<Command, String> {
    let mut cmd = Command::new(tool(name)?);
    // Tool diagnostics, including any echoed key input, must not reach SSH,
    // the desktop, or the system journal.
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

pub(crate) fn identity() -> Result<Identity, String> {
    keys::identity()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    plan: Plan,
    peer: String,
    marker: String,
}

impl Record {
    fn save(setup: &Setup) -> Result<Self, String> {
        let temp = stage(RUNTIME)?;
        let dir = temp.path();
        let err = "Could not record VPN session";
        let marker = dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(err)?
            .to_owned();
        let record = Self {
            plan: setup.plan.clone(),
            peer: setup.peer.wg.clone(),
            marker,
        };
        record.check(setup.plan.role)?;
        let public = Base64::decode_vec(&setup.peer.rp).map_err(|_| err)?;
        private_file(&dir.join("peer.pub"))?
            .write_all(&public)
            .map_err(|_| err)?;
        serde_json::to_writer(private_file(&dir.join("record.json"))?, &record).map_err(|_| err)?;
        fs::rename(dir, SESSION).map_err(|_| err)?;
        Ok(record)
    }

    fn read(role: Role) -> Result<Option<Self>, String> {
        private_dir(RUNTIME, true)?;
        let record = Self::load()?;
        if let Some(r) = &record {
            r.check(role)?;
        }
        Ok(record)
    }

    fn load() -> Result<Option<Self>, String> {
        let err = "Invalid VPN session record";
        private_dir(RUNTIME, false)?;
        match fs::symlink_metadata(SESSION) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(err.into()),
            _ => {}
        }
        private_dir(SESSION, false)?;
        let meta = fs::symlink_metadata(STATE).map_err(|_| err)?;
        if !meta.is_file()
            || meta.uid() != 0
            || meta.nlink() != 1
            || meta.mode() & 0o077 != 0
            || meta.len() > 8192
        {
            return Err(err.into());
        }
        let record: Self =
            serde_json::from_reader(File::open(STATE).map_err(|_| err)?).map_err(|_| err)?;
        Ok(Some(record))
    }

    fn check(&self, role: Role) -> Result<(), String> {
        self.plan.validate()?;
        if self.plan.role != role {
            return Err("A different VPN role is active on this machine".into());
        }
        if !self.marker.starts_with("pair-")
            || self.marker.len() != 25
            || !self
                .marker
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !Base64::decode_vec(&self.peer)
                .is_ok_and(|k| k.len() == 32 && k.iter().any(|&n| n != 0))
        {
            return Err("Invalid VPN session record".into());
        }
        Ok(())
    }

    fn description(&self) -> String {
        format!("HopTerm-Rosenpass-{}", self.marker)
    }

    fn guard_property(&self) -> Result<String, String> {
        // systemd parses this as a command line. The fixed executable and
        // single restricted alphanumeric token never require shell quoting.
        self.check(self.plan.role)?;
        Ok(format!(
            "--property=ExecStopPost={HELPER} internal-guard-{}",
            self.marker
        ))
    }

    fn guarded_plan(&self, marker: &str) -> Result<&Plan, String> {
        self.check(self.plan.role)?;
        if self.marker != marker {
            return Err("Refusing stale VPN service callback".into());
        }
        Ok(&self.plan)
    }

    fn wg_args(&self) -> Vec<String> {
        let mut args = vec![
            "set".into(),
            DEVICE.into(),
            "private-key".into(),
            keys::WG.into(),
        ];
        let client = self.plan.role == Role::Client;
        let allowed = if !client {
            args.extend(["listen-port".into(), "51820".into()]);
            "10.203.74.2/32".into()
        } else if self.plan.routes.is_empty() {
            "0.0.0.0/0".into()
        } else {
            self.plan
                .routes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        args.extend([
            "peer".into(),
            self.peer.clone(),
            "preshared-key".into(),
            "/dev/stdin".into(),
            "allowed-ips".into(),
            allowed,
        ]);
        if client {
            args.extend([
                "endpoint".into(),
                format!("{}:51820", self.plan.endpoint),
                "persistent-keepalive".into(),
                "25".into(),
            ]);
        }
        args
    }

    fn configure(&self, psk: &[u8]) -> Result<(), String> {
        let err = "Could not configure the WireGuard peer";
        let mut process = command("wg")?
            .args(self.wg_args())
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|_| err)?;
        let sent = process
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(psk).is_ok());
        if process.wait().is_ok_and(|s| s.success()) && sent {
            Ok(())
        } else {
            Err(err.into())
        }
    }

    fn rp_args(&self) -> Vec<String> {
        let listener = match self.plan.role {
            Role::Client => "0.0.0.0:0",
            Role::Gateway => "0.0.0.0:51821",
        };
        let mut args = [
            "exchange",
            "secret-key",
            keys::RP,
            "public-key",
            keys::PUBLIC,
            "listen",
            listener,
            "peer",
            "public-key",
            PEER_KEY,
        ]
        .map(String::from)
        .to_vec();
        if self.plan.role == Role::Client {
            args.extend(["endpoint".into(), format!("{}:51821", self.plan.endpoint)])
        }
        args.extend(["wireguard".into(), DEVICE.into(), self.peer.clone()]);
        args
    }

    fn exchange(&self) -> Result<(), String> {
        let path = env::var("PATH").map_err(|_| "Missing administrator PATH")?;
        let result = command("systemd-run")?
            .args([
                "--quiet",
                "--collect",
                "--property=Type=exec",
                "--property=User=root",
                "--property=UMask=0077",
                "--property=NoNewPrivileges=yes",
                "--property=ProtectSystem=strict",
                "--property=ProtectHome=yes",
                "--property=LimitCORE=0",
                "--property=StandardOutput=null",
                "--property=StandardError=null",
            ])
            .arg(self.guard_property()?)
            .arg(format!("--setenv=PATH={path}"))
            .arg(format!("--unit={UNIT}"))
            .arg(format!("--description={}", self.description()))
            .arg("--")
            .arg(tool("rosenpass")?)
            .args(self.rp_args())
            .status();
        if result.is_ok_and(|s| s.success()) && inspect(Some(self))? == Unit::Running {
            Ok(())
        } else {
            Err("Could not start the Rosenpass key service".into())
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Unit {
    Missing,
    Running,
    Inactive,
}

fn classify(details: &str, expected: Option<&Record>) -> Result<Unit, String> {
    let property = |key: &str| details.lines().find_map(|line| line.strip_prefix(key));
    if property("LoadState=") == Some("not-found") {
        return Ok(Unit::Missing);
    }
    if let Some(record) = expected
        && property("Description=") == Some(&record.description())
        && property("Transient=") == Some("yes")
    {
        return Ok(if property("ActiveState=") == Some("active") {
            Unit::Running
        } else {
            Unit::Inactive
        });
    }
    Err("Refusing to manage another systemd unit using the HopTerm service name".into())
}

fn inspect(expected: Option<&Record>) -> Result<Unit, String> {
    let err = "Cannot inspect the VPN service. Check that systemd is running";
    let result = command("systemctl")?
        .args([
            "show",
            "--property=LoadState,Description,ActiveState,Transient",
            UNIT,
        ])
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| err)?;
    let details = std::str::from_utf8(&result.stdout).map_err(|_| err)?;
    if !result.status.success() && !details.lines().any(|line| line == "LoadState=not-found") {
        return Err(err.into());
    }
    classify(details, expected)
}

pub(crate) fn start(setup: Setup) -> Result<(), String> {
    setup.validate()?;
    if Record::read(setup.plan.role)?.is_some() {
        return Err("Disconnect the existing VPN first".into());
    }
    for dependency in ["wg", "rosenpass", "ip", "nft", "systemd-run", "systemctl"] {
        tool(dependency)?;
    }
    if setup.plan.dns.is_some() {
        tool("resolvectl")?;
    }
    if !fs::symlink_metadata(HELPER).is_ok_and(|m| {
        m.is_file() && m.uid() == 0 && m.mode() & 0o6022 == 0 && m.mode() & 0o100 != 0
    }) {
        return Err(format!(
            "Install a root-owned executable at {HELPER} for the VPN shutdown guard"
        ));
    }
    inspect(None)?;
    if keys::existing()? != setup.own {
        return Err("VPN identity changed. Pair this device again".into());
    }
    network::preflight(&setup.plan)?;
    let secret = keys::initial_psk()?;
    // Commit the recovery record BEFORE any network mutation. Only an
    // explicit stop may remove the packet filter, even after a failed start.
    let record = Record::save(&setup)?;
    network::prepare(&record.plan)
        .and_then(|()| record.configure(&secret))
        .and_then(|()| network::activate(&record.plan))
        .and_then(|()| record.exchange())
        .map_err(|e| {
            format!("{e}. VPN setup incomplete. Disconnect to remove any remaining network rules.")
        })
}

/// systemd runs this synchronously after *any* Rosenpass exit, including a
/// crash. Do not acquire the CLI lock here. An explicit stop already holds it
/// while waiting for systemd. A stale unit can never suspend a newer session.
pub(crate) fn guard(marker: &str) -> Result<(), String> {
    if let Some(record) = Record::load()? {
        network::suspend(record.guarded_plan(marker)?)?;
    }
    Ok(())
}

pub(crate) fn stop(role: Role) -> Result<(), String> {
    let Some(record) = Record::read(role)? else {
        return Ok(());
    };
    if inspect(Some(&record))? != Unit::Missing
        && !command("systemctl")?
            .args(["stop", UNIT])
            .status()
            .is_ok_and(|s| s.success())
    {
        return Err("Failed to stop the Rosenpass service. Network rules retained".into());
    }
    network::stop(&record.plan)?;
    // Atomically retire the recovery record so interruption during cleanup
    // cannot strand a half-deleted active session.
    let temp = stage(RUNTIME)?;
    fs::rename(SESSION, temp.path().join("inactive")).map_err(|_| "Cannot retire VPN session")?;
    Ok(())
}

fn handshake(output: &str, peer: &str, now: u64) -> Result<String, String> {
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

pub(crate) fn status(role: Role) -> Result<String, String> {
    let Some(record) = Record::read(role)? else {
        return Ok("Stopped".into());
    };
    if !network::protected(&record.plan)? {
        return Ok("VPN protection incomplete. Disconnect and retry".into());
    }
    if inspect(Some(&record))? != Unit::Running {
        return Ok("Rosenpass is not running. Disconnect and retry".into());
    }
    // WireGuard exposes the last handshake, not the age of the Rosenpass PSK.
    let err = "Cannot check the WireGuard handshake";
    let output = command("wg")?
        .args(["show", DEVICE, "latest-handshakes"])
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| err)?;
    if !output.status.success() {
        return Err(err.into());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| err)?
        .as_secs();
    handshake(
        std::str::from_utf8(&output.stdout).map_err(|_| err)?,
        &record.peer,
        now,
    )
}
