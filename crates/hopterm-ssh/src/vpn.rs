//! One auxiliary SSH channel per reviewed gateway operation. The interactive
//! shell never sees the command, configuration, stdout or diagnostics.
use crate::{
    Outcome,
    connection::{self, Transport},
};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, client};
use std::{sync::mpsc::SyncSender, time::Duration};
use tokio::{
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};
use zeroize::Zeroizing;

const MAX_INPUT: usize = 2 * 1024 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 64 * 1024;
const MAX_REASON: usize = 200;
const INTERRUPTED: &str = "VPN request interrupted. Check gateway status before retrying.";
const FAILED: &str =
    "Gateway action failed. Choose Set up gateway to check the Linux tools and sudo access.";
const AUTH: &str = "Gateway administrator approval failed. Check your sudo access and password.";
const SETUP_FAILED: &str =
    "Could not run setup on this server. Verify administrator access and run Set up gateway again.";
const CHECK: &str = include_str!("gateway/check.sh");
const INSTALL: &str = include_str!("gateway/install.sh");
const PREPARE: &str = include_str!("gateway/prepare.sh");

/// Only the helper's own final "hopterm-vpn: " line is relayed, reduced to
/// printable ASCII and bounded. Any other server text stays hidden. A relayed
/// reason replaces the generic Set up gateway advice, which can point the
/// wrong way (for example when another program holds the WireGuard port).
fn reason(stderr: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stderr);
    let line = text
        .split(['\n', '\r'])
        .rev()
        .find_map(|line| line.strip_prefix("hopterm-vpn: "))?;
    let clean = line
        .chars()
        .filter(|c| matches!(c, ' '..='~'))
        .collect::<String>();
    let mut clean = clean.trim().trim_end_matches('.').trim_end().to_owned();
    if clean.len() > MAX_REASON {
        clean.truncate(MAX_REASON - 3);
        clean.push_str("...");
    }
    (!clean.is_empty()).then_some(clean)
}

fn failed(stderr: &[u8], relay: bool) -> String {
    match relay.then(|| reason(stderr)).flatten() {
        Some(reason) => format!("Gateway action failed: {reason}."),
        None => FAILED.into(),
    }
}

fn literal(script: &str) -> String {
    format!("'{}'", script.replace(char::from(39), "'\\''"))
}

pub enum VpnAction {
    CheckGateway,
    InstallGateway {
        forward: bool,
        package_sha256: String,
    },
    /// Open HopTerm's VPN ports in an active ufw, allow forwarding from the
    /// tunnel, let a confined wg read the gateway key and enable forwarding.
    /// Idempotent. See gateway/prepare.sh.
    /// `wg` is the WireGuard UDP port. Rosenpass always uses the next one.
    PrepareGateway {
        wg: u16,
    },
    /// Remove only what PrepareGateway added: rules commented "HopTerm VPN".
    RemoveFirewall,
    Identity,
    /// Serialized public keys and network settings only, supplied on stdin.
    Start(Vec<u8>),
    Stop,
    Status,
}

impl VpnAction {
    fn invocation(self, password: bool, managed: bool) -> Outcome<(String, Vec<u8>)> {
        let helper = if managed {
            "/usr/lib/hopterm/gateway/hopterm-vpn"
        } else {
            "/usr/bin/hopterm-vpn"
        };
        let (command, payload) = match self {
            Self::CheckGateway => {
                if password {
                    return Err(AUTH);
                }
                return Ok((
                    format!("/bin/sh -c {} hopterm-check", literal(CHECK)),
                    vec![],
                ));
            }
            Self::InstallGateway {
                forward,
                package_sha256,
            } => {
                if package_sha256.len() != 64
                    || !package_sha256.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return Err("Invalid signed gateway checksum");
                }
                let mode = if forward { "forward" } else { "keep" };
                let digest = package_sha256.to_ascii_lowercase();
                (
                    format!(
                        "/bin/bash -c {} hopterm-install {mode} {digest}",
                        literal(INSTALL)
                    ),
                    vec![],
                )
            }
            Self::PrepareGateway { wg } => {
                if !(1024..=65534).contains(&wg) {
                    return Err("Invalid VPN ports");
                }
                (
                    format!(
                        "/bin/bash -c {} hopterm-prepare apply {wg} {}",
                        literal(PREPARE),
                        wg + 1
                    ),
                    vec![],
                )
            }
            Self::RemoveFirewall => (
                format!("/bin/bash -c {} hopterm-prepare remove", literal(PREPARE)),
                vec![],
            ),
            Self::Identity => (format!("{helper} gateway-identity"), vec![]),
            Self::Start(input) => {
                if input.is_empty() || input.len() > MAX_INPUT {
                    return Err("Invalid VPN gateway request size");
                }
                (format!("{helper} gateway-start"), input)
            }
            Self::Stop => (format!("{helper} gateway-stop"), vec![]),
            Self::Status => (format!("{helper} gateway-status"), vec![]),
        };
        // Only compiled-in programs and enum values go into the command. In
        // password mode explicitly separate the sudo prompt from the payload.
        let command = if password {
            let wrapper = literal(&format!(
                "printf HT_ADMIN_READY >&2; IFS= read -r ack && [ \"$ack\" = HT_RUN ] || exit 1; exec {command}"
            ));
            format!("/usr/bin/sudo -k -S -p HT_ADMIN_PROMPT -- /bin/bash -c {wrapper}")
        } else if command.starts_with("/bin/bash ") {
            format!("/usr/bin/sudo -k -n -- {command}")
        } else {
            format!("sudo -n {command}")
        };
        Ok((command, payload))
    }
}

/// Use a fresh sync_channel(1) for each action. A disconnected reply means
/// that the outcome is unknown. Never replay a request on another session.
pub struct VpnRequest {
    pub action: VpnAction,
    /// Explicitly supplied server sudo password, never the SSH login or vault key.
    pub sudo: Option<Zeroizing<String>>,
    pub reply: SyncSender<Result<Vec<u8>, String>>,
}

impl VpnRequest {
    pub(crate) fn refuse(&self) {
        let _ = self.reply.try_send(Err(
            "VPN requires a direct SSH shell with a previously verified Linux host key.".into(),
        ));
    }
}

pub(crate) struct Manager {
    allowed: bool,
    // Dropping the shell aborts outstanding work before draining SFTP jobs.
    active: JoinSet<()>,
}

impl Manager {
    pub(crate) fn new(allowed: bool) -> Self {
        Self {
            allowed,
            active: JoinSet::new(),
        }
    }

    pub(crate) fn submit(&mut self, transport: &Transport, request: VpnRequest) {
        if !self.allowed || transport.is_closed() {
            return request.refuse();
        }
        self.active.try_join_next();
        if !self.active.is_empty() {
            let _ = request
                .reply
                .try_send(Err("Another VPN request is in progress.".into()));
            return;
        }
        let transport = transport.clone();
        self.active.spawn(async move {
            let result = invoke(&transport, request.action, request.sudo).await;
            let _ = request.reply.try_send(result);
        });
    }
}

async fn authorize(
    rx: &mut ChannelReadHalf,
    tx: &ChannelWriteHalf<client::Msg>,
    mut password: Zeroizing<String>,
) -> Outcome<()> {
    let mut buf = Vec::new();
    let mut sent = false;
    loop {
        match rx.wait().await {
            Some(ChannelMsg::ExtendedData { data, ext: 1 }) if buf.len() + data.len() <= 4096 => {
                buf.extend_from_slice(&data);
                if buf.ends_with(b"HT_ADMIN_READY") {
                    tx.data(&b"HT_RUN\n"[..]).await.map_err(|_| INTERRUPTED)?;
                    return Ok(());
                }
                if buf.ends_with(b"HT_ADMIN_PROMPT") {
                    if sent {
                        return Err(AUTH);
                    }
                    password.push('\n');
                    tx.data(password.as_bytes())
                        .await
                        .map_err(|_| INTERRUPTED)?;
                    sent = true;
                    buf.clear();
                }
            }
            Some(ChannelMsg::WindowAdjusted { .. } | ChannelMsg::XonXoff { .. }) => (),
            _ => return Err(AUTH),
        }
    }
}

async fn invoke(
    transport: &Transport,
    action: VpnAction,
    sudo: Option<Zeroizing<String>>,
) -> Result<Vec<u8>, String> {
    if sudo
        .as_ref()
        .is_some_and(|s| s.is_empty() || s.len() > 1024 || s.contains(['\r', '\n', '\0']))
    {
        return Err(AUTH.into());
    }
    // Fixed setup scripts: no helper lookup, no relayed text, more time.
    let install = matches!(
        action,
        VpnAction::InstallGateway { .. }
            | VpnAction::PrepareGateway { .. }
            | VpnAction::RemoveFirewall
    );
    // The fixed scripts report through stdout. Only the helper itself may
    // explain a failure, and only through its sanitized final error line.
    let relay = !install && !matches!(action, VpnAction::CheckGateway);
    // Recheck each operation on the same pinned session. A failed lookup must
    // never silently replay a privileged command against a different helper.
    let managed = if install || matches!(action, VpnAction::CheckGateway) {
        false
    } else {
        let cmd = format!("/bin/sh -c {} hopterm-route", literal(CHECK));
        match exchange(transport, cmd, Vec::new(), None, false, false)
            .await?
            .as_slice()
        {
            b"private\n" => true,
            b"legacy\n" => false,
            b"missing\n" => {
                return Err(
                    "No usable gateway helper. Choose Set up gateway to install the isolated tools."
                        .into(),
                );
            }
            _ => {
                return Err(
                    "Unable to verify the gateway helper. Choose Set up gateway to check its installation."
                        .into(),
                );
            }
        }
    };
    let (command, input) = action.invocation(sudo.is_some(), managed)?;
    exchange(transport, command, input, sudo, install, relay).await
}

async fn exchange(
    transport: &Transport,
    command: String,
    input: Vec<u8>,
    sudo: Option<Zeroizing<String>>,
    install: bool,
    relay: bool,
) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut channel = timeout_at(deadline, transport.channel_open_session())
        .await
        .map_err(|_| INTERRUPTED)?
        .map_err(|_| "Cannot open VPN helper channel")?;
    let setup = timeout_at(deadline, async {
        channel.exec(true, command).await.map_err(|_| INTERRUPTED)?;
        connection::accepted(&mut channel).await
    })
    .await
    .unwrap_or(Err(INTERRUPTED));
    let (mut rx, tx) = channel.split();
    // Drain replies concurrently so a full SSH receive window cannot stall
    // this transport's interactive shell during a large public key upload.
    let finish = if install {
        deadline + Duration::from_secs(540)
    } else {
        deadline
    };
    let result = timeout_at(finish, async {
        setup?;
        if let Some(password) = sudo {
            timeout_at(deadline, authorize(&mut rx, &tx, password))
                .await
                .map_err(|_| AUTH)??;
        }
        let write = async {
            if !input.is_empty() {
                tx.data_bytes(input)
                    .await
                    .map_err(|_| String::from(INTERRUPTED))?;
            }
            tx.eof().await.map_err(|_| String::from(INTERRUPTED))
        };
        let ((), output) = tokio::try_join!(write, read(&mut rx, relay)).map_err(|error| {
            if install && error == FAILED {
                SETUP_FAILED.into()
            } else {
                error
            }
        })?;
        if transport.is_closed() {
            return Err(INTERRUPTED.into());
        }
        Ok(output)
    })
    .await
    .unwrap_or_else(|_| Err(INTERRUPTED.into()));
    if result.is_err() {
        let _ = timeout(Duration::from_millis(250), tx.close()).await;
    }
    result
}

async fn read(rx: &mut ChannelReadHalf, relay: bool) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let mut succeeded = false;
    let mut eof = false;
    let mut diagnostics = Vec::new();
    loop {
        match rx.wait().await {
            Some(ChannelMsg::Data { data }) if !eof => {
                if output.len() + data.len() > MAX_OUTPUT {
                    return Err("VPN gateway reply too large".into());
                }
                output.extend_from_slice(&data);
            }
            Some(ChannelMsg::ExtendedData { data, .. }) if !eof => {
                if diagnostics.len() + data.len() > MAX_DIAGNOSTICS {
                    return Err(FAILED.into());
                }
                diagnostics.extend_from_slice(&data);
            }
            Some(ChannelMsg::WindowAdjusted { .. } | ChannelMsg::XonXoff { .. }) => (),
            Some(ChannelMsg::Eof) if !eof => eof = true,
            Some(ChannelMsg::ExitStatus { exit_status: 0 }) if !succeeded => succeeded = true,
            Some(ChannelMsg::ExitStatus { .. }) => return Err(failed(&diagnostics, relay)),
            Some(ChannelMsg::ExitSignal { .. } | ChannelMsg::Failure) => return Err(FAILED.into()),
            Some(ChannelMsg::Close) if succeeded => return Ok(output),
            _ => return Err(INTERRUPTED.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_helpers_final_error_line_is_relayed_as_printable_ascii() {
        assert_eq!(
            failed(
                b"noise\nhopterm-vpn: first\nhopterm-vpn: Disconnect the existing VPN first\n",
                true
            ),
            "Gateway action failed: Disconnect the existing VPN first."
        );
        let peer = failed(
            b"hopterm-vpn: Could not configure the WireGuard peer. VPN setup incomplete. Disconnect to remove any remaining network rules.\n",
            true,
        );
        assert!(peer.contains("Could not configure the WireGuard peer"));
        assert!(!peer.contains("Set up gateway"));
        assert_eq!(
            reason(b"hopterm-vpn: bad\x1b[2J\x07 key\t\xff\xfe here.\r\n").as_deref(),
            Some("bad[2J key here")
        );
        let long = format!("hopterm-vpn: {}\n", "x".repeat(5000));
        let cut = reason(long.as_bytes()).unwrap();
        assert!(cut.len() <= MAX_REASON && cut.ends_with("..."));
        for missing in [
            &b""[..],
            b"sudo: a password is required\n",
            b"fixture-diagnostic\x1b[2J",
            b" hopterm-vpn: indented\n",
            b"hopterm-vpn: \x1b\x07\n",
            b"HT_ADMIN_READY",
        ] {
            assert_eq!(reason(missing), None);
            assert_eq!(failed(missing, true), FAILED);
        }
        // Setup scripts and the preflight never relay server text.
        assert_eq!(failed(b"hopterm-vpn: secret\n", false), FAILED);
    }

    #[test]
    fn setup_and_check_pin_the_same_gateway_helper() {
        fn pin(script: &str) -> &str {
            let pins = script
                .lines()
                .filter_map(|line| line.strip_prefix("current="))
                .collect::<Vec<_>>();
            assert_eq!(pins.len(), 1);
            assert!(pins[0].len() == 64 && pins[0].bytes().all(|b| b.is_ascii_hexdigit()));
            pins[0]
        }
        assert_eq!(pin(CHECK), pin(INSTALL));
        assert_eq!(
            INSTALL
                .matches("k4z-1337/Hopterm/releases/download/v")
                .count(),
            1
        );
    }

    #[test]
    fn prepare_passes_only_validated_port_numbers_to_its_fixed_script() {
        for wg in [0, 80, 1023, 65535] {
            assert!(
                VpnAction::PrepareGateway { wg }
                    .invocation(false, true)
                    .is_err()
            );
        }
        let (cmd, stdin) = VpnAction::PrepareGateway { wg: 51830 }
            .invocation(false, true)
            .unwrap();
        assert!(stdin.is_empty());
        assert!(cmd.starts_with("/usr/bin/sudo -k -n -- /bin/bash -c '#!/bin/bash"));
        assert!(cmd.ends_with("' hopterm-prepare apply 51830 51831"));
        let (cmd, _) = VpnAction::RemoveFirewall.invocation(true, true).unwrap();
        assert!(cmd.starts_with("/usr/bin/sudo -k -S -p HT_ADMIN_PROMPT -- /bin/bash -c "));
        assert!(cmd.ends_with(" hopterm-prepare remove'"));
        // The script never touches other firewall rules or default policies.
        for line in PREPARE.lines().filter(|l| l.contains("\"$ufw\"")) {
            assert!(
                !line.contains("default") && !line.contains("disable") && !line.contains("reset"),
                "{line}"
            );
        }
        assert!(PREPARE.contains("comment \"$tag\""));
        assert!(PREPARE.contains("tag='HopTerm VPN'"));
        assert!(!PREPARE.contains("wgvm") && !PREPARE.contains("47862"));
    }

    #[test]
    fn start_only_accepts_bounded_stdin_and_never_expands_the_command() {
        assert!(VpnAction::Start(vec![]).invocation(false, false).is_err());
        assert!(
            VpnAction::Start(vec![0; MAX_INPUT + 1])
                .invocation(false, false)
                .is_err()
        );
        let mut payload = b"public key\n;\x00$()".to_vec();
        payload.resize(MAX_INPUT, 7);
        let (command, stdin) = VpnAction::Start(payload.clone())
            .invocation(false, false)
            .unwrap();
        assert_eq!(command, "sudo -n /usr/bin/hopterm-vpn gateway-start");
        assert_eq!(stdin, payload);
    }

    #[test]
    fn only_fixed_helpers_and_a_hex_package_digest_can_reach_sudo() {
        for bad in ["", "0", &"g".repeat(64), &format!("{};", "0".repeat(63))] {
            let action = VpnAction::InstallGateway {
                forward: false,
                package_sha256: bad.into(),
            };
            assert!(action.invocation(false, false).is_err());
        }
        for (managed, path) in [
            (true, "/usr/lib/hopterm/gateway/hopterm-vpn"),
            (false, "/usr/bin/hopterm-vpn"),
        ] {
            for action in [
                VpnAction::Start(vec![1]),
                VpnAction::Status,
                VpnAction::Stop,
                VpnAction::Identity,
            ] {
                let (cmd, _) = action.invocation(false, managed).unwrap();
                assert!(cmd.starts_with(&format!("sudo -n {path} gateway-")));
            }
        }
    }
}
