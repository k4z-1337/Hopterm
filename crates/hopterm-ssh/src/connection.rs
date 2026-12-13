use crate::{
    Auth, Command, Config, Event, Events, Outcome, PersistentShell, Session, files, monitor,
    persistent, tunnels,
};
use russh::{
    Channel, ChannelMsg, Disconnect, client,
    keys::{
        self, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate,
        agent::{AgentIdentity, client::AgentClient},
    },
};
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc as queue, oneshot},
    time::timeout,
};
use zeroize::Zeroizing;

pub(crate) type Transport = Arc<client::Handle<Verifier>>;
pub(crate) type Stream = Channel<client::Msg>;
const SETUP: Duration = Duration::from_secs(20);

/// One worker per tab. Drain events continuously to release terminal backpressure.
/// The UI owns known hosts and persists an accepted fingerprint per host and port.
pub fn connect(config: Config) -> Session {
    start(config, None)
}

/// Open a named persistent shell or reattach to that exact shell. No command
/// history is restored and a failed reattach never opens a replacement shell.
pub fn connect_persistent(config: Config, mode: PersistentShell) -> Session {
    start(config, Some(mode))
}

fn start(config: Config, mode: Option<PersistentShell>) -> Session {
    let (session, commands, events) = Session::channels();
    std::thread::spawn(move || {
        let result = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime.block_on(async {
                let (send, mut receive) = queue::channel(64);
                tokio::task::spawn_blocking(move || {
                    while !send.is_closed() {
                        match commands.recv_timeout(Duration::from_millis(100)) {
                            Ok(cmd) => {
                                if send.blocking_send(cmd).is_err() {
                                    break;
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => (),
                        }
                    }
                });
                serve(config, mode, &mut receive, events.clone()).await
            }),
            Err(_) => Err("Cannot initialize the SSH runtime"),
        };
        if let Err(reason) = result {
            let _ = events.send(Event::Error(reason.into()));
        }
        let _ = events.send(Event::Closed);
    });
    session
}

pub(crate) struct Verifier {
    known: Option<String>,
    trust: Option<oneshot::Receiver<bool>>,
    prompted: Arc<AtomicBool>,
    failure: Arc<OnceLock<&'static str>>,
    events: Events,
    forwards: tunnels::Routes,
}

impl client::Handler for Verifier {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        server: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server.public_key();
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        if let Some(expected) = &self.known {
            if expected == &fingerprint {
                return Ok(true);
            }
            let _ = self.failure.set(
                "SSH host key changed. Verify the replacement independently before reconnecting.",
            );
            return Ok(false);
        }
        let Some(choice) = self.trust.take() else {
            return Ok(false);
        };
        self.prompted.store(true, Ordering::Release);
        if self
            .events
            .send(Event::HostKey {
                fingerprint: fingerprint.clone(),
                algorithm: key.algorithm().to_string(),
            })
            .is_err()
            || !choice.await.unwrap_or(false)
        {
            let _ = self.failure.set("SSH host key declined");
            return Ok(false);
        }
        self.known = Some(fingerprint);
        Ok(true)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Stream,
        address: &str,
        port: u32,
        origin: &str,
        origin_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // The SSH dispatch task must never wait for a local TCP connection.
        self.forwards
            .offer(address, port, origin, origin_port, channel, reply);
        Ok(())
    }
}

async fn authenticate(
    session: &mut client::Handle<Verifier>,
    user: &str,
    auth: Auth,
) -> Outcome<()> {
    let result = match auth {
        Auth::Password(password) => session
            .authenticate_password(user, password)
            .await
            .map_err(|_| "SSH password authentication failed")?,
        Auth::KeyFile { path, passphrase } => {
            let passphrase = passphrase.map(Zeroizing::new);
            let key = tokio::task::spawn_blocking(move || {
                keys::load_secret_key(path, passphrase.as_ref().map(|p| p.as_str()))
            })
            .await
            .map_err(|_| "Key reader failed")?
            .map_err(|_| "Could not open or decrypt the SSH key")?;
            let hash = session
                .best_supported_rsa_hash()
                .await
                .map_err(|_| "SSH key negotiation failed")?
                .flatten();
            session
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|_| "SSH key authentication failed")?
        }
        Auth::Agent => {
            #[cfg(unix)]
            let agent = AgentClient::connect_env().await;
            #[cfg(windows)]
            let agent = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await;
            let mut agent = agent.map_err(|_| "Could not connect to the OpenSSH agent")?;
            if let Some(binding) = session.agent_session_binding() {
                // Older and third-party agents may not implement this optional extension.
                let _ = agent.bind_session(binding, false).await;
            }
            let id = agent
                .request_identities()
                .await
                .map_err(|_| "Could not read agent identities")?
                .into_iter()
                .next()
                .ok_or("The SSH agent has no identities")?;
            let hash = session
                .best_supported_rsa_hash()
                .await
                .map_err(|_| "SSH key negotiation failed")?
                .flatten();
            match id {
                AgentIdentity::PublicKey { key, .. } => {
                    session
                        .authenticate_publickey_with(user, key, hash, &mut agent)
                        .await
                }
                AgentIdentity::Certificate { certificate, .. } => {
                    session
                        .authenticate_certificate_with(user, certificate, hash, &mut agent)
                        .await
                }
            }
            .map_err(|_| "SSH agent authentication failed")?
        }
    };
    if result.success() {
        Ok(())
    } else {
        Err("SSH authentication rejected")
    }
}

// Do not mark the shell ready until the server has accepted both requests.
pub(crate) async fn accepted(channel: &mut Stream) -> Outcome<()> {
    match channel.wait().await {
        Some(ChannelMsg::Success) => Ok(()),
        _ => Err("SSH channel request refused"),
    }
}

async fn open(
    config: Config,
    verifier: Verifier,
    mode: Option<PersistentShell>,
) -> Outcome<(Transport, Stream, Vec<u8>)> {
    let setup = client::Config {
        nodelay: true,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..Default::default()
    };
    let failure = verifier.failure.clone();
    let address = (config.host.as_str(), config.port);
    let socket = timeout(SETUP, tokio::net::TcpStream::connect(address))
        .await
        .map_err(|_| "SSH connection timed out")?
        .map_err(|_| "Cannot connect to SSH server")?;
    let _ = socket.set_nodelay(true);
    let mut session = timeout(
        Duration::from_secs(120),
        client::connect_stream(Arc::new(setup), socket, verifier),
    )
    .await
    .map_err(|_| "SSH handshake or key verification timed out")?
    .map_err(|_| failure.get().copied().unwrap_or("SSH handshake failed"))?;
    timeout(
        Duration::from_secs(60),
        authenticate(&mut session, &config.user, config.auth),
    )
    .await
    .map_err(|_| "SSH authentication timed out")??;
    let (shell, initial) = timeout(
        SETUP,
        open_shell(
            &session,
            config.cols,
            config.rows,
            config.shell_integration,
            mode,
        ),
    )
    .await
    .map_err(|_| "SSH shell setup timed out")??;
    Ok((Arc::new(session), shell, initial))
}

async fn open_shell(
    session: &client::Handle<Verifier>,
    cols: u32,
    rows: u32,
    integration: bool,
    mode: Option<PersistentShell>,
) -> Outcome<(Stream, Vec<u8>)> {
    let mut shell = session
        .channel_open_session()
        .await
        .map_err(|_| "SSH session unavailable")?;
    shell
        .request_pty(true, "xterm-256color", cols.max(1), rows.max(1), 0, 0, &[])
        .await
        .map_err(|_| "PTY request failed")?;
    accepted(&mut shell).await?;
    if let Some(mode) = mode {
        let initial = persistent::open(session, &mut shell, mode).await?;
        return Ok((shell, initial));
    }
    if integration {
        shell.exec(true, include_str!("bash.txt")).await
    } else {
        shell.request_shell(true).await
    }
    .map_err(|_| "Shell request failed")?;
    accepted(&mut shell).await?;
    Ok((shell, Vec::new()))
}

async fn serve(
    config: Config,
    mode: Option<PersistentShell>,
    commands: &mut queue::Receiver<Command>,
    events: Events,
) -> Outcome<()> {
    if matches!(mode, Some(PersistentShell::Attach(_)))
        && config
            .known_fingerprint
            .as_deref()
            .is_none_or(str::is_empty)
    {
        return Err("Reattaching requires a known host key for this server.");
    }
    let (trust, choice) = oneshot::channel();
    let mut trust = Some(trust);
    let prompted = Arc::new(AtomicBool::new(false));
    let monitor_enabled = config.monitor;
    let pinned = config.known_fingerprint.is_some();
    let forwards = tunnels::Routes::default();
    let verifier = Verifier {
        known: config.known_fingerprint.clone(),
        trust: Some(choice),
        prompted: prompted.clone(),
        failure: Default::default(),
        events: events.clone(),
        forwards: forwards.clone(),
    };
    let opening = open(config, verifier, mode);
    tokio::pin!(opening);
    let (transport, mut shell, initial) = loop {
        tokio::select! {
            ready=&mut opening=>break ready?,
            next=commands.recv()=> match next {
                Some(Command::Trust(accept)) if prompted.load(Ordering::Acquire) => {
                    if let Some(answer)=trust.take(){ let _=answer.send(accept); }
                }
                None | Some(Command::Close) =>return Ok(()),
                _ => (), // Never replay keystrokes buffered before authentication.
            }
        }
    };
    events
        .send(Event::Connected)
        .map_err(|_| "Session closed")?;
    if !initial.is_empty() {
        events.send(Event::Data(initial))?;
    }
    let directory = mode.map(|mode| persistent::follow(transport.clone(), events.clone(), mode));
    let mut files = files::Manager::new(transport.clone(), events.clone(), pinned);
    let mut tunnels = tunnels::Manager::new(transport.clone(), events.clone(), forwards);
    // Separate lifetime from the transport used to drain outstanding file transfers.
    let live = crate::backup::Live::new(transport.clone());
    let mut monitor = monitor::Sampler::new(transport.clone(), events.clone());
    monitor.set_enabled(monitor_enabled);
    let result = loop {
        tokio::select! {
            msg=shell.wait()=>match msg {
                Some(ChannelMsg::Data{data} | ChannelMsg::ExtendedData{data,..})=>{
                    if events.send(Event::Data(data.to_vec())).is_err(){break Ok(())}
                }
                Some(ChannelMsg::Close|ChannelMsg::Eof)|None=>break Ok(()),
                _=>(),
            },
            command=commands.recv()=> match command {
                None | Some(Command::Close) => break Ok(()),
                Some(Command::Trust(_))=>(),
                Some(Command::Input(bytes))=>{
                    if !matches!(timeout(SETUP, shell.data_bytes(bytes)).await, Ok(Ok(()))) {
                        break Err("SSH input failed or timed out");
                    }
                }
                Some(Command::Resize{cols,rows})=>{
                    if !matches!(timeout(SETUP, shell.window_change(cols.max(1),rows.max(1),0,0)).await, Ok(Ok(()))) {
                        break Err("PTY resize failed or timed out");
                    }
                }
                Some(Command::Monitor(on))=>monitor.set_enabled(on),
                Some(Command::StartTunnel{id,spec})=>tunnels.start(id, spec),
                Some(Command::StopTunnel(id))=>tunnels.stop(id),
                Some(Command::Backup(request))=>request.grant(&live),
                Some(command)=>files.submit(command),
            }
        }
    };
    drop(live);
    if let Some(directory) = directory {
        directory.abort();
        // Close only this PTY. Never inject detach keystrokes or send a
        // session-wide detach command that could affect another client.
        let _ = timeout(Duration::from_secs(1), shell.close()).await;
    }
    monitor.set_enabled(false);
    tokio::join!(tunnels.shutdown(), files.stop());
    let _ = timeout(
        Duration::from_secs(2),
        transport.disconnect(Disconnect::ByApplication, "Session closed", "en"),
    )
    .await;
    result
}
