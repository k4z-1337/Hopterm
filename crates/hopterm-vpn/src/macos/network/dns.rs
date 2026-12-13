//! Publish one supplemental resolver in the dynamic store. Leave the user's
//! persistent service settings (including DHCP and search domains) intact.
use super::{Ipv4Addr, Result, State, command, run};
use std::{thread, time::Duration};

const SCUTIL: &str = "/usr/sbin/scutil";
const CHANGED: &str = "The HopTerm DNS entry changed. It was left untouched";

fn key(state: &State) -> String {
    format!("State:/Network/Service/HopTerm-{}/DNS", state.tag)
}

fn scutil(script: &str) -> Result<String> {
    let out = command(SCUTIL, &[], Some(script))?;
    String::from_utf8(out.stdout).map_err(|_| "Unexpected DNS service reply".into())
}

pub(super) fn script(state: &State) -> Option<String> {
    let ip = state.plan.dns?;
    Some(format!(
        "d.init\nd.add HopTermOwner {}\nd.add ServerAddresses * {ip}\n\
         d.add SupplementalMatchDomains * \"\"\nd.add SupplementalMatchOrders * # 1\n\
         add {}\n",
        state.tag,
        key(state)
    ))
}

pub(super) fn ours(state: &State, text: &str) -> Result<bool> {
    let Some(ip) = state.plan.dns else {
        return Ok(false);
    };
    if text.trim() == "No such key" {
        return Ok(false);
    }
    let has = |field: &str| text.lines().any(|l| l.trim() == field);
    if has(&format!("HopTermOwner : {}", state.tag)) && has(&format!("0 : {ip}")) {
        Ok(true)
    } else {
        Err(CHANGED.into())
    }
}

fn present(state: &State) -> Result<bool> {
    ours(state, &scutil(&format!("show {}\n", key(state)))?)
}

pub(super) fn primary(text: &str, ip: Ipv4Addr) -> bool {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("nameserver[0]"))
        .and_then(|s| s.trim().strip_prefix(':'))
        .is_some_and(|s| s.trim() == ip.to_string())
}

pub(super) fn installed(state: &State) -> Result<bool> {
    let Some(ip) = state.plan.dns else {
        return Ok(true);
    };
    Ok(present(state)? && primary(&run(SCUTIL, &["--dns"])?, ip))
}

pub(super) fn install(state: &State) -> Result<()> {
    let Some(input) = script(state) else {
        return Ok(());
    };
    scutil(&input)?;
    // configd updates the effective resolver list asynchronously.
    for _ in 0..30 {
        if installed(state)? {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("macOS did not select the requested VPN DNS resolver".into())
}

pub(super) fn remove(state: &State) -> Result<()> {
    if state.plan.dns.is_some() && present(state)? {
        scutil(&format!("remove {}\n", key(state)))?;
        if present(state)? {
            return Err("Cannot remove the HopTerm DNS entry".into());
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn check_absent(state: &State) -> Result<()> {
    if present(state)? {
        return Err("Unexpected test resolver".into());
    }
    // Stop must tolerate a start that never installed DNS.
    remove(state)
}
