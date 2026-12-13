use crate::{
    Command, Config, Event, Events, Outcome, PersistentShell, Session, auth, files, monitor,
    persistent, tunnels, vpn,
};
use russh::{
    Channel, ChannelMsg, Disconnect, client,
    keys::{HashAlg, PublicKeyOrCertificate},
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

pub(crate) type Transport = Arc<client::Handle<Verifier>>;
pub(crate) type Stream = Channel<client::Msg>;
const SETUP: Duration = Duration::from_secs(20);

/// One worker per tab. Drain events continuously to release terminal backpressure.
/// The UI owns known hosts and persists an accepted fingerprint per host and port.
pub fn connect(config: Config) -> Session {
    start(config, None, None, false)
}

/// Open a named persistent shell or reattach to that exact shell. No command
/// history is restored and a failed reattach never opens a replacement shell.
pub fn connect_persistent(config: Config, mode: PersistentShell) -> Session {
    start(config, Some(mode), None, false)
}

/// A weak reference to an already authenticated transport. Closing the gateway
/// closes its child channels, and reconnecting never retargets old references.
#[derive(Clone)]
pub struct Gateway(std::sync::Weak<client::Handle<Verifier>>);

impl Gateway {
    pub(crate) fn active(&self) -> bool {
        self.0.upgrade().is_some_and(|g| !g.is_closed())
    }
}

/// Route the SSH handshake through one existing SSH connection. There is no
/// listener on this machine, no agent forwarding, and no fallback to direct TCP.
pub fn connect_via(config: Config, mode: Option<PersistentShell>, via: Gateway) -> Session {
    start(config, mode, Some(via), false)
}

/// An authenticated SFTP transport without a PTY, shell, monitor, or startup commands.
pub fn connect_files(config: Config, via: Option<Gateway>) -> Session {
    start(config, None, via, true)
}

fn start(
    config: Config,
    mode: Option<PersistentShell>,
    via: Option<Gateway>,
    files_only: bool,
) -> Session {
    let (session, commands, events) = Session::channels();
    let gateway = session.gateway.clone();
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
                serve(
                    config,
                    mode,
                    &mut receive,
                    events.clone(),
                    via,
                    gateway,
                    files_only,
                )
                .await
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

    async fn kex_done(
        &mut self,
        _: Option<&[u8]>,
        names: &russh::Names,
        session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if let Ok(mut kex) = self.events.kex.lock() {
            *kex = Some(names.kex);
        }
        // Windows OpenSSH accepts a POSIX exec request even when the default
        // shell cannot run it. Use the login shell from the start. The version
        // string is a compatibility hint only, after normal key verification.
        self.events.windows_server.store(
            session
                .remote_sshid()
                .starts_with(b"SSH-2.0-OpenSSH_for_Windows_"),
            Ordering::Release,
        );
        Ok(())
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

// OpenSSH can increase the channel window *before* acknowledging an exec,
// shell or subsystem request. Flow control is neither approval nor refusal.
// Callers provide an outer deadline. Only a real FAILURE permits fallback.
async fn reply(channel: &mut Stream, mut output: Option<&mut Vec<u8>>) -> Outcome<bool> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(true),
            Some(ChannelMsg::Failure) => return Ok(false),
            Some(ChannelMsg::WindowAdjusted { .. } | ChannelMsg::XonXoff { .. }) => continue,
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                let buffer = output
                    .as_deref_mut()
                    .ok_or("Unexpected data during SSH setup")?;
                if buffer.len().saturating_add(data.len()) > 256 * 1024 {
                    return Err("The server sent too much output before starting the shell");
                }
                buffer.extend_from_slice(&data);
            }
            _ => return Err("SSH channel closed before the server confirmed the request"),
        }
    }
}

pub(crate) async fn accepted(channel: &mut Stream) -> Outcome<()> {
    if reply(channel, None).await? {
        Ok(())
    } else {
        Err("The SSH server declined the channel request")
    }
}

async fn open(
    config: Config,
    verifier: Verifier,
    mode: Option<PersistentShell>,
    via: Option<Gateway>,
    files_only: bool,
) -> Outcome<(Transport, Option<Stream>, Vec<u8>)> {
    let setup = client::Config {
        nodelay: true,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..Default::default()
    };
    let failure = verifier.failure.clone();
    let events = verifier.events.clone();
    let setup = Arc::new(setup);
    let handshake = if let Some(gateway) = via {
        let hop = gateway.0.upgrade().ok_or("The SSH jump session closed")?;
        let channel = timeout(
            SETUP,
            hop.channel_open_direct_tcpip(
                config.host.clone(),
                u32::from(config.port),
                "127.0.0.1",
                0,
            ),
        )
        .await
        .map_err(|_| "The SSH jump request timed out")?
        .map_err(|_| "SSH jump denied or destination unavailable")?;
        timeout(
            Duration::from_secs(120),
            client::connect_stream(setup, channel.into_stream(), verifier),
        )
        .await
    } else {
        let address = (config.host.as_str(), config.port);
        let socket = timeout(SETUP, tokio::net::TcpStream::connect(address))
            .await
            .map_err(|_| "SSH connection timed out")?
            .map_err(|_| "Cannot connect to SSH server")?;
        let _ = socket.set_nodelay(true);
        timeout(
            Duration::from_secs(120),
            client::connect_stream(setup, socket, verifier),
        )
        .await
    };
    let mut session = handshake
        .map_err(|_| "SSH handshake or key verification timed out")?
        .map_err(|_| failure.get().copied().unwrap_or("SSH handshake failed"))?;
    timeout(
        Duration::from_secs(300),
        auth::authenticate(&mut session, &config.user, config.auth, &events),
    )
    .await
    .map_err(|_| "SSH authentication timed out")??;
    events.authenticated.store(true, Ordering::Release);
    if files_only {
        return Ok((Arc::new(session), None, Vec::new()));
    }
    let (shell, initial) = timeout(
        SETUP,
        open_shell(
            &session,
            config.cols,
            config.rows,
            config.shell_integration && !events.windows_server.load(Ordering::Acquire),
            mode,
        ),
    )
    .await
    .map_err(|_| "SSH shell setup timed out")??;
    Ok((Arc::new(session), Some(shell), initial))
}

async fn open_shell(
    session: &client::Handle<Verifier>,
    cols: u32,
    rows: u32,
    integration: bool,
    mode: Option<PersistentShell>,
) -> Outcome<(Stream, Vec<u8>)> {
    let mut initial = Vec::new();
    let mut shell = request_terminal(session, cols, rows, &mut initial).await?;
    if let Some(mode) = mode {
        initial.extend(persistent::open(session, &mut shell, mode).await?);
        return Ok((shell, initial));
    }
    if integration {
        shell
            .exec(true, include_str!("bash.txt"))
            .await
            .map_err(|_| "Failed to send the Bash integration request")?;
        if reply(&mut shell, Some(&mut initial)).await? {
            return Ok((shell, initial));
        }
        // The server explicitly refused exec. Use a fresh channel on this same
        // authenticated transport, without repeating login or any user input.
        let _ = shell.close().await;
        initial.clear();
        initial.extend_from_slice(
            b"HopTerm: Bash integration unavailable. Using the login shell.\r\n",
        );
        shell = request_terminal(session, cols, rows, &mut initial).await?;
    }
    shell
        .request_shell(true)
        .await
        .map_err(|_| "Failed to request the login shell")?;
    if !reply(&mut shell, Some(&mut initial)).await? {
        return Err(
            "Signed in, but the server denied a login shell. Check shell access or use SFTP only.",
        );
    }
    Ok((shell, initial))
}

async fn request_terminal(
    session: &client::Handle<Verifier>,
    cols: u32,
    rows: u32,
    initial: &mut Vec<u8>,
) -> Outcome<Stream> {
    let mut shell = session
        .channel_open_session()
        .await
        .map_err(|_| "Signed in, but the server did not open a session channel")?;
    shell
        .request_pty(true, "xterm-256color", cols.max(1), rows.max(1), 0, 0, &[])
        .await
        .map_err(|_| "Failed to request a terminal (PTY)")?;
    if !reply(&mut shell, Some(initial)).await? {
        return Err(
            "Signed in, but the server denied a terminal (PTY). Check terminal access or use SFTP only.",
        );
    }
    Ok(shell)
}

async fn serve(
    config: Config,
    mode: Option<PersistentShell>,
    commands: &mut queue::Receiver<Command>,
    events: Events,
    via: Option<Gateway>,
    gateway: Arc<OnceLock<Gateway>>,
    files_only: bool,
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
    // Trust granted during this handshake is insufficient for privileged actions.
    let direct_pinned = pinned && via.is_none();
    let forwards = tunnels::Routes::default();
    let verifier = Verifier {
        known: config.known_fingerprint.clone(),
        trust: Some(choice),
        prompted: prompted.clone(),
        failure: Default::default(),
        events: events.clone(),
        forwards: forwards.clone(),
    };
    let opening = open(config, verifier, mode, via, files_only);
    tokio::pin!(opening);
    let (transport, shell, initial) = loop {
        tokio::select! {
            ready=&mut opening=>break ready?,
            next=commands.recv()=> match next {
                Some(Command::Trust(accept)) if prompted.load(Ordering::Acquire) => {
                    if let Some(answer)=trust.take(){ let _=answer.send(accept); }
                }
                None | Some(Command::Close) =>return Ok(()),
                Some(Command::Vpn(request)) => request.refuse(),
                _ => (), // Never replay keystrokes buffered before authentication.
            }
        }
    };
    let mut files = files::Manager::new(transport.clone(), events.clone(), pinned);
    let Some(mut shell) = shell else {
        timeout(SETUP, files.prepare())
            .await
            .map_err(|_| "SFTP setup timed out")??;
        events.send(Event::Connected)?;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = tick.tick() => if transport.is_closed() { break; },
                command = commands.recv() => match command {
                    None | Some(Command::Close) => break,
                    Some(Command::Vpn(request)) => request.refuse(),
                    Some(Command::Trust(_) | Command::Input(_) | Command::Resize {..}
                        | Command::Monitor(_) | Command::MonitorNetwork(_) | Command::Backup(_) | Command::StartTunnel {..}
                        | Command::StopTunnel(_)) => (),
                    Some(command) => files.submit(command),
                }
            }
        }
        files.stop().await;
        let _ = timeout(
            Duration::from_secs(2),
            transport.disconnect(Disconnect::ByApplication, "SFTP closed", "en"),
        )
        .await;
        return Ok(());
    };
    let _ = gateway.set(Gateway(Arc::downgrade(&transport)));
    events
        .send(Event::Connected)
        .map_err(|_| "Session closed")?;
    if !initial.is_empty() {
        events.send(Event::Data(initial))?;
    }
    let directory = mode.map(|mode| persistent::follow(transport.clone(), events.clone(), mode));
    let mut tunnels = tunnels::Manager::new(transport.clone(), events.clone(), forwards);
    // Separate lifetime from the transport used to drain outstanding file transfers.
    let live = crate::backup::Live::new(transport.clone());
    let mut monitor = monitor::Sampler::new(transport.clone(), events.clone());
    let windows_server = events.windows_server.load(Ordering::Acquire);
    let mut vpn = vpn::Manager::new(direct_pinned && !windows_server);
    monitor.set_enabled(monitor_enabled && !windows_server);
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
                Some(Command::Monitor(on))=>monitor.set_enabled(on && !windows_server),
                Some(Command::MonitorNetwork(on))=>monitor.set_network(on),
                Some(Command::StartTunnel{id,spec})=>tunnels.start(id, spec),
                Some(Command::StopTunnel(id))=>tunnels.stop(id),
                Some(Command::Backup(request))=>request.grant(&live),
                Some(Command::Vpn(request))=>vpn.submit(&transport, *request),
                Some(command)=>files.submit(command),
            }
        }
    };
    drop(vpn);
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
