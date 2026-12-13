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
const INTERRUPTED: &str = "VPN request interrupted. Check gateway status before retrying.";
const FAILED: &str =
    "Gateway action failed. Choose Set up gateway to check the Linux tools and sudo access.";
const AUTH: &str = "Gateway administrator approval failed. Check your sudo access and password.";
const SETUP_FAILED: &str =
    "Could not run setup on this server. Verify administrator access and run Set up gateway again.";
const CHECK: &str = include_str!("gateway/check.sh");
const INSTALL: &str = include_str!("gateway/install.sh");

fn literal(script: &str) -> String {
    format!("'{}'", script.replace(char::from(39), "'\\''"))
}

pub enum VpnAction {
    CheckGateway,
    InstallGateway {
        forward: bool,
    },
    Identity,
    /// Serialized public keys and network settings only, supplied on stdin.
    Start(Vec<u8>),
    Stop,
    Status,
}

impl VpnAction {
    fn invocation(self, password: bool) -> Outcome<(String, Vec<u8>)> {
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
            Self::InstallGateway { forward } => (
                format!(
                    "/bin/bash -c {} hopterm-install {}",
                    literal(INSTALL),
                    if forward { "forward" } else { "keep" }
                ),
                vec![],
            ),
            Self::Identity => ("/usr/bin/hopterm-vpn gateway-identity".into(), vec![]),
            Self::Start(input) => {
                if input.is_empty() || input.len() > MAX_INPUT {
                    return Err("Invalid VPN gateway request size");
                }
                ("/usr/bin/hopterm-vpn gateway-start".into(), input)
            }
            Self::Stop => ("/usr/bin/hopterm-vpn gateway-stop".into(), vec![]),
            Self::Status => ("/usr/bin/hopterm-vpn gateway-status".into(), vec![]),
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
            let _ = request.reply.try_send(result.map_err(String::from));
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
) -> Outcome<Vec<u8>> {
    if sudo
        .as_ref()
        .is_some_and(|s| s.is_empty() || s.len() > 1024 || s.contains(['\r', '\n', '\0']))
    {
        return Err(AUTH);
    }
    let install = matches!(action, VpnAction::InstallGateway { .. });
    let (command, input) = action.invocation(sudo.is_some())?;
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
                tx.data_bytes(input).await.map_err(|_| INTERRUPTED)?;
            }
            tx.eof().await.map_err(|_| INTERRUPTED)
        };
        let ((), output) = tokio::try_join!(write, read(&mut rx)).map_err(|error| {
            if install && error == FAILED {
                SETUP_FAILED
            } else {
                error
            }
        })?;
        if transport.is_closed() {
            return Err(INTERRUPTED);
        }
        Ok(output)
    })
    .await
    .unwrap_or(Err(INTERRUPTED));
    if result.is_err() {
        let _ = timeout(Duration::from_millis(250), tx.close()).await;
    }
    result
}

async fn read(rx: &mut ChannelReadHalf) -> Outcome<Vec<u8>> {
    let mut output = Vec::new();
    let mut succeeded = false;
    let mut eof = false;
    let mut diagnostics = 0;
    loop {
        match rx.wait().await {
            Some(ChannelMsg::Data { data }) if !eof => {
                if output.len() + data.len() > MAX_OUTPUT {
                    return Err("VPN gateway reply too large");
                }
                output.extend_from_slice(&data);
            }
            Some(ChannelMsg::ExtendedData { data, .. }) if !eof => {
                diagnostics += data.len();
                if diagnostics > 64 * 1024 {
                    return Err(FAILED);
                }
            }
            Some(ChannelMsg::WindowAdjusted { .. } | ChannelMsg::XonXoff { .. }) => (),
            Some(ChannelMsg::Eof) if !eof => eof = true,
            Some(ChannelMsg::ExitStatus { exit_status: 0 }) if !succeeded => succeeded = true,
            Some(
                ChannelMsg::ExitStatus { .. } | ChannelMsg::ExitSignal { .. } | ChannelMsg::Failure,
            ) => return Err(FAILED),
            Some(ChannelMsg::Close) if succeeded => return Ok(output),
            _ => return Err(INTERRUPTED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_only_accepts_bounded_stdin_and_never_expands_the_command() {
        assert!(VpnAction::Start(vec![]).invocation(false).is_err());
        assert!(
            VpnAction::Start(vec![0; MAX_INPUT + 1])
                .invocation(false)
                .is_err()
        );
        let mut payload = b"public key\n;\x00$()".to_vec();
        payload.resize(MAX_INPUT, 7);
        let (command, stdin) = VpnAction::Start(payload.clone()).invocation(false).unwrap();
        assert_eq!(command, "sudo -n /usr/bin/hopterm-vpn gateway-start");
        assert_eq!(stdin, payload);
    }
}
