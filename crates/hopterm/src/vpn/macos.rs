//! AppleScript has no separate stdin for the privileged command. Only the
//! start action needs a payload. Bind that public JSON to a random filename
//! and its SHA-256. The helper independently checks both before parsing it.
use super::{LOST, Reply};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use tempfile::TempPath;
use uuid::Uuid;

#[cfg(target_os = "macos")]
use super::{VpnAction, client};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};

#[cfg(target_os = "macos")]
const DIR: &str = "/Library/PrivilegedHelperTools";
#[cfg(target_os = "macos")]
const NAME: &str = "io.github.mclol0.hopterm.vpn";

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Installation {
    Ready,
    MissingHelper,
    MissingTools,
}

#[cfg(target_os = "macos")]
impl Installation {
    pub(super) fn check() -> Self {
        // Never request administrator authorization for an untrusted path.
        let safe = |path: &Path, directory: bool| {
            path.symlink_metadata().is_ok_and(|m| {
                m.uid() == 0
                    && m.mode() & 0o6022 == 0
                    && m.mode() & 0o100 != 0
                    && if directory {
                        m.is_dir()
                    } else {
                        m.is_file() && m.nlink() == 1
                    }
            })
        };
        let dir = Path::new(DIR);
        if !safe(Path::new("/Library"), true) || !safe(dir, true) || !safe(&dir.join(NAME), false) {
            return Self::MissingHelper;
        }
        let tools = dir.join(format!("{NAME}-tools"));
        if !safe(&tools, true)
            || ["rosenpass", "wg", "wireguard-go"]
                .iter()
                .any(|name| !safe(&tools.join(name), false))
        {
            return Self::MissingTools;
        }
        Self::Ready
    }

    pub(super) fn issue(self) -> Option<&'static str> {
        match self {
            Self::Ready => None,
            Self::MissingHelper => Some("Install the root-owned HopTerm VPN helper for macOS."),
            Self::MissingTools => {
                Some("Check the root-owned wg, wireguard-go and rosenpass tools.")
            }
        }
    }
}

struct Request {
    action: String,
    // Holds the name until the OS prompt and helper both finish. Never pass
    // a user-selected path, key data or a routing string to a shell.
    _file: TempPath,
}

impl Request {
    fn stage(dir: &Path, input: &[u8]) -> Result<Self, String> {
        let err = "Could not create a private VPN pairing request.";
        let id = Uuid::new_v4().simple();
        let path = dir.join(format!("hopterm-vpn-{id}.json"));
        let mut file = File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| err)?;
        let path = TempPath::try_from_path(path).map_err(|_| err)?;
        let metadata = file.metadata().map_err(|_| err)?;
        if !metadata.is_file() || metadata.nlink() != 1 || metadata.mode() & 0o7777 != 0o600 {
            return Err(err.into());
        }
        file.write_all(input).map_err(|_| err)?;
        let hash = hex::encode(Sha256::digest(input));
        Ok(Self {
            action: format!("client-start-{id}-{hash}"),
            _file: path,
        })
    }
}

#[cfg(target_os = "macos")]
fn osascript() -> Command {
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LANG", "en_US.UTF-8")
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    cmd
}

// do shell script may strip the final LF or translate it to CR. osascript
// adds a line terminator of its own. Only a single protocol line is valid.
fn normalize(mut bytes: Vec<u8>) -> Reply {
    while matches!(bytes.last(), Some(b'\n' | b'\r')) {
        bytes.pop();
    }
    if bytes.is_empty() || bytes.iter().any(|b| b.is_ascii_control()) {
        return Err(LOST.into());
    }
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(target_os = "macos")]
pub(super) fn run(action: VpnAction) -> Reply {
    // Apple TN2065. The script text is fixed. The one argument comes from
    // the four operations below and is also quoted by AppleScript itself.
    const SCRIPT: &str = r#"on run argv
    set actionToken to item 1 of argv
    set helperCommand to "exec /Library/PrivilegedHelperTools/io.github.mclol0.hopterm.vpn " & quoted form of actionToken
    return do shell script helperCommand with administrator privileges
end run"#;
    let install = Installation::check();
    if let Some(issue) = install.issue()
        && (install == Installation::MissingHelper
            || matches!(action, VpnAction::Identity | VpnAction::Start(_)))
    {
        return Err(format!("{issue} See Setup & recovery."));
    }
    let request;
    let token: &str = match action {
        VpnAction::CheckGateway
        | VpnAction::InstallGateway { .. }
        | VpnAction::PrepareGateway { .. }
        | VpnAction::RemoveFirewall => {
            return Err("Gateway setup requires a direct SSH connection.".into());
        }
        VpnAction::Identity => "client-identity",
        VpnAction::Status => "client-status",
        VpnAction::Stop => "client-stop",
        VpnAction::Start(input) => {
            request = Request::stage(Path::new("/private/tmp"), &input)?;
            &request.action
        }
    };
    let child = osascript()
        .args(["-e", SCRIPT, token])
        .spawn()
        .map_err(|_| "Cannot open the macOS administrator prompt. See Setup & recovery.")?;
    normalize(client::finish(child)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_token_only_contains_a_random_id_and_bound_digest() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"{\"public\":\"$(x) ; \\\" \\n\"}";
        let path = {
            let request = Request::stage(dir.path(), payload).unwrap();
            let suffix = request.action.strip_prefix("client-start-").unwrap();
            let (id, hash) = suffix.split_once('-').unwrap();
            assert_eq!(id.len(), 32);
            assert_eq!(hash.len(), 64);
            assert!([id, hash].into_iter().all(|field| {
                field
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            }));
            let path = dir.path().join(format!("hopterm-vpn-{id}.json"));
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(bytes, payload);
            assert_eq!(hash, hex::encode(Sha256::digest(&bytes)));
            assert_eq!(path.metadata().unwrap().mode() & 0o7777, 0o600);
            path
        };
        assert!(!path.exists());
    }

    #[test]
    fn osascript_accepts_line_endings_but_never_extra_output() {
        for suffix in ["", "\n", "\r\n", "\r", "\n\n"] {
            assert_eq!(
                normalize(format!("started{suffix}").into_bytes()).unwrap(),
                b"started\n"
            );
            assert_eq!(
                normalize(format!("Connected{suffix}").into_bytes()).unwrap(),
                b"Connected\n"
            );
        }
        for bad in [
            "",
            "\r\n",
            "started\nother",
            "stopped\rConnected",
            "started\0",
        ] {
            assert!(normalize(bad.as_bytes().to_vec()).is_err());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "native macOS osascript public identity smoke test, no administrator privileges"]
    fn macos_osascript_roundtrip_public_identity() {
        // Generate a full-length synthetic identity entirely inside the
        // unprivileged shell. No network, keys, helper or files are needed.
        const PRINT: &str = r#"/usr/bin/awk 'BEGIN { printf "{\"wg\":\"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\",\"rp\":\""; for (i=0; i<10920; i++) printf "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"; print "\"}" }'"#;
        let script = format!("do shell script {PRINT:?}");
        let child = osascript().args(["-e", &script]).spawn().unwrap();
        let output = normalize(client::finish(child).unwrap()).unwrap();
        let identity = hopterm_vpn::Identity::decode(&output).unwrap();
        assert_eq!(identity.rp, "B".repeat(698880));
    }
}
