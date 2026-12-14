//! The launchd worker owns both foreground children. Loss of either child
//! tears down the data path, while leaving the PF guard for explicit removal.
use super::*;
use service::path;
use std::{
    process::Child,
    thread::sleep,
    time::{Duration, Instant},
};

const FAILED: &str = "WireGuard or Rosenpass stopped";
const DEVICE: &str = "Cannot confirm the WireGuard interface";
struct Running(Child);
impl Running {
    fn check(&mut self) -> Result<(), String> {
        match self.0.try_wait() {
            Ok(None) => Ok(()),
            _ => Err(FAILED.into()),
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process};
        if matches!(self.0.try_wait(), Ok(None))
            && let Some(pid) = Pid::from_raw(self.0.id() as i32)
        {
            let _ = kill_process(pid, Signal::TERM);
            for _ in 0..20 {
                if matches!(self.0.try_wait(), Ok(Some(_))) {
                    return;
                }
                sleep(Duration::from_millis(40));
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn device(value: &str) -> Result<String, String> {
    let name = value.trim_end_matches('\n');
    if !name
        .strip_prefix("utun")
        .is_some_and(|s| !s.is_empty() && s.len() <= 6 && s.bytes().all(|c| c.is_ascii_digit()))
    {
        return Err(DEVICE.into());
    }
    Ok(name.to_owned())
}
pub(super) fn interface() -> Result<String, String> {
    device(&fs::read_to_string(path("utun.name")).map_err(|_| DEVICE)?)
}

fn open() -> Result<(Running, String), String> {
    let dir = Path::new("/private/var/run/wireguard");
    if dir.try_exists().map_err(|_| DEVICE)? {
        owned(dir, true)?
    }
    let mut child = Running(
        command("wireguard-go")?
            .args(["-f", "utun"])
            .env("WG_TUN_NAME_FILE", path("utun.name"))
            .spawn()
            .map_err(|_| DEVICE)?,
    );
    for _ in 0..100 {
        child.check()?;
        if let Ok(name) = interface()
            && let Ok(output) = command("wg")?
                .args(["show", &name, "peers"])
                .stdout(Stdio::piped())
                .output()
            && output.status.success()
            && output.stdout.is_empty()
        {
            owned(dir, true)?;
            child.check()?;
            return Ok((child, name));
        }
        sleep(Duration::from_millis(40));
    }
    Err(DEVICE.into())
}

fn allowed(plan: &Plan) -> String {
    if plan.routes.is_empty() {
        "0.0.0.0/0".into()
    } else {
        plan.routes
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn configure(s: &Setup, name: &str) -> Result<(), String> {
    let err = "Cannot configure the WireGuard peer";
    let initial = keys::initial_psk()?;
    let mut child = command("wg")?
        .args([
            "set",
            name,
            "private-key",
            keys::WG,
            "peer",
            &s.peer.wg,
            "preshared-key",
            "/dev/stdin",
            "allowed-ips",
            &allowed(&s.plan),
            "endpoint",
            &format!("{}:{}", s.plan.endpoint, s.plan.ports().wg),
            "persistent-keepalive",
            "25",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| err)?;
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(&initial).is_ok());
    if !child.wait().is_ok_and(|s| s.success()) || !sent {
        return Err(err.into());
    }
    Ok(())
}

fn exchange(s: &Setup, name: &str) -> Result<Running, String> {
    let rp = command("rosenpass")?
        .args([
            "exchange",
            "secret-key",
            keys::RP,
            "public-key",
            keys::PUBLIC,
            "listen",
            "0.0.0.0:0",
            "peer",
            "public-key",
        ])
        .arg(path("peer.pub"))
        .args([
            "endpoint",
            &format!("{}:{}", s.plan.endpoint, s.plan.ports().rp),
            "wireguard",
            name,
            &s.peer.wg,
        ])
        .spawn()
        .map_err(|_| FAILED)?;
    Ok(Running(rp))
}

fn session() -> Result<(), String> {
    tools()?;
    let setup = service::load()?;
    if path("stop").exists() || keys::existing()? != setup.own {
        return Err(FAILED.into());
    }
    let dir = Path::new(SESSION);
    let (mut wg, name) = open()?;
    network::prepare(&setup.plan, &name, dir)?;
    configure(&setup, &name)?;
    network::activate(&setup.plan, &name, dir)?;
    let mut rp = exchange(&setup, &name)?;
    let pulse = private_file(&path("heartbeat"))?;
    sleep(Duration::from_millis(500));
    wg.check()?;
    rp.check()?;
    private_file(&path("ready"))?;
    let mut last = Instant::now();
    while !path("stop").exists() {
        wg.check()?;
        rp.check()?;
        if last.elapsed() >= Duration::from_secs(2) {
            pulse.set_modified(SystemTime::now()).map_err(|_| FAILED)?;
            last = Instant::now();
        }
        sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub(super) fn run(marker: &str) -> Result<(), String> {
    if service::marker()?.as_deref() != Some(marker) {
        return Err("Stale worker".into());
    }
    private_file(&path("started"))?;
    let result = session();
    if result.is_err() {
        let _ = private_file(&path("failed"));
    }
    private_file(&path("finished"))?;
    result
}

#[test]
fn kernel_interface_name_only() {
    assert_eq!(device("utun10\n").unwrap(), "utun10");
    for bad in [
        "utun",
        "utun0\nfoo",
        "utun-4",
        "en0",
        "utun1/../../var",
        "utun8 ",
    ] {
        assert!(device(bad).is_err())
    }
}

#[test]
#[ignore = "only on a disposable hosted Mac, after installing the verified helpers"]
fn selected_network_lifecycle() -> Result<(), String> {
    if std::env::var("HOPTERM_TEST_MAC_VPN").as_deref() != Ok("1")
        || rustix::process::getuid().as_raw() != 0
    {
        return Err("Requires an isolated Mac runner".into());
    }
    // No DNS change, default route, external peer, or traffic. A single
    // documentation-only subnet is routed briefly to a fresh test interface.
    let plan = Plan::client("192.0.2.251", Some("198.51.100.96/28"), "")?;
    private_dir(ROOT, true)?;
    tools()?;
    network::preflight(&plan)?;
    let dir = Path::new(SESSION);
    fs::create_dir(dir).map_err(|_| "Refusing an existing session")?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| "Cannot set permissions")?;
    let result = (|| -> Result<(), String> {
        let (wg, dev) = open()?;
        network::prepare(&plan, &dev, dir)?;
        network::activate(&plan, &dev, dir)?;
        if !network::protected(&plan, dir)? {
            return Err("Missing VPN guard".into());
        }
        drop(wg);
        if !network::guard_active(&plan, dir)? || network::protected(&plan, dir)? {
            return Err("Guard or interface state incorrect after tunnel loss".into());
        }
        Ok(())
    })();
    let cleanup = network::stop(&plan, dir);
    result?;
    cleanup.map_err(|e| format!("Disconnect failed: {e}"))?;
    network::stop(&plan, dir).map_err(|e| format!("Repeated stop failed: {e}"))?;
    network::preflight(&plan).map_err(|e| format!("Reconnect check failed: {e}"))?;
    fs::remove_file(path("utun.name")).map_err(|_| "No temporary interface record")?;
    fs::remove_dir(dir).map_err(|_| "Unexpected VPN state left behind")?;
    Ok(())
}
