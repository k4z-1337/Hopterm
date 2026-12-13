//! Darwin client. Persist intent before touching PF, routes or DNS. Network
//! teardown is explicit and does not depend on the utun device surviving.
use hopterm_vpn::{Plan, Role};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    net::Ipv4Addr,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Output, Stdio},
};

mod dns;
mod pf;
mod routes;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, String>;
const RECORD: &str = "network.json";
const LOCAL: &str = "10.203.74.2";
const IFCONFIG: &str = "/sbin/ifconfig";

fn program(tool: &str) -> Command {
    let mut cmd = Command::new(tool);
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LC_ALL", "C")
        .current_dir("/");
    cmd
}

fn command(tool: &str, args: &[&str], input: Option<&str>) -> Result<Output> {
    let mut child = program(tool)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot start {tool}: {e}"))?;
    let sent = input.is_none_or(|s| {
        child
            .stdin
            .take()
            .is_some_and(|mut pipe| pipe.write_all(s.as_bytes()).is_ok())
    });
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !sent || !out.status.success() {
        let errors = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "{tool} failed: {}",
            errors
                .lines()
                .last()
                .unwrap_or("check administrator access")
        ));
    }
    Ok(out)
}

fn run(tool: &str, args: &[&str]) -> Result<String> {
    let out = command(tool, args, None)?;
    String::from_utf8(out.stdout).map_err(|_| format!("Unexpected {tool} output"))
}

fn valid_interface(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|s| !s.is_empty() && s.len() <= 6 && s.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    plan: Plan,
    device: String,
    uplink: String,
    gateway: Option<Ipv4Addr>,
    tag: String,
    token: Option<u64>,
    routes_started: bool,
}

impl State {
    fn save(&self, dir: &Path) -> Result<()> {
        let write = || -> std::io::Result<()> {
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&mut tmp, self)?;
            tmp.as_file().sync_all()?;
            tmp.persist(dir.join(RECORD))?;
            Ok(())
        };
        write().map_err(|_| "Cannot save the VPN network recovery record".into())
    }

    fn load(plan: &Plan, dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(RECORD);
        let err = "Cannot verify the VPN network recovery record";
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(err.into()),
        };
        if !meta.is_file()
            || meta.uid() != 0
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.len() > 8192
        {
            return Err(err.into());
        }
        let state: Self =
            serde_json::from_reader(fs::File::open(path).map_err(|_| err)?).map_err(|_| err)?;
        if &state.plan != plan
            || !valid_interface(&state.device, "utun")
            || !valid_interface(&state.uplink, "en")
            || state.tag.len() != 32
            || !state.tag.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(err.into());
        }
        Ok(Some(state))
    }
}

pub(super) fn preflight(plan: &Plan) -> Result<()> {
    plan.validate()?;
    if plan.role != Role::Client {
        return Err("macOS supports the VPN client role only".into());
    }
    for key in ["net.inet.ip.forwarding", "net.inet6.ip6.forwarding"] {
        if run("/usr/sbin/sysctl", &["-n", key])?.trim() != "0" {
            return Err("Turn off Internet Sharing and IP forwarding before using this VPN".into());
        }
    }
    pf::preflight(plan)?;
    routes::uplink(plan)?;
    Ok(())
}

pub(super) fn prepare(plan: &Plan, device: &str, dir: &Path) -> Result<()> {
    if !valid_interface(device, "utun") || State::load(plan, dir)?.is_some() {
        return Err("Expected a new WireGuard utun interface".into());
    }
    preflight(plan)?;
    let config = run(IFCONFIG, &[device])?;
    if !config.contains("POINTOPOINT") || config.lines().any(|l| l.trim().starts_with("inet ")) {
        return Err("The VPN interface is already configured or unsuitable".into());
    }
    let (uplink, gateway) = routes::uplink(plan)?;
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| e.to_string())?;
    let mut state = State {
        plan: plan.clone(),
        device: device.into(),
        uplink,
        gateway,
        tag: format!("{:032x}", u128::from_be_bytes(bytes)),
        token: None,
        routes_started: false,
    };
    routes::check(&state)?;
    state.save(dir)?;
    pf::arm(&mut state, dir)?;
    run(
        IFCONFIG,
        &[
            device,
            "inet",
            LOCAL,
            "10.203.74.1",
            "netmask",
            "255.255.255.252",
            "mtu",
            "1380",
            "up",
        ],
    )?;
    Ok(())
}

pub(super) fn activate(plan: &Plan, device: &str, dir: &Path) -> Result<()> {
    let mut state = State::load(plan, dir)?.ok_or("Missing network recovery record")?;
    if state.device != device || state.routes_started || !pf::armed(&state)? || !configured(device)?
    {
        return Err("The WireGuard interface or PF protection changed during setup".into());
    }
    routes::check(&state)?;
    state.routes_started = true;
    state.save(dir)?;
    routes::install(&state)?;
    dns::install(&state)?;
    if !protected(plan, dir)? {
        return Err("Cannot confirm the VPN network configuration".into());
    }
    Ok(())
}

fn configured(device: &str) -> Result<bool> {
    let links = run(IFCONFIG, &["-l"])?;
    if !links.split_ascii_whitespace().any(|n| n == device) {
        return Ok(false);
    }
    let config = run(IFCONFIG, &[device])?;
    Ok(config.contains("<UP,") && config.contains("inet 10.203.74.2 --> 10.203.74.1"))
}

pub(super) fn protected(plan: &Plan, dir: &Path) -> Result<bool> {
    let Some(state) = State::load(plan, dir)? else {
        return Ok(false);
    };
    Ok(state.routes_started
        && pf::armed(&state)?
        && configured(&state.device)?
        && routes::installed(&state)?
        && dns::installed(&state)?)
}

pub(super) fn stop(plan: &Plan, dir: &Path) -> Result<()> {
    let Some(state) = State::load(plan, dir)? else {
        return Ok(());
    };
    if state.routes_started {
        let dns = dns::remove(&state);
        let routes = routes::remove(&state);
        dns.and(routes)?;
    }
    pf::disarm(&state, dir)?;
    fs::remove_file(dir.join(RECORD)).map_err(|e| e.to_string())
}

#[cfg(test)]
pub(super) fn guard_active(plan: &Plan, dir: &Path) -> Result<bool> {
    let state = State::load(plan, dir)?.ok_or("Missing recovery state")?;
    pf::armed(&state)
}
