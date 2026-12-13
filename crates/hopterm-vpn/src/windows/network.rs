//! Only the short-lived WireGuardNT adapter receives an address or DNS.
//! The only possible change on the uplink is a marked, active-store host
//! route. The caller journals Uplink before arming WFP or mutating routes.
use hopterm_vpn::{Plan, Role};
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::Ipv4Addr,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SYSTEM32: &str = r"C:\Windows\System32";
const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
const MODULES: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules";
const CONTROL: &str = include_str!("network/control.ps1");
const INVALID: &str = "Invalid Windows VPN network record";
const UNAVAILABLE: &str = "Could not run the Windows networking tools";
const INCOMPLETE: &str = "Cannot confirm the Windows VPN network configuration";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Uplink {
    index: u32,
    luid: u64,
    gateway: Ipv4Addr,
    prefix: Ipv4Net,
    metric: u16,
}

impl Uplink {
    fn validate(&self, plan: &Plan) -> Result<(), String> {
        if self.index == 0
            || self.luid == 0
            || self.gateway.is_loopback()
            || self.gateway.is_multicast()
            || self.gateway.is_broadcast()
            || self.prefix.network() != self.prefix.addr()
            || !self.prefix.contains(&plan.endpoint)
            || !(1024..8192).contains(&self.metric)
        {
            return Err(INVALID.into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Preflight,
    Activate,
    Healthy,
    Stop,
}

#[derive(Serialize)]
struct Request<'a> {
    action: Action,
    endpoint: Ipv4Addr,
    dns: Option<Ipv4Addr>,
    routes: Vec<Ipv4Net>,
    uplink: Option<&'a Uplink>,
    pin: bool,
    tunnel: u64,
}

impl<'a> Request<'a> {
    fn new(
        action: Action,
        plan: &Plan,
        uplink: Option<&'a Uplink>,
        tunnel: u64,
    ) -> Result<Self, String> {
        plan.validate()?;
        if plan.role != Role::Client {
            return Err("Windows supports the VPN client role only".into());
        }
        match (action, uplink) {
            (Action::Preflight, None) if tunnel == 0 => {}
            (Action::Activate | Action::Healthy | Action::Stop, Some(path))
                if tunnel != 0 && path.luid != tunnel =>
            {
                path.validate(plan)?;
            }
            _ => return Err(INVALID.into()),
        }
        let full = plan.routes.is_empty();
        // Keep the original default route. More-specific uplink routes stay
        // in place and WFP denies ordinary traffic outside the tunnel.
        let routes = if full {
            [0, 128]
                .map(|a| Ipv4Net::new_assert(Ipv4Addr::new(a, 0, 0, 0), 1))
                .to_vec()
        } else {
            plan.routes.clone()
        };
        Ok(Self {
            action,
            endpoint: plan.endpoint,
            dns: plan.dns,
            routes,
            uplink,
            pin: full && uplink.is_some_and(|u| u.prefix.prefix_len() < 2),
            tunnel,
        })
    }

    fn run(&self) -> Result<Vec<u8>, String> {
        // A fixed program and fixed script only. JSON travels over stdin,
        // never through a shell, argv, the environment or a script file.
        let request = serde_json::to_vec(self).map_err(|_| INVALID)?;
        let mut child = Command::new(POWERSHELL)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                CONTROL,
            ])
            .current_dir(SYSTEM32)
            .env_clear()
            .env("SystemRoot", r"C:\Windows")
            .env("WINDIR", r"C:\Windows")
            .env("SystemDrive", "C:")
            .env("Path", SYSTEM32)
            .env("PSModulePath", MODULES)
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| UNAVAILABLE)?;
        let sent = child
            .stdin
            .take()
            .is_some_and(|mut p| p.write_all(&request).is_ok());
        let deadline = Instant::now() + Duration::from_secs(45);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if sent && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Windows VPN network operation interrupted. Check local status and disconnect.".into());
                }
            }
        };
        if !status.success() {
            let message = match status.code() {
                Some(21) => {
                    "Connect directly over Wi-Fi or Ethernet. Check the gateway address and route."
                }
                Some(22) => {
                    "Disable IP forwarding and Internet Connection Sharing before starting the VPN."
                }
                Some(23) => {
                    "The VPN subnet or a requested route is already in use. Check for another VPN."
                }
                Some(24) => "The physical route to the gateway changed. Disconnect and retry.",
                Some(25) => "The new WireGuard adapter could not be verified.",
                Some(26) => "Windows could not configure the WireGuard adapter.",
                Some(27) => "Windows could not install or verify the VPN routes.",
                Some(28) => "The VPN DNS address must be reachable through the tunnel.",
                Some(29) => {
                    "Windows could not remove the owned VPN routes. Check local status and retry disconnect."
                }
                _ => UNAVAILABLE,
            };
            return Err(message.into());
        }
        let mut out = vec![];
        child
            .stdout
            .take()
            .ok_or(UNAVAILABLE)?
            .take(1025)
            .read_to_end(&mut out)
            .map_err(|_| UNAVAILABLE)?;
        if !sent || out.len() > 1024 {
            return Err(INCOMPLETE.into());
        }
        Ok(out)
    }

    fn confirmed(&self) -> Result<(), String> {
        if self.run()?.trim_ascii() == b"ok" {
            Ok(())
        } else {
            Err(INCOMPLETE.into())
        }
    }
}

pub(super) fn preflight(plan: &Plan) -> Result<Uplink, String> {
    let output = Request::new(Action::Preflight, plan, None, 0)?.run()?;
    let path: Uplink = serde_json::from_slice(&output).map_err(|_| INCOMPLETE)?;
    path.validate(plan)?;
    Ok(path)
}

pub(super) fn activate(plan: &Plan, uplink: &Uplink, luid: u64) -> Result<(), String> {
    Request::new(Action::Activate, plan, Some(uplink), luid)?.confirmed()
}

pub(super) fn healthy(plan: &Plan, uplink: &Uplink, luid: u64) -> Result<bool, String> {
    match Request::new(Action::Healthy, plan, Some(uplink), luid)?
        .run()?
        .trim_ascii()
    {
        b"ok" => Ok(true),
        b"incomplete" => Ok(false),
        _ => Err(INCOMPLETE.into()),
    }
}

pub(super) fn stop(plan: &Plan, uplink: &Uplink, luid: u64) -> Result<(), String> {
    Request::new(Action::Stop, plan, Some(uplink), luid)?.confirmed()
}

#[cfg(test)]
mod tests;
