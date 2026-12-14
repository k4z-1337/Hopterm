//! Linux host lifecycle. The caller holds an exclusive lock in /run and has
//! replaced the process environment with a fixed administrator PATH.
mod keys;
#[cfg(test)]
mod tests;

use crate::{
    Identity, Plan, Role, Setup,
    common::{handshake, private_dir, private_file, stage},
    network,
};
use base64ct::{Base64, Encoding};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File},
    io::{ErrorKind, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

const RUNTIME: &str = "/run/hopterm-vpn";
const SESSION: &str = "/run/hopterm-vpn/session";
const STATE: &str = "/run/hopterm-vpn/session/record.json";
const PEER_KEY: &str = "/run/hopterm-vpn/session/peer.pub";
const UNIT: &str = "hopterm-vpn-rosenpass.service";
const DEVICE: &str = "ht-vpn0";
const MANUAL_HELPER: &str = "/usr/bin/hopterm-vpn";
const GATEWAY_HELPER: &str = "/usr/lib/hopterm/gateway/hopterm-vpn";
const GATEWAY_DIR: &str = "/usr/lib/hopterm/gateway";
// On Ubuntu /usr/sbin/ip links to /bin/ip through the merged /bin
// directory. Prefer the real /usr/bin/ip in both layouts so no directory
// symlink needs to be trusted to start or remove a route.
const GATEWAY_PATH: &str = "/usr/lib/hopterm/gateway:/usr/bin:/usr/sbin";

struct Installation {
    helper: &'static str,
    path: String,
}

impl Installation {
    fn select(executable: &Path, trusted: impl Fn(&Path) -> bool) -> Result<Self, String> {
        if executable == Path::new(GATEWAY_HELPER) {
            if !env::split_paths(GATEWAY_PATH).all(|dir| trusted(&dir)) {
                return Err("Unsafe gateway installation directory".into());
            }
            return Ok(Self {
                helper: GATEWAY_HELPER,
                path: GATEWAY_PATH.into(),
            });
        }
        // Older installations can keep administrator-installed tools. Never
        // put an unsafe or missing directory in the transient service's PATH.
        let dirs = [
            "/usr/local/sbin",
            "/usr/local/bin",
            "/usr/bin",
            "/usr/sbin",
            "/sbin",
            "/bin",
        ];
        let path = dirs
            .into_iter()
            .filter(|d| trusted(Path::new(d)))
            .collect::<Vec<_>>();
        if path.is_empty() {
            return Err("No trusted system tool directories".into());
        }
        Ok(Self {
            helper: MANUAL_HELPER,
            path: path.join(":"),
        })
    }

    fn search_path(&self, name: &str) -> &str {
        if self.helper == GATEWAY_HELPER && name == "rosenpass" {
            GATEWAY_DIR
        } else {
            &self.path
        }
    }
}

fn trusted_directory(dir: &Path) -> bool {
    let mut prefix = PathBuf::new();
    dir.is_absolute()
        && dir.components().all(|part| {
            prefix.push(part);
            fs::symlink_metadata(&prefix)
                .is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0)
        })
}

fn trusted_executable(path: &Path) -> bool {
    path.parent().is_some_and(trusted_directory)
        && fs::symlink_metadata(path).is_ok_and(|m| {
            m.is_file() && m.uid() == 0 && m.mode() & 0o6022 == 0 && m.mode() & 0o100 != 0
        })
}

fn installation() -> Result<&'static Installation, String> {
    static LAYOUT: OnceLock<Result<Installation, String>> = OnceLock::new();
    LAYOUT
        .get_or_init(|| {
            let exe = env::current_exe()
                .and_then(fs::canonicalize)
                .map_err(|_| "Cannot identify the running VPN helper")?;
            let layout = Installation::select(&exe, trusted_directory)?;
            if exe == Path::new(layout.helper) && !trusted_executable(&exe) {
                return Err("Unsafe VPN helper executable".into());
            }
            Ok(layout)
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn tool_path() -> Result<&'static str, String> {
    Ok(&installation()?.path)
}

fn tool(name: &str) -> Result<PathBuf, String> {
    let layout = installation()?;
    for directory in env::split_paths(layout.search_path(name)) {
        let candidate = directory.join(name);
        let meta = match fs::symlink_metadata(&candidate) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(format!("Cannot inspect {name}")),
            Ok(meta) => meta,
        };
        // Permit one root-owned system alias (e.g. /usr/sbin/ip -> ../bin/ip).
        // Check the entire target path *before* resolving it. A writable
        // intermediary could otherwise redirect a later lookup by Rosenpass.
        let mut path = candidate;
        if meta.is_symlink() && meta.uid() == 0 && directory != Path::new(GATEWAY_DIR) {
            path = directory.join(fs::read_link(&path).map_err(|_| format!("Cannot read {name}"))?);
        }
        if !trusted_executable(&path) {
            return Err(format!("Untrusted administrator tool: {name}"));
        }
        let resolved = fs::canonicalize(path).map_err(|_| format!("Cannot resolve {name}"))?;
        if layout.helper == GATEWAY_HELPER
            && !env::split_paths(layout.search_path(name)).any(|d| resolved.parent() == Some(&d))
        {
            return Err(format!("Unexpected gateway tool location: {name}"));
        }
        return Ok(resolved);
    }
    Err(format!(
        "Install a root-owned copy of {name} in the administrator PATH"
    ))
}

pub(crate) fn tool_command(name: &str) -> Result<Command, String> {
    let mut cmd = Command::new(tool(name)?);
    cmd.env_clear()
        .env("PATH", tool_path()?)
        .env("HOME", "/root")
        .env("LANG", "C")
        .env("LC_ALL", "C");
    Ok(cmd)
}

fn command(name: &str) -> Result<Command, String> {
    let mut cmd = tool_command(name)?;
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

    fn guard_property(&self, layout: &Installation) -> Result<String, String> {
        // systemd parses this as a command line. The fixed executable and
        // single restricted alphanumeric token never require shell quoting.
        self.check(self.plan.role)?;
        Ok(format!(
            "--property=ExecStopPost={} internal-guard-{}",
            layout.helper, self.marker
        ))
    }

    fn guarded_plan(&self, marker: &str) -> Result<&Plan, String> {
        self.check(self.plan.role)?;
        if self.marker != marker {
            return Err("Refusing stale VPN service callback".into());
        }
        Ok(&self.plan)
    }

    /// The private key arrives through a pipe, never as a path. wg then opens
    /// no file under /etc/hopterm-vpn, so a confining AppArmor profile for wg
    /// (Ubuntu 26.04) needs no exception for HopTerm's key directory.
    fn key_args(&self) -> Vec<String> {
        let mut args = vec![
            "set".into(),
            DEVICE.into(),
            "private-key".into(),
            "/dev/stdin".into(),
        ];
        if self.plan.role == Role::Gateway {
            args.extend(["listen-port".into(), self.plan.ports().wg.to_string()]);
        }
        args
    }

    fn wg_args(&self) -> Vec<String> {
        let mut args = vec!["set".into(), DEVICE.into()];
        let client = self.plan.role == Role::Client;
        let allowed = if !client {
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
                format!("{}:{}", self.plan.endpoint, self.plan.ports().wg),
                "persistent-keepalive".into(),
                "25".into(),
            ]);
        }
        args
    }

    fn configure(&self, psk: &[u8]) -> Result<(), String> {
        let piped = |args: Vec<String>, secret: &[u8], err: &str| {
            let mut process = command("wg")?
                .args(args)
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|_| err.to_owned())?;
            let sent = process
                .stdin
                .take()
                .is_some_and(|mut stdin| stdin.write_all(secret).is_ok());
            if process.wait().is_ok_and(|s| s.success()) && sent {
                Ok(())
            } else {
                Err(err.to_owned())
            }
        };
        piped(
            self.key_args(),
            &keys::private_key()?,
            "Could not load the WireGuard private key",
        )?;
        piped(
            self.wg_args(),
            psk,
            "Could not configure the WireGuard peer",
        )
    }

    fn rp_args(&self) -> Vec<String> {
        let listener = match self.plan.role {
            Role::Client => "0.0.0.0:0".to_owned(),
            Role::Gateway => format!("0.0.0.0:{}", self.plan.ports().rp),
        };
        let mut args = [
            "exchange",
            "secret-key",
            keys::RP,
            "public-key",
            keys::PUBLIC,
            "listen",
            &listener,
            "peer",
            "public-key",
            PEER_KEY,
        ]
        .map(String::from)
        .to_vec();
        if self.plan.role == Role::Client {
            args.extend([
                "endpoint".into(),
                format!("{}:{}", self.plan.endpoint, self.plan.ports().rp),
            ])
        }
        args.extend(["wireguard".into(), DEVICE.into(), self.peer.clone()]);
        args
    }

    fn exchange(&self) -> Result<(), String> {
        let layout = installation()?;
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
            .arg(self.guard_property(layout)?)
            .arg(format!("--setenv=PATH={}", layout.path))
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
    let helper = installation()?.helper;
    if !trusted_executable(Path::new(helper)) {
        return Err(format!(
            "Install a root-owned executable at {helper} for the VPN shutdown guard"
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
