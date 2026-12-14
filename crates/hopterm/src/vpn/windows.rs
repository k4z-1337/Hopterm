//! UAC launches fixed operations only. The public pairing request is bound to
//! its digest, and only the protected installation can publish a response.
use super::{LOST, Reply, VpnAction};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempPath;
use uuid::Uuid;
mod install;

const ROOT: &str = r"C:\Program Files\HopTerm VPN";
const TEMP: &str = r"C:\Windows\Temp";
const SHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
const FAILED: &str = "Administrator approval was cancelled or the VPN helper failed. Check local status before retrying.";
const IDENTITY: &str =
    "Use the Windows account that set up the VPN and disconnect any active session first.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Installation {
    Ready,
    MissingHelper,
    MissingTools,
}
impl Installation {
    pub(super) fn check() -> Self {
        let root = Path::new(ROOT);
        let ok = |name: &str, dir: bool| {
            root.join(name).symlink_metadata().is_ok_and(|m| {
                m.file_attributes() & 0x400 == 0 && if dir { m.is_dir() } else { m.is_file() }
            })
        };
        if !ok("", true)
            || !ok("responses", true)
            || !ok("hopterm-vpn.exe", false)
            || !ok("HopTerm.install", false)
            || !fs::read(root.join("HopTerm.install")).is_ok_and(|m| m == b"HopTerm VPN 1")
        {
            return Self::MissingHelper;
        }
        if !ok("rosenpass.exe", false) || !ok("wireguard.dll", false) {
            return Self::MissingTools;
        }
        Self::Ready
    }
    pub(super) fn issue(self) -> Option<&'static str> {
        match self {
            Self::Ready => None,
            Self::MissingHelper => Some("Install the Windows VPN tools to connect this PC."),
            Self::MissingTools => {
                Some("Windows VPN tools are incomplete. Disconnect before repairing them.")
            }
        }
    }
}

fn shell() -> Command {
    let mut cmd = Command::new(SHELL);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .current_dir(r"C:\Windows\System32")
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

pub(super) fn setup() -> Reply {
    install::run()?;
    if Installation::check() != Installation::Ready {
        return Err("Could not confirm installation. Check Setup & recovery.".into());
    }
    Ok(b"installed\n".to_vec())
}

struct Request {
    token: String,
    reply: PathBuf,
    _input: Option<TempPath>,
}
impl Request {
    fn stage(action: VpnAction, dir: &Path) -> Result<Self, String> {
        let id = Uuid::new_v4().simple().to_string();
        let mut input = None;
        let token = match action {
            VpnAction::CheckGateway
            | VpnAction::InstallGateway { .. }
            | VpnAction::PrepareGateway { .. }
            | VpnAction::RemoveFirewall => {
                return Err("Gateway setup requires a direct SSH connection.".into());
            }
            VpnAction::Identity => format!("client-identity.{id}"),
            VpnAction::Status => format!("client-status.{id}"),
            VpnAction::Stop => format!("client-stop.{id}"),
            VpnAction::Start(data) => {
                let err = "Cannot stage the public VPN pairing request.";
                let pair: hopterm_vpn::Setup = serde_json::from_slice(&data).map_err(|_| err)?;
                pair.validate()?;
                if pair.plan.role != hopterm_vpn::Role::Client
                    || data.len() as u64 > hopterm_vpn::LIMIT
                {
                    return Err(err.into());
                }
                let path = dir.join(format!("hopterm-{id}.json"));
                let mut file = File::options()
                    .write(true)
                    .create_new(true)
                    .share_mode(1)
                    .open(&path)
                    .map_err(|_| err)?;
                input = Some(TempPath::try_from_path(path).map_err(|_| err)?);
                file.write_all(&data)
                    .and_then(|_| file.sync_all())
                    .map_err(|_| err)?;
                format!("client-start.{id}.{}", hex::encode(Sha256::digest(&data)))
            }
        };
        Ok(Self {
            token,
            reply: Path::new(ROOT).join("responses").join(id),
            _input: input,
        })
    }

    fn script(&self) -> String {
        let permissions = include_str!("../../../hopterm-vpn/src/windows/permissions.ps1");
        // No SSH account, address, path from the user, key or DNS value
        // appears in this command. Do not wait for the long-running worker.
        format!(
            r#"{permissions}
Confirm-HopTermPath '{ROOT}' $true $true
Confirm-HopTermPath '{ROOT}\responses' $true $true
Confirm-HopTermPath '{ROOT}\hopterm-vpn.exe' $false $true
$p=Start-Process -FilePath '{ROOT}\hopterm-vpn.exe' -ArgumentList '{}' -WorkingDirectory '{ROOT}' -Verb RunAs -WindowStyle Hidden -PassThru
for($i=0;$i -lt 1800;$i++){{
  if([IO.File]::Exists('{}')){{exit 0}}
  if($p.HasExited){{if([IO.File]::Exists('{}')){{exit 0}};exit 1}}
  Start-Sleep -Milliseconds 100
}}
exit 1"#,
            self.token,
            self.reply.display(),
            self.reply.display()
        )
    }
}

pub(super) fn run(action: VpnAction) -> Reply {
    let install = Installation::check();
    if let Some(issue) = install.issue()
        && (install == Installation::MissingHelper
            || matches!(action, VpnAction::Identity | VpnAction::Start(_)))
    {
        return Err(issue.into());
    }
    let request = Request::stage(action, Path::new(TEMP))?;
    if request.reply.try_exists().map_err(|_| LOST)? {
        return Err(LOST.into());
    }
    let status = shell().arg(request.script()).status().map_err(|_| FAILED)?;
    if !status.success() {
        return Err(FAILED.into());
    }
    let mut reply = Vec::new();
    File::open(&request.reply)
        .map_err(|_| LOST)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut reply)
        .map_err(|_| LOST)?;
    if reply.len() > 1024 * 1024 {
        return Err(LOST.into());
    }
    outcome(&request.token, reply)
}

/// A failure reply starts with a fixed outcome line. Helpers from 1.6.8 add
/// a second line with their own error, which is shown after the advice only
/// as bounded printable ASCII. Older helpers send the outcome line alone.
fn outcome(token: &str, reply: Vec<u8>) -> Reply {
    let (head, rest) = match reply.iter().position(|&b| b == b'\n') {
        Some(i) => (&reply[..i], &reply[i + 1..]),
        None => (&reply[..], &[][..]),
    };
    let advice = match head {
        b"failed" if token.starts_with("client-identity.") => IDENTITY,
        b"failed" => "The Windows VPN helper failed. Check Setup & recovery.",
        b"guarded" => {
            "VPN setup stopped. The kill switch may still be active. Choose Disconnect before retrying."
        }
        b"conflict" => {
            "Check your physical connection, IP forwarding and conflicting VPN routes. Disconnect before retrying."
        }
        _ => return Ok(reply),
    };
    match std::str::from_utf8(rest).ok().and_then(hopterm_vpn::reason) {
        Some(reason) => Err(format!("{advice} Reason: {reason}.")),
        None => Err(advice.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_requests_only_pass_fixed_actions_and_hex() {
        let dir = tempfile::tempdir().unwrap();
        let id = |byte: u8| hopterm_vpn::Identity {
            wg: base64ct::Base64::encode_string(&[byte; 32]),
            rp: base64ct::Base64::encode_string(&vec![byte; hopterm_vpn::RP_BYTES]),
        };
        use base64ct::Encoding;
        let setup = hopterm_vpn::Setup {
            plan: hopterm_vpn::Plan::client("192.0.2.221", Some("198.51.100.16/28"), "").unwrap(),
            own: id(1),
            peer: id(2),
        };
        let json = serde_json::to_vec(&setup).unwrap();
        let req = Request::stage(VpnAction::Start(json.clone()), dir.path()).unwrap();
        let parts = req.token.split('.').collect::<Vec<_>>();
        assert_eq!(parts[0], "client-start");
        assert_eq!(parts[1].len(), 32);
        assert_eq!(parts[2], hex::encode(Sha256::digest(&json)));
        assert!(!req.script().contains("192.0.2.221"));
        let path = dir.path().join(format!("hopterm-{}.json", parts[1]));
        assert_eq!(fs::read(&path).unwrap(), json);
        drop(req);
        assert!(!path.exists());
        assert!(Request::stage(VpnAction::Start(vec![]), dir.path()).is_err());
    }

    #[test]
    fn helper_failures_show_advice_then_the_sanitized_reason() {
        let start = "client-start.x.y";
        // Replies from helpers up to 1.6.7 keep their exact messages.
        assert_eq!(
            outcome(start, b"guarded\n".to_vec()).unwrap_err(),
            "VPN setup stopped. The kill switch may still be active. Choose Disconnect before retrying."
        );
        assert_eq!(
            outcome("client-identity.x", b"failed\n".to_vec()).unwrap_err(),
            IDENTITY
        );
        let shown = outcome(
            start,
            b"guarded\nThe HopTerm VPN filter policy has changed. No rules were removed\n".to_vec(),
        )
        .unwrap_err();
        assert_eq!(
            shown,
            "VPN setup stopped. The kill switch may still be active. Choose Disconnect before retrying. Reason: The HopTerm VPN filter policy has changed. No rules were removed."
        );
        let identity = outcome(
            "client-identity.x",
            b"failed\nDisconnect the existing VPN first\n".to_vec(),
        )
        .unwrap_err();
        assert!(identity.starts_with(IDENTITY));
        assert!(identity.ends_with("Reason: Disconnect the existing VPN first."));
        let conflict =
            outcome(start, b"conflict\nThe VPN subnet is in use\n".to_vec()).unwrap_err();
        assert!(conflict.starts_with("Check your physical connection"));
        assert!(conflict.ends_with("Reason: The VPN subnet is in use."));
        let hostile = outcome(
            start,
            format!("failed\n\x1b]0;x\x07{}\nsecond\n", "z".repeat(900)).into_bytes(),
        )
        .unwrap_err();
        assert!(!hostile.contains('\x1b') && !hostile.contains('\n'));
        assert!(hostile.len() < 300);
        assert_eq!(
            outcome(start, b"failed\n\xff\xfe\n".to_vec()).unwrap_err(),
            "The Windows VPN helper failed. Check Setup & recovery."
        );
        // Success replies pass through untouched.
        for ok in [&b"started\n"[..], b"Stopped\n", b"{\"wg\":\"x\"}\n"] {
            assert_eq!(outcome(start, ok.to_vec()).unwrap(), ok);
        }
    }
}
