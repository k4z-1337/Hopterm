//! The caller runs this module on a worker thread. Do not forward untrusted
//! stdout or stderr directly to the UI, even when the command has failed.
use super::{LOST, Reply, VpnAction};
use std::{io::Read, process::Child};

const MAX_REPLY: u64 = 1024 * 1024;
const FAILED: &str = "The local VPN helper failed or approval was cancelled. Check local status and the setup guide. Use Disconnect if protection is still active.";

fn validate(action: &VpnAction) -> Result<(), String> {
    if let VpnAction::Start(input) = action
        && (input.is_empty() || input.len() as u64 > hopterm_vpn::LIMIT)
    {
        return Err("Invalid VPN request size.".into());
    }
    Ok(())
}

pub(super) fn run(action: VpnAction) -> Reply {
    validate(&action)?;
    #[cfg(target_os = "macos")]
    {
        super::macos::run(action)
    }
    #[cfg(target_os = "linux")]
    {
        linux(action)
    }
}

#[cfg(target_os = "linux")]
fn linux(action: VpnAction) -> Reply {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let (op, input) = match action {
        VpnAction::CheckGateway
        | VpnAction::InstallGateway { .. }
        | VpnAction::PrepareGateway { .. }
        | VpnAction::RemoveFirewall => {
            return Err("Gateway setup requires a direct SSH connection.".into());
        }
        VpnAction::Identity => ("client-identity", None),
        VpnAction::Status => ("client-status", None),
        VpnAction::Stop => ("client-stop", None),
        VpnAction::Start(data) => ("client-start", Some(data)),
    };
    let mut child = Command::new("/usr/bin/pkexec")
        .args(["--disable-internal-agent", "/usr/bin/hopterm-vpn", op])
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install pkexec and the Linux VPN helper. See Setup & recovery.")?;
    if let Some(data) = input
        && !child
            .stdin
            .take()
            .is_some_and(|mut w| w.write_all(&data).is_ok())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(FAILED.into());
    }
    finish(child)
}

fn read(stdout: impl Read) -> Reply {
    let mut bytes = Vec::new();
    stdout
        .take(MAX_REPLY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| LOST)?;
    if bytes.len() as u64 > MAX_REPLY {
        return Err(LOST.into());
    }
    Ok(bytes)
}

pub(super) fn finish(mut child: Child) -> Reply {
    let result = child
        .stdout
        .take()
        .ok_or_else(|| LOST.to_owned())
        .and_then(read);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return result;
    }
    if !child.wait().map_err(|_| LOST)?.success() {
        return Err(FAILED.into());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_local_vpn_requests_and_replies() {
        assert!(validate(&VpnAction::Start(vec![])).is_err());
        assert!(validate(&VpnAction::Start(vec![0; hopterm_vpn::LIMIT as usize])).is_ok());
        assert!(validate(&VpnAction::Start(vec![0; hopterm_vpn::LIMIT as usize + 1])).is_err());
        assert_eq!(
            read(&vec![1; MAX_REPLY as usize][..]).unwrap().len() as u64,
            MAX_REPLY
        );
        assert!(read(std::io::repeat(1)).is_err());
    }
}
