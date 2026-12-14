//! Explicitly invoked administrative helper. Never setuid.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod common;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    match macos::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hopterm-vpn: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
#[cfg(target_os = "linux")]
use hopterm_vpn::{Identity, Plan, Ports, Role, Setup};
#[cfg(target_os = "linux")]
mod daemon;
#[cfg(target_os = "linux")]
mod network;

#[cfg(target_os = "linux")]
fn run() -> Result<(), String> {
    use std::{
        env,
        io::{self, Read},
        os::unix::{fs::OpenOptionsExt, process::CommandExt},
    };
    let usage = "Expected client- or gateway- followed by identity, start, stop or status.";
    let mut args = env::args_os().skip(1);
    let action = args.next().ok_or(usage)?;
    if args.next().is_some() {
        return Err(usage.into());
    }
    // A read-only feature probe that needs no privileges. Helpers up to
    // 1.6.5 refuse it, which tells the desktop to keep the default ports.
    if action == "capabilities" {
        println!("{}", hopterm_vpn::CAPABILITIES);
        return Ok(());
    }
    if action == "tools" {
        println!("{}", hopterm_vpn::TOOLS);
        return Ok(());
    }
    if rustix::process::getuid().as_raw() != 0 || rustix::process::geteuid().as_raw() != 0 {
        return Err("Administrator approval is required".into());
    }
    // Both this process and its /proc/self/exe replacement derive the layout
    // from the executable itself, never argv[0], the role or the inherited PATH.
    let path = daemon::tool_path()?;
    // Build a minimal environment for every subprocess without changing the
    // environment of a running Rust program or accepting caller-supplied tools.
    if env::vars_os().count() != 3
        || env::var("PATH").as_deref() != Ok(path)
        || env::var("HOME").as_deref() != Ok("/root")
        || env::var("LANG").as_deref() != Ok("C")
    {
        let err = std::process::Command::new("/proc/self/exe")
            .arg(&action)
            .env_clear()
            .env("PATH", path)
            .env("HOME", "/root")
            .env("LANG", "C")
            .current_dir("/")
            .exec();
        return Err(format!("Unable to start helper: {err}"));
    }
    env::set_current_dir("/").map_err(|_| "Cannot open system root")?;
    if let Some(marker) = action
        .to_str()
        .and_then(|s| s.strip_prefix("internal-guard-"))
    {
        return daemon::guard(marker);
    }
    let (role, op) = action
        .to_str()
        .and_then(|s| s.split_once('-'))
        .ok_or(usage)?;
    let role = match role {
        "client" => Role::Client,
        "gateway" => Role::Gateway,
        _ => return Err(usage.into()),
    };
    if !matches!(op, "identity" | "start" | "stop" | "status") {
        return Err(usage.into());
    }
    let setup = if op == "start" {
        let mut buf = Vec::new();
        io::stdin()
            .take(hopterm_vpn::LIMIT + 1)
            .read_to_end(&mut buf)
            .map_err(|_| "Pairing data interrupted")?;
        if buf.len() as u64 > hopterm_vpn::LIMIT {
            return Err("Pairing data too large".into());
        }
        let data: Setup = serde_json::from_slice(&buf).map_err(|_| "Invalid pairing data")?;
        data.validate()?;
        if data.plan.role != role {
            return Err("Wrong VPN role".into());
        }
        Some(data)
    } else {
        None
    };
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open("/run/hopterm-vpn.lock")
        .map_err(|_| "Cannot open VPN lock")?;
    lock.try_lock()
        .map_err(|_| "Another VPN operation is in progress")?;
    match op {
        "identity" => {
            let keys = daemon::identity()?;
            keys.validate()?;
            serde_json::to_writer(io::stdout(), &keys)
                .map_err(|_| "Could not return public identity")?;
        }
        "start" => {
            daemon::start(setup.ok_or(usage)?)?;
            println!("started");
        }
        "stop" => {
            daemon::stop(role)?;
            println!("stopped");
        }
        "status" => println!("{}", daemon::status(role)?),
        _ => return Err(usage.into()),
    }
    Ok(())
}
#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hopterm-vpn: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match windows::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hopterm-vpn: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn main() -> std::process::ExitCode {
    eprintln!("The WireGuard/Rosenpass helper requires Linux, macOS or Windows.");
    std::process::ExitCode::FAILURE
}
