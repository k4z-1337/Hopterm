//! Run with HOPTERM_TEST_PYTHON set to a Python interpreter with AsyncSSH.
//! cargo test -p hopterm-ssh --test loopback -- --ignored --nocapture
use hopterm_ssh::{Auth, Command, Config, Event, Session, connect};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command as Process, Stdio},
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Server {
    child: Child,
    port: u16,
    fingerprint: String,
    secret: String,
    workspace: Uuid,
}

impl Server {
    fn start() -> Self {
        Self::fixture(false).0
    }

    fn fixture(backup: bool) -> (Self, Option<String>) {
        Self::with_fault(backup, "")
    }

    fn with_fault(backup: bool, fault: &str) -> (Self, Option<String>) {
        Self::configured(backup, fault, 0)
    }

    fn configured(backup: bool, fault: &str, forward_port: u16) -> (Self, Option<String>) {
        Self::setup(backup, fault, forward_port, "")
    }

    fn setup(backup: bool, fault: &str, forward_port: u16, tmux: &str) -> (Self, Option<String>) {
        let secret = Uuid::new_v4().to_string();
        let workspace = Uuid::new_v4();
        let python = std::env::var_os("HOPTERM_TEST_PYTHON").unwrap_or_else(|| "python".into());
        let mut child = Process::new(python)
            .arg("-u")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-smoke.py"))
            .env("HOPTERM_TEST_PASSWORD", &secret)
            .env("HOPTERM_TEST_BACKUP", if backup { "1" } else { "0" })
            .env("HOPTERM_TEST_FORWARD_PORT", forward_port.to_string())
            .env("HOPTERM_TEST_TMUX", tmux)
            .env("HOPTERM_TEST_WORKSPACE", workspace.simple().to_string())
            .env("HOPTERM_TEST_SFTP_FAULT", fault)
            .env("HOPTERM_TEST_APPEND_ONLY", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        let field = |key: &str| {
            ready
                .trim_matches(['{', '}', '\r', '\n'])
                .split(',')
                .filter_map(|s| s.split_once(':'))
                .find_map(|(k, v)| {
                    (k.trim().trim_matches('"') == key).then(|| v.trim().trim_matches('"'))
                })
                .unwrap()
        };
        let port = field("port").parse().unwrap();
        let fingerprint = field("fingerprint").to_owned();
        let token = backup.then(|| field("token").to_owned());
        (
            Self {
                child,
                port,
                fingerprint,
                secret,
                workspace,
            },
            token,
        )
    }

    fn open(&self, known: Option<String>, monitor: bool) -> Session {
        connect(self.config(known, monitor))
    }

    fn config(&self, known: Option<String>, monitor: bool) -> Config {
        Config {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "mira".into(),
            auth: Auth::Password(self.secret.clone()),
            known_fingerprint: known,
            cols: 80,
            rows: 24,
            monitor,
            shell_integration: monitor,
        }
    }

    fn pinned(&self, monitor: bool) -> Session {
        let session = self.open(Some(self.fingerprint.clone()), monitor);
        assert!(matches!(next(&session), Event::Connected));
        sees(&session, "\x1b]7;file:///srv/app\x07");
        session
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

fn next(session: &Session) -> Event {
    session
        .rx
        .recv_timeout(Duration::from_secs(15))
        .expect("missing SSH response")
}

fn until(session: &Session, mut predicate: impl FnMut(&Event) -> bool) -> Event {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let e = next(session);
        if predicate(&e) {
            return e;
        }
        if matches!(e, Event::Error(_) | Event::ListFailed(_) | Event::Closed) {
            panic!("unexpected event {e:?}");
        }
        assert!(Instant::now() < end, "timed out waiting for event");
    }
}

fn sees(session: &Session, needle: &str) {
    let mut terminal = Vec::new();
    until(session, |event| {
        if let Event::Data(b) = event {
            terminal.extend_from_slice(b);
        }
        String::from_utf8_lossy(&terminal).contains(needle)
    });
}

fn change(session: &Session, cmd: Command) -> Result<(), String> {
    session.tx.send(cmd).unwrap();
    let Event::Changed(result) = until(session, |event| matches!(event, Event::Changed(_))) else {
        unreachable!()
    };
    result
}

#[path = "loopback/login.rs"]
mod login;
#[path = "loopback/vpn.rs"]
mod vpn;

mod workspace {
    use super::*;
    use hopterm_ssh::{PersistentShell, connect_persistent};

    fn open(server: &Server, mode: PersistentShell) -> Session {
        let config = server.config(Some(server.fingerprint.clone()), false);
        connect_persistent(config, mode)
    }

    fn refused(session: Session, reason: &str) {
        let result = next(&session);
        assert!(
            matches!(&result, Event::Error(s) if s.contains(reason)),
            "{result:?}"
        );
        assert!(matches!(next(&session), Event::Closed));
    }

    fn ready(session: &Session, expected: &str) {
        assert!(matches!(next(session), Event::Connected));
        let mut directory = false;
        let mut screen = vec![];
        until(session, |event| {
            match event {
                Event::Data(bytes) => screen.extend_from_slice(bytes),
                Event::PersistentDirectory(path) => {
                    assert_eq!(path, "/srv/app");
                    directory = true;
                }
                _ => {}
            }
            directory && String::from_utf8_lossy(&screen).contains(expected)
        });
        assert!(!String::from_utf8_lossy(&screen).contains("HOPTERM-TMUX"));
    }

    fn round_trip(mode: &str) {
        let server = Server::setup(false, "", 0, mode).0;
        let id = server.workspace;
        let first = open(&server, PersistentShell::Create(id));
        ready(&first, "workspace created");
        first.tx.send(Command::Input(b"record\r".to_vec())).unwrap();
        sees(&first, "recorded 1");
        refused(
            open(&server, PersistentShell::Attach(id)),
            "already attached",
        );
        // Simulate loss of the SSH connection, leaving the remote pane alive.
        first
            .tx
            .send(Command::Input(b"disconnect\r".to_vec()))
            .unwrap();
        until(&first, |e| matches!(e, Event::Closed | Event::Error(_)));
        drop(first);

        // Create must never silently attach to an existing session.
        refused(
            open(&server, PersistentShell::Create(id)),
            "Could not create",
        );
        let resumed = open(&server, PersistentShell::Attach(id));
        // Input queued during authentication must not replay into the pane.
        resumed
            .tx
            .send(Command::Input(b"record\r".to_vec()))
            .unwrap();
        ready(&resumed, "workspace attached");
        resumed
            .tx
            .send(Command::Input(b"inspect\r".to_vec()))
            .unwrap();
        sees(&resumed, "inspected 1\r\n");
        resumed.tx.send(Command::Close).unwrap();
        until(&resumed, |e| matches!(e, Event::Closed));
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn create_then_reattach_preserves_one_pane_without_replaying_input() {
        round_trip("mock");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires AsyncSSH and /usr/bin/tmux on Linux"]
    fn real_tmux_reattaches_to_the_same_private_server_and_pane() {
        round_trip("live");
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn attach_fails_closed_before_connected_without_an_exact_verified_session() {
        let server = Server::setup(false, "", 0, "mock").0;
        let id = server.workspace;
        refused(
            connect_persistent(server.config(None, false), PersistentShell::Attach(id)),
            "known host key",
        );
        refused(
            open(&server, PersistentShell::Attach(id)),
            "session is gone",
        );
        let other = Server::setup(false, "", 0, "replaced").0;
        refused(
            open(&other, PersistentShell::Attach(other.workspace)),
            "verify the tmux client",
        );
        let absent = Server::setup(false, "", 0, "missing").0;
        refused(
            open(&absent, PersistentShell::Create(absent.workspace)),
            "tmux is not installed",
        );
        refused(
            open(&absent, PersistentShell::Attach(absent.workspace)),
            "tmux is not installed",
        );
    }
}

mod forwarding {
    use super::*;
    use hopterm_ssh::{TunnelDirection, TunnelSpec, TunnelState};
    use std::{
        io::{ErrorKind, Read, Write},
        net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
        thread,
    };

    const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
    const TIMEOUT: Duration = Duration::from_secs(5);

    fn state(session: &Session, id: u64) -> TunnelState {
        let Event::Tunnel { state, .. } = until(
            session,
            |e| matches!(e, Event::Tunnel { id: n, .. } if *n == id),
        ) else {
            unreachable!()
        };
        state
    }

    fn start(session: &Session, id: u64, spec: TunnelSpec) -> TunnelState {
        session.tx.send(Command::StartTunnel { id, spec }).unwrap();
        state(session, id)
    }

    fn listen(session: &Session, id: u64, spec: TunnelSpec) -> u16 {
        let requested = spec.listen_port;
        let result = start(session, id, spec);
        let TunnelState::Listening(port) = result else {
            panic!("listener failed: {result:?}")
        };
        assert_ne!(port, 0);
        if requested != 0 {
            assert_eq!(port, requested);
        }
        port
    }

    fn stop(session: &Session, id: u64) {
        session.tx.send(Command::StopTunnel(id)).unwrap();
        let result = state(session, id);
        assert!(matches!(result, TunnelState::Stopped), "{result:?}");
    }

    fn client(port: u16) -> TcpStream {
        // Binding a second loopback address on the same port would be
        // impossible with a wildcard listener. Some systems (e.g. macOS)
        // have no secondary loopback address configured.
        if let Err(e) = TcpListener::bind((Ipv4Addr::new(127, 0, 0, 2), port)) {
            assert_eq!(e.kind(), ErrorKind::AddrNotAvailable, "{e}");
        }
        let stream = TcpStream::connect_timeout(&(LOOPBACK, port).into(), TIMEOUT).unwrap();
        bounded(stream)
    }

    fn bounded(stream: TcpStream) -> TcpStream {
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
        stream
    }

    fn accept(service: &TcpListener) -> TcpStream {
        service.set_nonblocking(true).unwrap();
        let start = Instant::now();
        loop {
            match service.accept() {
                Ok((stream, peer)) => {
                    assert_eq!(peer.ip(), LOOPBACK);
                    return bounded(stream);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock && start.elapsed() < TIMEOUT => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("No forwarded connection reached the test service: {e}"),
            }
        }
    }

    fn received(stream: &mut TcpStream, expected: &[u8]) {
        let mut buf = vec![0; expected.len()];
        stream.read_exact(&mut buf).unwrap();
        assert!(buf == expected, "forwarding changed bytes");
    }

    fn closed(mut stream: TcpStream) {
        match stream.read(&mut [0]) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("expected a closed forwarded stream, received {other:?}"),
        }
    }

    fn released(port: u16) {
        let addr = SocketAddr::from((LOOPBACK, port));
        let start = Instant::now();
        while TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            assert!(
                start.elapsed() < TIMEOUT,
                "port {port} still accepts connections"
            );
            thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn socks5_forwards_names_and_ips_then_stops_active_and_pending_clients() {
        let reserved = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let server = Server::configured(false, "", reserved.local_addr().unwrap().port()).0;
        let session = server.pinned(false);
        let port = listen(&session, 1, TunnelSpec::socks5(0));
        let connect = || {
            let mut tcp = client(port);
            tcp.write_all(&[5, 2, 2, 0]).unwrap();
            received(&mut tcp, &[5, 0]);
            tcp
        };
        let mut denied = connect();
        denied
            .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 0, 80])
            .unwrap();
        let mut failure = [0; 10];
        denied.read_exact(&mut failure).unwrap();
        assert_eq!(failure[0], 5);
        assert_ne!(failure[1], 0);
        closed(denied);
        assert!(matches!(state(&session, 1), TunnelState::Warning(_)));

        // The fixture handles echo.invalid itself. Local DNS cannot resolve it.
        let mut named = connect();
        named.write_all(b"\x05\x01\x00\x03\x0cecho.").unwrap();
        named.write_all(b"invalid\x24\xddpipelined").unwrap();
        let mut numeric = connect();
        numeric
            .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 0x24, 0xdd])
            .unwrap();
        for stream in [&mut named, &mut numeric] {
            received(stream, &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
            received(stream, b"fixture ready\n");
        }
        received(&mut named, b"pipelined");
        numeric.write_all(b"\0binary\xff").unwrap();
        received(&mut numeric, b"\0binary\xff");
        let pending = connect();
        stop(&session, 1);
        for stream in [named, numeric, pending] {
            closed(stream);
        }
        released(port);
        session
            .tx
            .send(Command::Input(b"cd logs\r".to_vec()))
            .unwrap();
        sees(&session, "\x1b]7;file:///srv/app/logs\x07");

        let port = listen(&session, 2, TunnelSpec::socks5(0));
        let mut started = client(port);
        started.write_all(&[5, 1, 0]).unwrap();
        received(&mut started, &[5, 0]);
        session.tx.send(Command::Close).unwrap();
        until(&session, |e| matches!(e, Event::Closed));
        closed(started);
        released(port);
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn socks5_counts_unfinished_handshakes_against_the_connection_limit() {
        let server = Server::start();
        let session = server.pinned(false);
        let port = listen(&session, 1, TunnelSpec::socks5(0));
        let mut pending = Vec::new();
        for _ in 0..16 {
            let mut stream = client(port);
            stream.write_all(&[5, 1, 0]).unwrap();
            received(&mut stream, &[5, 0]);
            pending.push(stream);
        }
        closed(client(port));
        assert!(matches!(state(&session, 1), TunnelState::Warning(_)));
        stop(&session, 1);
        for stream in pending {
            closed(stream);
        }
        released(port);
        session.tx.send(Command::Close).unwrap();
        until(&session, |e| matches!(e, Event::Closed));
    }

    fn exercise(close_session: bool) {
        // Reserve the peer's ephemeral port until just before tcpip-forward.
        // The fixture refuses every other bind address and port.
        let reservation = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let remote_port = reservation.local_addr().unwrap().port();
        let service = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let service_port = service.local_addr().unwrap().port();
        let server = Server::configured(false, "", remote_port).0;
        let session = server.pinned(false);
        let local = |listen_port| TunnelSpec {
            direction: TunnelDirection::Local,
            listen_port,
            host: if close_session {
                "127.0.0.1"
            } else {
                "echo.invalid"
            }
            .into(),
            port: 9437,
        };
        let remote = |listen_port| TunnelSpec {
            direction: TunnelDirection::Remote,
            listen_port,
            host: "127.0.0.1".into(),
            port: service_port,
        };
        // An occupied local port and a server-denied remote port should
        // each fail just their own request, leaving the SSH session usable.
        for (id, spec) in [(1, local(service_port)), (2, remote(service_port))] {
            let result = start(&session, id, spec);
            assert!(matches!(result, TunnelState::Failed(_)), "{result:?}");
        }
        let port = listen(&session, 3, local(0));
        drop(reservation);
        listen(&session, 4, remote(remote_port));

        let mut first = client(port);
        let mut second = client(port);
        let mut incoming = client(remote_port);
        let mut target = accept(&service);
        let payload: Vec<_> = (0..65_547).map(|n| (n % 256) as u8).collect();
        for stream in [&mut first, &mut second] {
            received(stream, b"fixture ready\n");
            stream.write_all(&payload).unwrap();
            received(stream, &payload);
        }
        incoming.write_all(&payload).unwrap();
        received(&mut target, &payload);
        target.write_all(b"\0reply\xff").unwrap();
        received(&mut incoming, b"\0reply\xff");
        session
            .tx
            .send(Command::Input(b"cd logs\r".to_vec()))
            .unwrap();
        sees(&session, "\x1b]7;file:///srv/app/logs\x07");

        if close_session {
            session.tx.send(Command::Close).unwrap();
            until(&session, |e| matches!(e, Event::Closed));
        } else {
            stop(&session, 3);
        }
        closed(first);
        closed(second);
        released(port);
        if !close_session {
            target.write_all(b"still active").unwrap();
            received(&mut incoming, b"still active");
            stop(&session, 4);
        }
        closed(incoming);
        closed(target);
        released(remote_port);
        if !close_session {
            session
                .tx
                .send(Command::Input(b"cd ..\r".to_vec()))
                .unwrap();
            sees(&session, "\x1b]7;file:///srv/app\x07");
            session.tx.send(Command::Close).unwrap();
            until(&session, |e| matches!(e, Event::Closed));
        }
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn stopping_one_tunnel_closes_its_flows_and_preserves_the_other_and_shell() {
        exercise(false);
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn session_close_releases_both_listeners_and_all_active_flows() {
        exercise(true);
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn stopping_during_remote_setup_never_cancels_an_unregistered_port() {
        let reservation = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let allowed = reservation.local_addr().unwrap().port();
        let service = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let port = service.local_addr().unwrap().port();
        let server = Server::configured(false, "", allowed).0;
        let session = server.pinned(false);
        drop(reservation);
        // AsyncSSH disconnects on a cancellation request for an unknown
        // listener. Stop immediately, both for a denied and an allowed bind.
        for (id, listen_port) in [(1, port), (2, allowed)] {
            let spec = TunnelSpec {
                direction: TunnelDirection::Remote,
                listen_port,
                host: "127.0.0.1".into(),
                port,
            };
            session.tx.send(Command::StartTunnel { id, spec }).unwrap();
            session.tx.send(Command::StopTunnel(id)).unwrap();
            let result = match state(&session, id) {
                TunnelState::Listening(p) if p == allowed => state(&session, id),
                other => other,
            };
            assert!(
                matches!(result, TunnelState::Stopped)
                    || (listen_port != allowed && matches!(result, TunnelState::Failed(_))),
                "{result:?}"
            );
        }
        released(allowed);
        session
            .tx
            .send(Command::Input(b"cd logs\r".to_vec()))
            .unwrap();
        sees(&session, "\x1b]7;file:///srv/app/logs\x07");
        session.tx.send(Command::Close).unwrap();
        until(&session, |e| matches!(e, Event::Closed));
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn default_fixture_denies_direct_channels_without_killing_the_listener() {
        let server = Server::start();
        let session = server.pinned(false);
        let spec = TunnelSpec {
            direction: TunnelDirection::Local,
            listen_port: 0,
            host: "echo.invalid".into(),
            port: 9437,
        };
        let port = listen(&session, 1, spec);
        let stream = client(port);
        let result = state(&session, 1);
        assert!(matches!(result, TunnelState::Warning(_)), "{result:?}");
        closed(stream);
        let retry = client(port);
        closed(retry);
        session.tx.send(Command::StopTunnel(1)).unwrap();
        // Repeated warnings may be coalesced. Stop must still be acknowledged.
        let result = match state(&session, 1) {
            TunnelState::Warning(_) => state(&session, 1),
            other => other,
        };
        assert!(matches!(result, TunnelState::Stopped), "{result:?}");
        released(port);
        session.tx.send(Command::Close).unwrap();
        until(&session, |e| matches!(e, Event::Closed));
    }
}

fn list(session: &Session, path: &str) -> Vec<String> {
    session.tx.send(Command::List(path.into())).unwrap();
    let Event::Directory { entries, .. } = until(session, |e| matches!(e, Event::Directory { .. }))
    else {
        unreachable!()
    };
    entries.into_iter().map(|e| e.name).collect()
}

fn transfer(
    session: &Session,
    id: u64,
    upload: bool,
    local: &Path,
    path: &str,
) -> Result<u64, String> {
    let remote = path.to_owned();
    let local = PathBuf::from(local);
    let command = if upload {
        Command::Upload {
            id,
            remote,
            local,
            replace: false,
        }
    } else {
        Command::Download { id, remote, local }
    };
    session.tx.send(command).unwrap();
    completed(session, id)
}

fn completed(session: &Session, id: u64) -> Result<u64, String> {
    let event = until(
        session,
        |e| matches!(e,Event::Transfer{id:i,done:true,..} if *i==id),
    );
    let Event::Transfer { bytes, error, .. } = event else {
        unreachable!()
    };
    error.map_or(Ok(bytes), Err)
}

fn upload(id: u64, source: &Path, dest: &str, token: Uuid, resume: bool) -> Command {
    let meta = fs::metadata(source).unwrap();
    Command::UploadResumable {
        id,
        local: source.into(),
        remote: dest.into(),
        token,
        resume,
        replace: false,
        expected_size: meta.len(),
        expected_modified: meta.modified().unwrap(),
    }
}

fn first_bytes(session: &Session, id: u64) -> u64 {
    let event = until(
        session,
        |e| matches!(e, Event::Transfer {id:i, bytes, done, ..} if *i == id && (*bytes != 0 || *done)),
    );
    let Event::Transfer {
        bytes, done: false, ..
    } = event
    else {
        panic!("Expected transfer progress, got {event:?}");
    };
    bytes
}

#[path = "loopback/editor.rs"]
mod editor;

#[path = "loopback/download.rs"]
mod download;

mod between_servers {
    use super::*;
    use hopterm_ssh::copy_between;

    const FROM: &str = "/srv/app/source β.bin";
    const FOLDER: &str = "/srv/app/backups";
    const TO: &str = "/srv/app/backups/report α.bin";

    fn server(faults: &str) -> Server {
        Server::with_fault(false, &format!("relay,{faults}")).0
    }

    fn relay(
        source: &Session,
        target: &Session,
        id: u64,
        to: &str,
        size: u64,
        stamp: u64,
    ) -> Result<(), &'static str> {
        copy_between(
            source,
            target,
            id,
            FROM.into(),
            to.into(),
            size,
            Some(stamp),
        )
    }

    fn seed(source: &Session, salt: u8) -> (Vec<u8>, u64) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("seed.bin");
        // Vary every 32 KiB block so a repeated or swapped chunk is visible.
        let payload: Vec<_> = (0..(768 * 1024 + 17 + usize::from(salt)))
            .map(|i| (i ^ (i >> 15)) as u8 ^ salt)
            .collect();
        fs::write(&path, &payload).unwrap();
        transfer(source, 1, true, &path, FROM).unwrap();
        source.tx.send(Command::List("/srv/app".into())).unwrap();
        let Event::Directory { entries, .. } =
            until(source, |e| matches!(e, Event::Directory { .. }))
        else {
            unreachable!()
        };
        let entry = entries.iter().find(|e| e.name == "source β.bin").unwrap();
        assert_eq!(entry.size, payload.len() as u64);
        (payload, entry.modified.expect("fixture omitted file mtime"))
    }

    fn check_bytes(session: &Session, id: u64, path: &str, expected: &[u8]) {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("download.bin");
        assert_eq!(
            transfer(session, id, false, &local, path).unwrap(),
            expected.len() as u64
        );
        assert!(
            fs::read(local).unwrap() == expected,
            "SFTP data differs for {path}"
        );
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn copy_is_staged_cancellable_and_bound_to_the_reviewed_source() {
        let left = server("");
        let right = server("slow-write,deny-publish");
        assert_ne!(left.fingerprint, right.fingerprint);
        let source = left.pinned(false);
        let target = right.pinned(false);
        let (data, stamp) = seed(&source, 0);
        let size = data.len() as u64;
        assert!(relay(&source, &source, 2, TO, size, stamp).is_err());
        let start =
            |id, to: &str, len, modified| relay(&source, &target, id, to, len, modified).unwrap();

        for (id, len, modified) in [(2, size - 1, stamp), (3, size, stamp ^ 1)] {
            start(id, TO, len, modified);
            assert!(completed(&source, id).is_err());
            assert!(list(&target, FOLDER).is_empty());
        }
        // Existing content on the second host differs from the source.
        start(4, "/srv/app/server.log", size, stamp);
        assert!(completed(&source, 4).is_err());
        check_bytes(&target, 1, "/srv/app/server.log", b"ready\n");

        // Delay a destination write so cancellation races with a real stream,
        // not a job which is still waiting for its first chunk.
        start(5, TO, size, stamp);
        assert!(first_bytes(&source, 5) < size);
        source.tx.send(Command::Cancel(5)).unwrap();
        assert!(completed(&source, 5).unwrap_err().contains("cancel"));
        assert!(list(&target, FOLDER).is_empty());

        // Refuse exactly one final rename after all data was acknowledged.
        start(6, TO, size, stamp);
        assert!(completed(&source, 6).is_err());
        assert!(list(&target, FOLDER).is_empty());
        start(7, TO, size, stamp);
        assert_eq!(completed(&source, 7).unwrap(), size);
        assert_eq!(list(&target, FOLDER), ["report α.bin"]);
        assert!(list(&source, FOLDER).is_empty());
        check_bytes(&target, 2, TO, &data);
        check_bytes(&source, 8, FROM, &data);
        for session in [source, target] {
            session.tx.send(Command::Close).unwrap();
            until(&session, |e| matches!(e, Event::Closed));
        }
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn copy_refuses_to_publish_when_the_private_stage_becomes_public() {
        let left = server("");
        let right = server("widen-stage");
        let source = left.pinned(false);
        let target = right.pinned(false);
        let (data, stamp) = seed(&source, 0);
        relay(&source, &target, 2, TO, data.len() as u64, stamp).unwrap();
        assert!(completed(&source, 2).unwrap_err().contains("staged copy"));
        assert!(list(&target, FOLDER).is_empty());
        check_bytes(&source, 3, FROM, &data);
        for session in [source, target] {
            session.tx.send(Command::Close).unwrap();
            until(&session, |e| matches!(e, Event::Closed));
        }
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn loss_of_source_mid_copy_cleans_the_other_server_before_retry() {
        let left = server("disconnect-read");
        let right = server("");
        let source = left.pinned(false);
        let target = right.pinned(false);
        let (data, stamp) = seed(&source, 0);
        let size = data.len() as u64;
        relay(&source, &target, 2, TO, size, stamp).unwrap();
        interrupted(&source, 2, false);
        assert!(
            list(&target, FOLDER).is_empty(),
            "partial destination leaked"
        );

        let retry = left.pinned(false);
        relay(&retry, &target, 1, TO, size, stamp).unwrap();
        assert_eq!(completed(&retry, 1).unwrap(), size);
        assert_eq!(list(&target, FOLDER), ["report α.bin"]);
        check_bytes(&target, 1, TO, &data);
        for session in [retry, target] {
            session.tx.send(Command::Close).unwrap();
            until(&session, |e| matches!(e, Event::Closed));
        }
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn loss_of_destination_does_not_publish_a_truncated_file() {
        let left = server("");
        let right = server("disconnect-write");
        let source = left.pinned(false);
        let target = right.pinned(false);
        let (data, stamp) = seed(&source, 0);
        let size = data.len() as u64;
        relay(&source, &target, 2, TO, size, stamp).unwrap();
        assert!(completed(&source, 2).is_err());
        until(&target, |e| matches!(e, Event::Closed | Event::Error(_)));
        let inspected = right.pinned(false);
        // Once the peer drops its transport, its private stage may remain.
        // A user-visible destination must never appear until publication.
        assert!(
            list(&inspected, FOLDER)
                .iter()
                .all(|name| name.starts_with(".hopterm-") && name.ends_with(".part"))
        );
        check_bytes(&source, 3, FROM, &data);
        for session in [source, inspected] {
            session.tx.send(Command::Close).unwrap();
            until(&session, |e| matches!(e, Event::Closed));
        }
    }

    #[test]
    #[ignore = "requires an isolated local Python environment with AsyncSSH"]
    fn opposite_directions_with_the_same_job_number_preserve_both_streams() {
        let left = server("short-read");
        let right = server("");
        let a = left.pinned(false);
        let b = right.pinned(false);
        let (first, first_stamp) = seed(&a, 0);
        let (second, second_stamp) = seed(&b, 53);
        let first_size = first.len() as u64;
        let second_size = second.len() as u64;
        relay(&a, &b, 2, TO, first_size, first_stamp).unwrap();
        relay(&b, &a, 2, TO, second_size, second_stamp).unwrap();
        assert_eq!(completed(&a, 2).unwrap(), first_size);
        assert_eq!(completed(&b, 2).unwrap(), second_size);
        check_bytes(&a, 3, TO, &second);
        check_bytes(&b, 3, TO, &first);
        for session in [a, b] {
            assert_eq!(list(&session, FOLDER), ["report α.bin"]);
            session.tx.send(Command::Close).unwrap();
            until(&session, |e| matches!(e, Event::Closed));
        }
    }
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn upload_never_publishes_or_cleans_up_a_replaced_stage() {
    let server = Server::with_fault(false, "replaced-stage").0;
    let session = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("report");
    fs::write(&path, b"upload").unwrap();
    let remote = "/srv/app/backups/report";
    assert!(
        transfer(&session, 1, true, &path, remote)
            .unwrap_err()
            .contains("changed")
    );
    let remaining = list(&session, "/srv/app/backups");
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].starts_with(".hopterm-") && remaining[0].ends_with(".part"));
    session.tx.send(Command::Close).unwrap();
    until(&session, |e| matches!(e, Event::Closed));
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn download_rejects_a_changed_handle_even_if_the_path_still_matches() {
    let server = Server::with_fault(false, "changed-handle").0;
    let session = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("server.log");
    let remote = "/srv/app/server.log";
    assert!(
        transfer(&session, 1, false, &path, remote)
            .unwrap_err()
            .contains("changed")
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    transfer(&session, 2, false, &path, remote).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"ready\n");
    session.tx.send(Command::Close).unwrap();
    until(&session, |e| matches!(e, Event::Closed));
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn tracked_upload_checks_approved_metadata_before_creating_any_stage() {
    let server = Server::start();
    let session = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("changed");
    let remote = "/srv/app/changed";
    let token = Uuid::new_v4();
    let part = format!(".hopterm-{token}.part");
    for (id, resume, change_size) in [
        (1, false, true),
        (2, true, true),
        (3, false, false),
        (4, true, false),
    ] {
        fs::write(&source, b"approved").unwrap();
        let command = upload(id, &source, remote, token, resume);
        let approved_stamp = fs::metadata(&source).unwrap().modified().unwrap();
        // Change only one approved field between queuing and opening.
        let file = fs::OpenOptions::new().write(true).open(&source).unwrap();
        if change_size {
            file.set_len(2).unwrap();
            file.set_modified(approved_stamp).unwrap();
        } else {
            file.set_modified(approved_stamp - Duration::from_secs(120))
                .unwrap();
        }
        drop(file);
        session.tx.send(command).unwrap();
        assert!(completed(&session, id).unwrap_err().contains("approval"));
        let files = list(&session, "/srv/app");
        assert!(!files.contains(&part) && !files.iter().any(|name| name == "changed"));
    }
    session.tx.send(Command::Close).unwrap();
}

fn interrupted(session: &Session, id: u64, close: bool) {
    let start = Instant::now();
    let mut started = false;
    let mut progress = false;
    let mut failed = false;
    loop {
        let e = session
            .rx
            .recv_timeout(Duration::from_secs(6))
            .expect("hung after interruption");
        match e {
            Event::Transfer {
                id: job,
                bytes,
                done,
                error,
            } => {
                assert_eq!(id, job);
                assert!(!failed, "transfer event after completion");
                if done {
                    assert!(error.is_some(), "interrupted transfer reported success");
                    failed = true;
                } else if bytes == 0 {
                    started = true;
                } else if !progress {
                    progress = true;
                    if close {
                        // Allow multiple chunks through before closing.
                        std::thread::sleep(Duration::from_millis(150));
                        session.tx.send(Command::Close).unwrap();
                    }
                }
            }
            Event::Closed => break,
            _ => {}
        }
        assert!(start.elapsed() < Duration::from_secs(6), "unbounded close");
    }
    // An abrupt TCP abort can discard the first acknowledgements even when
    // the server has written several blocks. Require a nonzero receipt only
    // for an intentional close, which the test sends after observing one.
    assert!(started && failed, "missing start or failure before Closed");
    assert!(!close || progress, "missing progress before manual close");
    assert!(session.rx.recv_timeout(Duration::from_secs(2)).is_err());
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn resume_checks_every_prefix_byte_before_appending_after_abrupt_loss() {
    let (server, _) = Server::with_fault(false, "disconnect-write,link-prefix,corrupt-prefix");
    let sender = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let payload: Vec<u8> = (0..512_131).map(|i| (i % 251) as u8).collect();
    let source = temp.path().join("report.bin");
    fs::write(&source, &payload).unwrap();
    let token = Uuid::new_v4();
    let part = format!(".hopterm-{token}.part");
    let remote = "/srv/app/report.bin";
    let send = |session: &Session, id, resume| {
        session
            .tx
            .send(upload(id, &source, remote, token, resume))
            .unwrap();
    };
    send(&sender, 1, false);
    interrupted(&sender, 1, false);

    let session = server.pinned(false);
    let pending = |session: &Session| {
        let files = list(session, "/srv/app");
        assert!(files.contains(&part));
        assert!(!files.iter().any(|p| p == "report.bin"));
    };
    pending(&session);
    // A fresh job cannot claim the staging file of an older one.
    send(&session, 2, false);
    assert!(completed(&session, 2).is_err());
    send(&session, 8, true);
    assert!(completed(&session, 8).unwrap_err().contains("type"));
    fs::write(&source, b"too short").unwrap();
    send(&session, 3, true);
    assert!(completed(&session, 3).unwrap_err().contains("size"));
    fs::write(&source, &payload).unwrap();
    // The fixture corrupts only the last byte of the second 32 KiB read.
    send(&session, 4, true);
    assert!(completed(&session, 4).unwrap_err().contains("differs"));
    pending(&session);

    let unpinned = server.open(None, false);
    until(&unpinned, |e| matches!(e, Event::HostKey { .. }));
    unpinned.tx.send(Command::Trust(true)).unwrap();
    until(&unpinned, |e| matches!(e, Event::Connected));
    send(&unpinned, 1, true);
    assert!(completed(&unpinned, 1).unwrap_err().contains("fingerprint"));
    unpinned.tx.send(Command::Close).unwrap();

    send(&session, 5, true);
    // These bytes are verified, never rewritten. The fixture rejects writes
    // below the existing end of file.
    assert!(first_bytes(&session, 5) >= 96 * 1024);
    assert_eq!(completed(&session, 5).unwrap(), payload.len() as u64);
    assert!(!list(&session, "/srv/app").contains(&part));
    fs::write(&source, b"do not overwrite").unwrap();
    send(&session, 6, true);
    assert!(completed(&session, 6).unwrap_err().contains("exists"));
    let received = temp.path().join("received");
    transfer(&session, 7, false, &received, remote).unwrap();
    assert_eq!(fs::read(received).unwrap(), payload);
    session.tx.send(Command::Close).unwrap();
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn complete_partial_requires_verification_and_only_retries_publication() {
    let (server, _) = Server::with_fault(false, "deny-publish,short-read");
    let first = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bundle");
    let remote = "/srv/app/bundle";
    let token = Uuid::new_v4();
    let payload: Vec<u8> = (0..(768 * 1024 + 5)).map(|i| (i % 251) as u8).collect();
    fs::write(&source, &payload).unwrap();
    first
        .tx
        .send(upload(1, &source, remote, token, false))
        .unwrap();
    assert!(completed(&first, 1).unwrap_err().contains("denied"));
    first.tx.send(Command::Close).unwrap();
    until(&first, |e| matches!(e, Event::Closed));

    let retry = server.pinned(false);
    let mut modified = payload.clone();
    *modified.last_mut().unwrap() ^= 1;
    fs::write(&source, modified).unwrap();
    retry
        .tx
        .send(upload(1, &source, remote, token, true))
        .unwrap();
    assert!(completed(&retry, 1).unwrap_err().contains("differs"));
    fs::write(&source, &payload).unwrap();
    retry
        .tx
        .send(upload(2, &source, remote, token, true))
        .unwrap();
    assert_eq!(first_bytes(&retry, 2), payload.len() as u64);
    assert_eq!(completed(&retry, 2).unwrap(), payload.len() as u64);
    let copy = temp.path().join("copy");
    transfer(&retry, 3, false, &copy, remote).unwrap();
    assert_eq!(fs::read(copy).unwrap(), payload);
    retry.tx.send(Command::Close).unwrap();
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn clean_close_preserves_partial_cancel_removes_it_and_missing_partial_restarts() {
    let (server, _) = Server::with_fault(false, "slow-write");
    let sender = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("media.bin");
    let remote = "/srv/app/media.bin";
    fs::write(&source, vec![42; 8 * 1024 * 1024]).unwrap();
    let token = Uuid::new_v4();
    let part = format!(".hopterm-{token}.part");
    sender
        .tx
        .send(upload(1, &source, remote, token, false))
        .unwrap();
    interrupted(&sender, 1, true);
    let session = server.pinned(false);
    assert!(list(&session, "/srv/app").contains(&part));
    // An early cancellation cannot delete an unverified prefix or tell the UI
    // to forget it. The same job must still be recoverable afterward.
    session
        .tx
        .send(upload(6, &source, remote, token, true))
        .unwrap();
    session.tx.send(Command::Cancel(6)).unwrap();
    assert_ne!(
        completed(&session, 6).unwrap_err(),
        hopterm_ssh::PARTIAL_REMOVED
    );
    assert!(list(&session, "/srv/app").contains(&part));
    session
        .tx
        .send(upload(2, &source, remote, token, true))
        .unwrap();
    assert!(first_bytes(&session, 2) >= 32768);
    session.tx.send(Command::Cancel(2)).unwrap();
    assert_eq!(
        completed(&session, 2).unwrap_err(),
        hopterm_ssh::PARTIAL_REMOVED
    );
    let files = list(&session, "/srv/app");
    assert!(!files.contains(&part) && !files.iter().any(|f| f == "media.bin"));

    session
        .tx
        .send(upload(3, temp.path(), remote, token, true))
        .unwrap();
    assert!(completed(&session, 3).unwrap_err().contains("regular"));
    fs::write(&source, b"missing partial").unwrap();
    session
        .tx
        .send(upload(4, &source, remote, token, true))
        .unwrap();
    assert_eq!(completed(&session, 4).unwrap(), 15);
    let copy = temp.path().join("copy");
    transfer(&session, 5, false, &copy, remote).unwrap();
    assert_eq!(fs::read(copy).unwrap(), b"missing partial");
    session.tx.send(Command::Close).unwrap();
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn interrupted_upload_and_download_retry_on_fresh_pinned_sessions() {
    let (server, _) = Server::with_fault(false, "disconnect-write,disconnect-read");
    let peer = server.pinned(true);
    let sender = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let payload: Vec<u8> = (0..512_131).map(|i| (i % 251) as u8).collect();
    let src = temp.path().join("report.bin");
    fs::write(&src, &payload).unwrap();
    let remote = "/srv/app/report.bin";
    sender
        .tx
        .send(Command::Upload {
            id: 1,
            local: src.clone(),
            remote: remote.into(),
            replace: false,
        })
        .unwrap();
    interrupted(&sender, 1, false);
    assert!(!list(&peer, "/srv/app").iter().any(|p| p == "report.bin"));
    assert_eq!(fs::read(&src).unwrap(), payload);
    peer.tx.send(Command::Input(b"cd logs\r".to_vec())).unwrap();
    sees(&peer, "\x1b]7;file:///srv/app/logs\x07");

    let retry = server.pinned(false);
    assert!(!list(&retry, "/srv/app").iter().any(|p| p == "report.bin"));
    assert_eq!(
        transfer(&retry, 1, true, &src, remote).unwrap(),
        payload.len() as u64
    );
    // A second explicit retry cannot replace a completed destination.
    fs::write(&src, b"changed").unwrap();
    assert!(transfer(&retry, 2, true, &src, remote).is_err());
    let downloads = temp.path().join("downloads");
    fs::create_dir(&downloads).unwrap();
    let dst = downloads.join("received.bin");
    retry
        .tx
        .send(Command::Download {
            id: 3,
            remote: remote.into(),
            local: dst.clone(),
        })
        .unwrap();
    interrupted(&retry, 3, false);
    assert_eq!(
        fs::read_dir(&downloads).unwrap().count(),
        0,
        "local staging file leaked"
    );

    let receiver = server.pinned(false);
    assert!(!dst.exists());
    assert_eq!(
        transfer(&receiver, 1, false, &dst, remote).unwrap(),
        payload.len() as u64
    );
    assert_eq!(fs::read(&dst).unwrap(), payload);
    assert!(transfer(&receiver, 2, false, &dst, remote).is_err());
    assert_eq!(fs::read(&dst).unwrap(), payload);
    assert!(list(&peer, "/srv/app").iter().any(|p| p == "report.bin"));
    until(&peer, |e| matches!(e, Event::Metrics(m) if m.cpu.is_some()));
    for session in [peer, receiver] {
        session.tx.send(Command::Close).unwrap();
        until(&session, |e| matches!(e, Event::Closed));
    }
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn channel_loss_does_not_poison_the_next_sftp_operation() {
    let (server, _) = Server::with_fault(false, "drop-sftp");
    let session = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("sample.dat");
    let dst = temp.path().join("copy.dat");
    fs::write(&src, vec![17; 256 * 1024]).unwrap();
    let remote = "/srv/app/sample.dat";
    transfer(&session, 1, true, &src, remote).unwrap();
    assert!(transfer(&session, 2, false, &dst, remote).is_err());
    assert!(!dst.exists());
    session
        .tx
        .send(Command::Input(b"cd public\r".to_vec()))
        .unwrap();
    sees(&session, "\x1b]7;file:///srv/app/public\x07");
    assert!(list(&session, "/srv/app").iter().any(|s| s == "sample.dat"));
    transfer(&session, 3, false, &dst, remote).unwrap();
    assert_eq!(fs::read(src).unwrap(), fs::read(dst).unwrap());
    session.tx.send(Command::Close).unwrap();
    until(&session, |e| matches!(e, Event::Closed));
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn close_during_stalled_sftp_read_finishes_before_closed() {
    let (server, _) = Server::with_fault(false, "stall-read");
    let session = server.pinned(false);
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("test.bin");
    let dst = temp.path().join("out.bin");
    fs::write(&src, vec![3; 256 * 1024]).unwrap();
    let remote = "/srv/app/stall.bin";
    transfer(&session, 1, true, &src, remote).unwrap();
    session
        .tx
        .send(Command::Download {
            id: 2,
            remote: remote.into(),
            local: dst.clone(),
        })
        .unwrap();
    interrupted(&session, 2, true);
    assert!(!dst.exists());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn backup_channels_are_bound_to_one_authenticated_tab() {
    use hopterm_backup::{generate_recovery_code, restore_via, upload_via};
    use hopterm_ssh::BackupRoute;

    let (server, token) = Server::fixture(true);
    let token = token.unwrap();
    let session = server.open(Some(server.fingerprint.clone()), false);
    until(&session, |e| matches!(e, Event::Connected));
    let route = || BackupRoute::request(|cmd| session.tx.send(cmd).unwrap());
    let code = generate_recovery_code().unwrap();
    let bytes = b"ssh-private-marker".repeat(16_384);
    let mut put = route();
    assert_eq!(upload_via(|| put.open(), &token, &code, &bytes), Ok(1));
    assert!(put.open().is_err());
    let mut get = route();
    let restored = restore_via(|| get.open(), &token, &code, None).unwrap();
    assert!(restored == bytes);
    let wrong = generate_recovery_code().unwrap();
    assert!(restore_via(|| route().open(), &token, &wrong, Some(1)).is_err());

    session
        .tx
        .send(Command::Input(b"echo still-live\r".to_vec()))
        .unwrap();
    sees(&session, "still-live");
    session.tx.send(Command::Close).unwrap();
    until(&session, |e| matches!(e, Event::Closed));
    assert!(get.open().is_err());

    let restricted = Server::start();
    let other = restricted.open(Some(restricted.fingerprint.clone()), false);
    until(&other, |e| matches!(e, Event::Connected));
    let mut denied = BackupRoute::request(|cmd| other.tx.send(cmd).unwrap());
    assert!(denied.open().is_err());
    other.tx.send(Command::Close).unwrap();
}

#[test]
#[ignore = "requires an isolated local Python environment with AsyncSSH"]
fn real_ssh_and_sftp_use_only_the_loopback_fixture() {
    let server = Server::start();
    let mismatch = server.open(Some("SHA256:unrecognized".into()), false);
    assert!(matches!(next(&mismatch),Event::Error(s) if s.contains("changed")));
    assert!(matches!(next(&mismatch), Event::Closed));

    let reject = server.open(None, false);
    assert!(matches!(next(&reject), Event::HostKey { .. }));
    reject.tx.send(Command::Trust(false)).unwrap();
    assert!(matches!(next(&reject), Event::Error(_)));
    assert!(matches!(next(&reject), Event::Closed));

    let a = server.open(None, true);
    let (wake, waiting) = std::sync::mpsc::sync_channel(1);
    a.set_waker(move || {
        let _ = wake.try_send(());
    });
    waiting
        .recv_timeout(Duration::from_secs(15))
        .expect("No wake for host key verification");
    assert!(matches!(next(&a),Event::HostKey{ fingerprint,..} if fingerprint==server.fingerprint));
    assert!(a.rx.recv_timeout(Duration::from_millis(100)).is_err());
    a.tx.send(Command::Trust(true)).unwrap();
    assert!(matches!(next(&a), Event::Connected));
    sees(&a, "\x1b]7;file:///srv/app\x07");
    a.tx.send(Command::Resize {
        cols: 109,
        rows: 34,
    })
    .unwrap();
    sees(&a, "SIZE 109x34");
    a.tx.send(Command::Input(b"cd logs\r".to_vec())).unwrap();
    sees(&a, "\x1b]7;file:///srv/app/logs\x07");

    let b = server.open(Some(server.fingerprint.clone()), false);
    assert!(matches!(next(&b), Event::Connected));
    sees(&b, "\x1b]7;file:///srv/app\x07");
    let Event::Metrics(m) = until(&a, |e| matches!(e,Event::Metrics(m) if m.cpu.is_some())) else {
        unreachable!()
    };
    assert_eq!((m.cpu, m.disk, m.rx), (Some(25.), Some(40), Some(1024.)));
    assert_eq!(m.handles.unwrap().used, 800);
    assert_eq!(m.mounts.len(), 3);
    assert_eq!(m.devices.len(), 2);
    assert!(
        m.mounts
            .iter()
            .any(|r| r.nfs() && r.capacity_percent.is_none())
    );
    a.tx.send(Command::MonitorNetwork(true)).unwrap();
    let Event::Metrics(net) = until(
        &a,
        |e| matches!(e,Event::Metrics(m) if m.mounts.iter().any(|r| r.nfs() && r.capacity_percent.is_some())),
    ) else {
        unreachable!()
    };
    assert!(
        net.mounts
            .iter()
            .any(|r| r.path == "/mnt/reports" && r.capacity_percent == Some(20))
    );
    a.tx.send(Command::Monitor(false)).unwrap();
    assert!(list(&a, ".").iter().any(|e| e == "srv"));
    assert!(list(&b, "/srv/app").iter().any(|e| e == "server.log"));
    a.tx.send(Command::List("/missing".into())).unwrap();
    until(&a, |e| matches!(e, Event::ListFailed(_)));
    change(&a, Command::Mkdir("/srv/app/new".into())).unwrap();
    assert!(change(&a, Command::Mkdir("/srv/app/new".into())).is_err());
    let rename = |from: &str, to: &str| Command::Rename {
        from: from.into(),
        to: to.into(),
    };
    assert!(change(&a, rename("/srv/app/new", "/srv/app/logs")).is_err());
    assert!(change(&a, rename("/srv/app/new", "/srv/elsewhere")).is_err());
    change(&a, rename("/srv/app/new", "/srv/app/renamed")).unwrap();
    assert!(list(&b, "/srv/app").iter().any(|name| name == "renamed"));

    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("source");
    let dst = root.path().join("result");
    fs::create_dir_all(src.join("nested/empty")).unwrap();
    let payload: Vec<u8> = (0..200_123).map(|n| (n % 251) as u8).collect();
    fs::write(src.join("nested/α β.bin"), &payload).unwrap();
    fs::write(src.join("zero"), []).unwrap();
    let remote = "/srv/app/copy";
    assert_eq!(
        transfer(&a, 1, true, &src, remote).unwrap(),
        payload.len() as u64
    );
    assert_eq!(
        transfer(&b, 2, false, &dst, remote).unwrap(),
        payload.len() as u64
    );
    assert_eq!(fs::read(dst.join("nested/α β.bin")).unwrap(), payload);
    assert!(dst.join("nested/empty").is_dir());
    assert_eq!(fs::metadata(dst.join("zero")).unwrap().len(), 0);

    let single = root.path().join("test.txt");
    let existing = "/srv/app/server.log";
    transfer(&a, 3, false, &single, existing).unwrap();
    assert_eq!(fs::read(&single).unwrap(), b"ready\n");
    fs::write(&single, b"unchanged").unwrap();
    assert_eq!(
        transfer(&a, 4, true, &single, existing),
        Err(hopterm_ssh::FILE_EXISTS.to_owned())
    );
    assert!(transfer(&a, 5, false, &single, existing).is_err());
    assert_eq!(fs::read(&single).unwrap(), b"unchanged");
    let confirm = root.path().join("confirm.txt");
    transfer(&b, 6, false, &confirm, existing).unwrap();
    assert_eq!(fs::read(confirm).unwrap(), b"ready\n");

    // An approved replace swaps one regular file and leaves no staging behind.
    let replace = |session: &Session, id, local: &Path, remote: &str| {
        session
            .tx
            .send(Command::Upload {
                id,
                local: local.into(),
                remote: remote.into(),
                replace: true,
            })
            .unwrap();
        completed(session, id)
    };
    replace(&a, 20, &single, existing).unwrap();
    let replaced = root.path().join("replaced.txt");
    transfer(&b, 21, false, &replaced, existing).unwrap();
    assert_eq!(fs::read(replaced).unwrap(), b"unchanged");
    assert!(
        !list(&a, "/srv/app")
            .iter()
            .any(|e| e.starts_with(".hopterm-"))
    );
    // Folders are never replaced, even when asked.
    assert!(replace(&a, 22, &single, remote).is_err());
    assert!(list(&a, remote).iter().any(|e| e == "nested"));

    let big = root.path().join("big.bin");
    fs::write(&big, vec![3; 8 * 1024 * 1024]).unwrap();
    a.tx.send(Command::Upload {
        id: 7,
        local: big,
        remote: "/srv/app/cancel.bin".into(),
        replace: false,
    })
    .unwrap();
    until(&a, |e| {
        if let Event::Transfer {
            id: 7,
            done,
            bytes,
            error,
        } = e
        {
            assert!(
                !done,
                "Upload ended before first progress update: {error:?}"
            );
            return *bytes > 0;
        }
        false
    });
    a.tx.send(Command::Cancel(7)).unwrap();
    let e = until(&a, |e| {
        matches!(
            e,
            Event::Transfer {
                id: 7,
                done: true,
                ..
            }
        )
    });
    assert!(matches!(e,Event::Transfer{error:Some(s),..} if s.contains("cancel")));
    assert!(
        !list(&a, "/srv/app")
            .iter()
            .any(|s| s == "cancel.bin" || s.ends_with(".part"))
    );
    for session in [a, b] {
        session.tx.send(Command::Close).unwrap();
        until(&session, |e| matches!(e, Event::Closed));
    }
}

#[test]
#[ignore = "requires isolated AsyncSSH"]
fn window_adjustments_do_not_reject_a_login_or_trigger_a_second_auth() {
    let (server, _) = Server::with_fault(false, "window-first");
    for integration in [false, true] {
        let mut cfg = server.config(Some(server.fingerprint.clone()), false);
        cfg.shell_integration = integration;
        let client = connect(cfg);
        assert!(matches!(next(&client), Event::Connected));
        assert!(client.authenticated());
        if integration {
            sees(&client, "Using the login shell");
        }
        sees(&client, "login shell ready");
        client
            .tx
            .send(Command::Input(b"roundtrip".to_vec()))
            .unwrap();
        sees(&client, "roundtrip");
        client.tx.send(Command::Close).unwrap();
        until(&client, |e| matches!(e, Event::Closed));
    }
}

#[test]
#[ignore = "requires isolated AsyncSSH"]
fn window_messages_never_turn_real_channel_denials_into_success() {
    for (fault, stage) in [("deny-pty", "(PTY)"), ("deny-shell", "login shell")] {
        let (server, _) = Server::with_fault(false, &format!("window-first,{fault}"));
        let client = server.open(Some(server.fingerprint.clone()), false);
        let Event::Error(reason) = next(&client) else {
            panic!("denied request reported ready");
        };
        assert!(client.authenticated() && reason.contains(stage), "{reason}");
        assert!(matches!(next(&client), Event::Closed));
    }
}

#[test]
#[ignore = "requires isolated AsyncSSH"]
fn sftp_only_lists_on_an_authenticated_transport_without_a_shell() {
    let server = Server::start();
    let s = hopterm_ssh::connect_files(server.config(Some(server.fingerprint.clone()), true), None);
    assert!(matches!(next(&s), Event::Connected));
    assert!(s.gateway().is_none());
    assert!(list(&s, "/srv/app").contains(&"version.txt".to_string()));
    s.tx.send(Command::Close).unwrap();
    assert!(matches!(next(&s), Event::Closed));
}

#[test]
#[ignore = "requires isolated AsyncSSH"]
fn windows_openssh_uses_the_default_shell_even_with_bash_selected() {
    let (server, _) = Server::with_fault(false, "windows-id");
    let mut cfg = server.config(Some(server.fingerprint.clone()), true);
    cfg.shell_integration = true;
    let client = connect(cfg);
    assert!(matches!(next(&client), Event::Connected));
    assert!(client.windows_server());
    sees(&client, "default login ready");
    client.tx.send(Command::Close).unwrap();
    until(&client, |e| matches!(e, Event::Closed));
}
