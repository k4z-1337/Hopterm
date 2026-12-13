//! One auxiliary SSH channel per reviewed gateway operation. The interactive
//! shell never sees the command, configuration, stdout or diagnostics.
use crate::{
    Outcome,
    connection::{self, Transport},
};
use russh::{ChannelMsg, ChannelReadHalf};
use std::{sync::mpsc::SyncSender, time::Duration};
use tokio::{
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};

const MAX_INPUT: usize = 2 * 1024 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const INTERRUPTED: &str = "VPN request interrupted. Check gateway status before retrying.";
const FAILED: &str =
    "Gateway helper failed. Check installation and noninteractive sudo permissions.";

pub enum VpnAction {
    Identity,
    /// Serialized public keys and network settings only, supplied on stdin.
    Start(Vec<u8>),
    Stop,
    Status,
}

impl VpnAction {
    fn invocation(self) -> Outcome<(&'static str, Vec<u8>)> {
        // No user-provided strings are ever interpolated into an SSH exec.
        Ok(match self {
            Self::Identity => ("sudo -n /usr/bin/hopterm-vpn gateway-identity", vec![]),
            Self::Start(input) => {
                if input.is_empty() || input.len() > MAX_INPUT {
                    return Err("Invalid VPN gateway request size");
                }
                ("sudo -n /usr/bin/hopterm-vpn gateway-start", input)
            }
            Self::Stop => ("sudo -n /usr/bin/hopterm-vpn gateway-stop", vec![]),
            Self::Status => ("sudo -n /usr/bin/hopterm-vpn gateway-status", vec![]),
        })
    }
}

/// Use a fresh sync_channel(1) for each action. A disconnected reply means
/// that the outcome is unknown. Never replay a request on another session.
pub struct VpnRequest {
    pub action: VpnAction,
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
            let result = invoke(&transport, request.action).await;
            let _ = request.reply.try_send(result.map_err(String::from));
        });
    }
}

async fn invoke(transport: &Transport, action: VpnAction) -> Outcome<Vec<u8>> {
    let (command, input) = action.invocation()?;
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
    let result = timeout_at(deadline, async {
        setup?;
        let write = async {
            if !input.is_empty() {
                tx.data_bytes(input).await.map_err(|_| INTERRUPTED)?;
            }
            tx.eof().await.map_err(|_| INTERRUPTED)
        };
        let ((), output) = tokio::try_join!(write, read(&mut rx))?;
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
        assert!(VpnAction::Start(vec![]).invocation().is_err());
        assert!(
            VpnAction::Start(vec![0; MAX_INPUT + 1])
                .invocation()
                .is_err()
        );
        let mut payload = b"public key\n;\x00$()".to_vec();
        payload.resize(MAX_INPUT, 7);
        let (command, stdin) = VpnAction::Start(payload.clone()).invocation().unwrap();
        assert_eq!(command, "sudo -n /usr/bin/hopterm-vpn gateway-start");
        assert_eq!(stdin, payload);
    }
}
