//! Per-session TCP forwarding. Only explicit listeners on the authenticated
//! transport may deliver a channel to the user's loopback interface.
mod socks;

use crate::{
    Event, Events, Outcome,
    connection::{Stream, Transport},
};
use russh::{ChannelOpenFailure, client::ChannelOpenHandle};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
    task::{AbortHandle, JoinSet},
    time::timeout,
};

const LOCAL: &str = "127.0.0.1";
const MAX_TUNNELS: usize = 8;
const MAX_STREAMS: usize = 16;
const CONNECT: Duration = Duration::from_secs(10);
const CANCEL: Duration = Duration::from_secs(3);
const WARNING_INTERVAL: Duration = Duration::from_secs(3);
const BUSY: &str = "Too many connections to this tunnel. Try again shortly.";
const LOST: &str = "A forwarded connection was interrupted.";
const SERVER: &str = "SSH server refused remote forwarding. Check permissions and the listen port.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TunnelDirection {
    Local,
    Remote,
    /// Local loopback only. Each client supplies its own TCP destination.
    Socks5,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TunnelSpec {
    pub direction: TunnelDirection,
    /// Zero selects an available local port. Remote listeners require a port.
    pub listen_port: u16,
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TunnelState {
    Listening(u16),
    /// A single connection failed. The listener is still available.
    Warning(&'static str),
    Failed(&'static str),
    Stopped,
}

impl TunnelSpec {
    pub fn socks5(listen_port: u16) -> Self {
        Self {
            direction: TunnelDirection::Socks5,
            listen_port,
            host: String::new(),
            port: 0,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.direction == TunnelDirection::Socks5 {
            return if self.host.is_empty() && self.port == 0 {
                Ok(())
            } else {
                Err("A SOCKS5 tunnel cannot have a fixed destination.")
            };
        }
        if self.port == 0 {
            return Err("Enter a destination port from 1 to 65535.");
        }
        if self.direction == TunnelDirection::Remote {
            if self.listen_port == 0 {
                return Err("Enter a remote listen port from 1 to 65535.");
            }
            if self.host != LOCAL {
                return Err("Remote tunnels can only reach 127.0.0.1 on this computer.");
            }
        } else if !valid_target(&self.host) {
            return Err("Enter a DNS name or IPv4 address without a port or URL.");
        }
        Ok(())
    }
}

fn unicast(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast()
}

fn valid_target(host: &str) -> bool {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return unicast(ip);
    }
    host.len() <= 253
        && host.bytes().any(|b| b.is_ascii_alphabetic())
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

type Incoming = (Stream, ChannelOpenHandle);

#[derive(Clone, Default)]
pub(crate) struct Routes(Arc<Mutex<HashMap<u16, mpsc::Sender<Incoming>>>>);

impl Routes {
    fn route(
        &self,
        address: &str,
        port: u32,
        origin: &str,
        origin_port: u32,
    ) -> Option<mpsc::Sender<Incoming>> {
        if address != LOCAL
            || !(1..=65535).contains(&origin_port)
            || !origin.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        {
            return None;
        }
        self.0
            .lock()
            .unwrap()
            .get(&u16::try_from(port).ok()?)
            .cloned()
    }

    pub(crate) fn offer(
        &self,
        address: &str,
        port: u32,
        origin: &str,
        origin_port: u32,
        channel: Stream,
        reply: ChannelOpenHandle,
    ) {
        // russh rejects on drop, including unknown ports, closed listeners
        // and full queues. A remote peer can never supply a local destination.
        if let Some(tx) = self.route(address, port, origin, origin_port) {
            let _ = tx.try_send((channel, reply));
        }
    }
}

struct Shared {
    transport: Transport,
    events: Events,
    routes: Routes,
}

impl Shared {
    fn emit(&self, id: u64, state: TunnelState) {
        let _ = self.events.send(Event::Tunnel { id, state });
    }
}

struct Running {
    remote: Option<u16>,
    stop: Option<oneshot::Sender<()>>,
    task: AbortHandle,
}

pub(crate) struct Manager {
    shared: Arc<Shared>,
    active: HashMap<u64, Running>,
    tasks: JoinSet<()>,
}

impl Manager {
    pub(crate) fn new(transport: Transport, events: Events, routes: Routes) -> Self {
        Self {
            shared: Arc::new(Shared {
                transport,
                events,
                routes,
            }),
            active: HashMap::new(),
            tasks: JoinSet::new(),
        }
    }

    pub(crate) fn start(&mut self, id: u64, spec: TunnelSpec) {
        while self.tasks.try_join_next().is_some() {}
        self.active.retain(|_, c| !c.task.is_finished());
        if self.active.contains_key(&id) {
            self.shared
                .emit(id, TunnelState::Warning("This tunnel is already active."));
            return;
        }
        let remote = (spec.direction == TunnelDirection::Remote).then_some(spec.listen_port);
        let invalid = if self.active.len() >= MAX_TUNNELS {
            Some("This session already has eight tunnels. Stop one first.")
        } else if remote.is_some() && self.active.values().any(|c| c.remote == remote) {
            Some("This session already uses that remote port.")
        } else {
            spec.validate().err()
        };
        if let Some(message) = invalid {
            self.shared.emit(id, TunnelState::Failed(message));
            return;
        }
        let mut tunnel = Tunnel {
            id,
            spec,
            shared: self.shared.clone(),
            warned: None,
        };
        let (stop, mut cancelled) = oneshot::channel();
        let task = self.tasks.spawn(async move {
            let result = match remote {
                Some(port) => tunnel.remote(port, &mut cancelled).await,
                None => tunnel.local(&mut cancelled).await,
            };
            tunnel.shared.emit(
                id,
                match result {
                    Ok(()) => TunnelState::Stopped,
                    Err(reason) => TunnelState::Failed(reason),
                },
            );
        });
        self.active.insert(
            id,
            Running {
                remote,
                stop: Some(stop),
                task,
            },
        );
    }

    pub(crate) fn stop(&mut self, id: u64) {
        if let Some(control) = self.active.get_mut(&id)
            && let Some(stop) = control.stop.take()
        {
            if let Some(port) = control.remote {
                self.shared.routes.0.lock().unwrap().remove(&port);
            }
            let _ = stop.send(());
        }
    }

    pub(crate) async fn shutdown(&mut self) {
        self.shared.routes.0.lock().unwrap().clear();
        self.active.clear(); // Dropping the senders also cancels pending opens.
        if timeout(CANCEL, async {
            while self.tasks.join_next().await.is_some() {}
        })
        .await
        .is_err()
        {
            self.tasks.shutdown().await;
        }
    }
}

struct Tunnel {
    id: u64,
    spec: TunnelSpec,
    shared: Arc<Shared>,
    warned: Option<Instant>,
}

enum Listener {
    Local(TcpListener),
    Remote(mpsc::Receiver<Incoming>),
}

enum Peer {
    Local(TcpStream, SocketAddr),
    Remote(Incoming),
}

impl Listener {
    async fn accept(&mut self) -> Outcome<Peer> {
        match self {
            Self::Local(listener) => listener
                .accept()
                .await
                .map(|(tcp, peer)| Peer::Local(tcp, peer))
                .map_err(|_| "The local tunnel listener stopped."),
            Self::Remote(queue) => queue
                .recv()
                .await
                .map(Peer::Remote)
                .ok_or("The remote tunnel listener stopped."),
        }
    }
}

impl Tunnel {
    async fn local(&mut self, stop: &mut oneshot::Receiver<()>) -> Outcome<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, self.spec.listen_port))
            .await
            .map_err(|_| "Cannot listen on this computer. Try another local port.")?;
        let port = listener
            .local_addr()
            .map_err(|_| "Cannot read the local port.")?
            .port();
        self.run(Listener::Local(listener), port, stop).await
    }

    async fn remote(&mut self, port: u16, stop: &mut oneshot::Receiver<()>) -> Outcome<()> {
        let transport = self.shared.transport.clone();
        let requested = u32::from(port);
        if !matches!(stop.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
            return Ok(());
        }
        // Some servers disconnect the entire session on a cancel for an
        // unknown listener. Await confirmation even if Stop arrives mid-open.
        let actual = timeout(CONNECT, transport.tcpip_forward(LOCAL, requested))
            .await
            .map_err(|_| "Remote port setup timed out. Disconnect SSH to release the port.")?
            .map_err(|_| SERVER)?;
        if actual != 0 && actual != requested {
            return Err("SSH server returned an unexpected port. Disconnect SSH to release it.");
        }
        let (tx, rx) = mpsc::channel(MAX_STREAMS);
        self.shared.routes.0.lock().unwrap().insert(port, tx);
        // run checks Stop again before emitting Listening or accepting peers.
        let result = self.run(Listener::Remote(rx), port, stop).await;
        self.shared.routes.0.lock().unwrap().remove(&port);
        // Keep the port reserved until the cancellation reply or timeout.
        if !matches!(
            timeout(CANCEL, transport.cancel_tcpip_forward(LOCAL, requested)).await,
            Ok(Ok(()))
        ) {
            return Err(
                "Server did not confirm tunnel closure. Disconnect SSH to release the port.",
            );
        }
        result
    }

    fn warn(&mut self, reason: &'static str) {
        if self
            .warned
            .is_none_or(|last| last.elapsed() >= WARNING_INTERVAL)
        {
            self.warned = Some(Instant::now());
            self.shared.emit(self.id, TunnelState::Warning(reason));
        }
    }

    async fn run(
        &mut self,
        mut listener: Listener,
        port: u16,
        stop: &mut oneshot::Receiver<()>,
    ) -> Outcome<()> {
        if !matches!(stop.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
            return Ok(());
        }
        self.shared.emit(self.id, TunnelState::Listening(port));
        let mut streams = JoinSet::new();
        let result = loop {
            tokio::select! {
                biased;
                _ = &mut *stop => break Ok(()),
                result = streams.join_next(), if !streams.is_empty() => match result {
                    Some(Ok(Err(reason))) => self.warn(reason),
                    Some(Err(_)) => self.warn(LOST),
                    _ => {}
                },
                accepted = listener.accept() => match accepted {
                    Err(e) => break Err(e),
                    Ok(_) if streams.len() >= MAX_STREAMS => self.warn(BUSY),
                    Ok(peer) => {
                        let transport = self.shared.transport.clone();
                        let spec = self.spec.clone();
                        streams.spawn(async move { bridge(transport, spec, peer).await });
                    }
                }
            }
        };
        drop(listener);
        streams.shutdown().await;
        result
    }
}

async fn bridge(transport: Transport, spec: TunnelSpec, peer: Peer) -> Outcome<()> {
    let (mut tcp, channel) = match peer {
        Peer::Local(mut tcp, peer) => {
            if !peer.ip().is_loopback() {
                return Err("Only local connections can use this tunnel.");
            }
            let dynamic = spec.direction == TunnelDirection::Socks5;
            let (host, port) = if dynamic {
                socks::target(&mut tcp).await?
            } else {
                (spec.host, spec.port)
            };
            let opening = transport.channel_open_direct_tcpip(
                host,
                u32::from(port),
                peer.ip().to_string(),
                u32::from(peer.port()),
            );
            let result = timeout(CONNECT, opening).await;
            if dynamic {
                socks::acknowledge(&mut tcp, &result).await?;
            }
            let channel = result
                .map_err(|_| "The destination timed out.")?
                .map_err(|_| "SSH forwarding denied or destination unavailable.")?;
            (tcp, channel)
        }
        Peer::Remote((channel, reply)) => {
            let connect = TcpStream::connect((Ipv4Addr::LOCALHOST, spec.port));
            let Ok(Ok(tcp)) = timeout(CONNECT, connect).await else {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
                return Err("Cannot connect to the local service. Check that it is running.");
            };
            reply.accept().await;
            (tcp, channel)
        }
    };
    let _ = tcp.set_nodelay(true);
    // Dropping the stream closes its SSH channel, including on StopTunnel.
    let (ssh_in, ssh_out) = tokio::io::split(channel.into_stream());
    let (tcp_in, tcp_out) = tcp.split();
    tokio::try_join!(pump(ssh_in, tcp_out), pump(tcp_in, ssh_out))?;
    Ok(())
}

async fn pump(mut from: impl AsyncRead + Unpin, mut to: impl AsyncWrite + Unpin) -> Outcome<()> {
    // An idle connection is fine. A blocked consumer must not fill russh's
    // channel queue indefinitely and block dispatch to the terminal.
    let mut buffer = [0; 16 * 1024];
    loop {
        let n = from.read(&mut buffer).await.map_err(|_| LOST)?;
        let write = async {
            if n == 0 {
                to.shutdown().await
            } else {
                to.write_all(&buffer[..n]).await
            }
        };
        timeout(Duration::from_secs(5), write)
            .await
            .map_err(|_| LOST)?
            .map_err(|_| LOST)?;
        if n == 0 {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_listeners_can_request_an_automatic_port() {
        let mut spec = TunnelSpec {
            direction: TunnelDirection::Local,
            listen_port: 0,
            host: LOCAL.into(),
            port: 5432,
        };
        for host in ["db", "alpha-1.example", "localhost", "192.0.2.15", LOCAL] {
            spec.host = host.into();
            assert!(spec.validate().is_ok());
        }
        for host in [
            "",
            " ",
            "db:22",
            "db/",
            "https://db",
            "a@b",
            "db\n",
            "a..b",
            "-db",
            "db-",
            "0.0.0.0",
            "999.1.2.3",
            "::1",
            &"a".repeat(64),
        ] {
            spec.host = host.into();
            assert!(spec.validate().is_err());
        }
        spec.host = LOCAL.into();
        spec.direction = TunnelDirection::Remote;
        assert!(spec.validate().is_err());
        spec.listen_port = 9000;
        assert!(spec.validate().is_ok());
        for host in ["localhost", "127.0.0.2", "192.0.2.15", "::1", ""] {
            spec.host = host.into();
            assert!(spec.validate().is_err());
        }
        spec.host = LOCAL.into();
        spec.port = 0;
        assert!(spec.validate().is_err());
        spec.direction = TunnelDirection::Local;
        assert!(spec.validate().is_err());
    }

    #[test]
    fn remote_channels_require_registered_port_and_loopback_origin() {
        let routes = Routes::default();
        let local = || routes.route(LOCAL, 9000, LOCAL, 40000);
        assert!(local().is_none());
        let (tx, _rx) = mpsc::channel(1);
        routes.0.lock().unwrap().insert(9000, tx.clone());
        assert!(local().unwrap().same_channel(&tx));
        for (dest, port, peer, peer_port) in [
            ("0.0.0.0", 9000, LOCAL, 40000),
            ("localhost", 9000, LOCAL, 40000),
            (LOCAL, 9001, LOCAL, 40000),
            (LOCAL, 65536 + 9000, LOCAL, 40000),
            (LOCAL, 9000, "192.0.2.1", 40000),
            (LOCAL, 9000, "localhost", 40000),
            (LOCAL, 9000, LOCAL, 0),
            (LOCAL, 9000, LOCAL, 65536),
        ] {
            assert!(routes.route(dest, port, peer, peer_port).is_none());
        }
        routes.0.lock().unwrap().remove(&9000);
        assert!(local().is_none());
    }

    #[tokio::test]
    async fn half_close_still_allows_a_full_reply_under_backpressure() {
        let (mut client, local) = tokio::io::duplex(256);
        let (mut server, remote) = tokio::io::duplex(256);
        let (tcp_in, tcp_out) = tokio::io::split(local);
        let (ssh_in, ssh_out) = tokio::io::split(remote);
        let request = vec![17; 65_537];
        let response = vec![38; 34_000];
        let send = async {
            client.write_all(&request).await.unwrap();
            client.shutdown().await.unwrap();
            let mut reply = Vec::new();
            client.read_to_end(&mut reply).await.unwrap();
            assert_eq!(reply, response);
        };
        let respond = async {
            let mut received = Vec::new();
            server.read_to_end(&mut received).await.unwrap();
            assert_eq!(received, request);
            server.write_all(&response).await.unwrap();
            server.shutdown().await.unwrap();
        };
        let (_, _, inbound, outbound) = timeout(Duration::from_secs(3), async {
            tokio::join!(send, respond, pump(ssh_in, tcp_out), pump(tcp_in, ssh_out))
        })
        .await
        .unwrap();
        assert!(inbound.is_ok() && outbound.is_ok());
    }
}
