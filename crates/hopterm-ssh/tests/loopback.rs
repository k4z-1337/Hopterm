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
}

impl Server {
    fn start() -> Self {
        Self::fixture(false).0
    }

    fn fixture(backup: bool) -> (Self, Option<String>) {
        let secret = Uuid::new_v4().to_string();
        let python = std::env::var_os("HOPTERM_TEST_PYTHON").unwrap_or_else(|| "python".into());
        let mut child = Process::new(python)
            .arg("-u")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-smoke.py"))
            .env("HOPTERM_TEST_PASSWORD", &secret)
            .env("HOPTERM_TEST_BACKUP", if backup { "1" } else { "0" })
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
            },
            token,
        )
    }

    fn open(&self, known: Option<String>, monitor: bool) -> Session {
        connect(Config {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "mira".into(),
            auth: Auth::Password(self.secret.clone()),
            known_fingerprint: known,
            cols: 80,
            rows: 24,
            monitor,
            shell_integration: monitor,
        })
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
        Command::Upload { id, remote, local }
    } else {
        Command::Download { id, remote, local }
    };
    session.tx.send(command).unwrap();
    let event = until(
        session,
        |e| matches!(e,Event::Transfer{id:i,done:true,..} if *i==id),
    );
    let Event::Transfer { bytes, error, .. } = event else {
        unreachable!()
    };
    error.map_or(Ok(bytes), Err)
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
    assert!(transfer(&a, 4, true, &single, existing).is_err());
    assert!(transfer(&a, 5, false, &single, existing).is_err());
    assert_eq!(fs::read(&single).unwrap(), b"unchanged");
    let confirm = root.path().join("confirm.txt");
    transfer(&b, 6, false, &confirm, existing).unwrap();
    assert_eq!(fs::read(confirm).unwrap(), b"ready\n");

    let big = root.path().join("big.bin");
    fs::write(&big, vec![3; 8 * 1024 * 1024]).unwrap();
    a.tx.send(Command::Upload {
        id: 7,
        local: big,
        remote: "/srv/app/cancel.bin".into(),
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
