use super::*;
use hopterm_ssh::{AuthQuestion, AuthRequest, connect_via};
use zeroize::Zeroizing;

pub(super) fn fixture(destination: Option<&Server>) -> Server {
    let secret = Uuid::new_v4().to_string();
    let python = std::env::var_os("HOPTERM_TEST_PYTHON").unwrap_or_else(|| "python".into());
    let mut child = Process::new(python)
        .arg("-u")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/loopback/login.py"))
        .env("HOPTERM_TEST_PASSWORD", &secret)
        .env(
            "HOPTERM_TEST_JUMP_PORT",
            destination.map_or(0, |s| s.port).to_string(),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    let (port, key) = ready.trim().split_once(' ').expect("test server startup");
    Server {
        child,
        secret,
        fingerprint: key.into(),
        workspace: Uuid::new_v4(),
        port: port.parse().unwrap(),
    }
}

pub(super) fn config(server: &Server) -> Config {
    server.config(Some(server.fingerprint.clone()), false)
}

fn ask(session: &Session) -> AuthRequest {
    let event = next(session);
    let Event::Authentication(request) = event else {
        panic!("expected challenge, got {event:?}")
    };
    request
}

fn closed(session: &Session) {
    // Disconnection of a gateway may close the inner channel without a remote exit status.
    for _ in 0..8 {
        match next(session) {
            Event::Closed => return,
            Event::Error(_) | Event::Data(_) => (),
            other => panic!("unexpected additional request or new connection {other:?}"),
        }
    }
    panic!("connection did not close")
}

#[test]
#[ignore = "requires a local AsyncSSH fixture"]
fn interactive_only_after_trust_with_multiple_rounds_and_no_input_replay() {
    let server = fixture(None);
    let mut cfg = server.config(None, false);
    cfg.auth = Auth::Interactive;
    let session = connect(cfg);
    assert!(
        matches!(next(&session),Event::HostKey {fingerprint,..} if fingerprint==server.fingerprint)
    );
    assert!(session.gateway().is_none());
    session.tx.send(Command::Trust(true)).unwrap();
    let first = ask(&session);
    assert!(
        matches!(first.question(),AuthQuestion::Interactive {round:1,title,instructions,prompts}
        if !title.contains('\u{202e}') && !instructions.contains('\n') && prompts.len()==1 && !prompts[0].echo)
    );
    session
        .tx
        .send(Command::Input(b"do-not-replay".to_vec()))
        .unwrap();
    assert!(session.rx.recv_timeout(Duration::from_millis(150)).is_err());
    first
        .answer(vec![Zeroizing::new(server.secret.clone())])
        .unwrap();
    let second = ask(&session);
    assert!(
        matches!(second.question(),AuthQuestion::Interactive {round:2,prompts,..} if prompts.is_empty())
    );
    second.answer(vec![]).unwrap();
    let third = ask(&session);
    assert!(
        matches!(third.question(),AuthQuestion::Interactive {round:3,prompts,..} if prompts.len()==2 && prompts[0].echo && !prompts[1].echo)
    );
    third
        .answer(vec![
            Zeroizing::new("demo".into()),
            Zeroizing::new("test-code".into()),
        ])
        .unwrap();
    assert!(matches!(next(&session), Event::Connected));
    assert!(session.gateway().is_some());
    assert!(
        matches!(next(&session),Event::Data(b) if b==b"fixture-ready\r\n" || b==b"fixture-ready\n")
    );
    assert!(session.rx.recv_timeout(Duration::from_millis(150)).is_err());
    session.tx.send(Command::Close).unwrap();
    closed(&session);
}

#[test]
#[ignore = "requires a local AsyncSSH fixture"]
fn interactive_cancellation_limits_and_changed_key_all_fail_closed() {
    let server = fixture(None);
    for kind in [
        "changed", "cancel", "close", "wrong", "too-many", "overlong", "count",
    ] {
        let mut cfg = config(&server);
        cfg.auth = Auth::Interactive;
        match kind {
            "changed" => cfg.known_fingerprint = Some("mismatch".into()),
            "too-many" | "overlong" => cfg.user = kind.into(),
            _ => (),
        }
        let session = connect(cfg);
        match kind {
            "changed" | "too-many" | "overlong" => (),
            "cancel" => drop(ask(&session)),
            "close" => {
                let request = ask(&session);
                session.tx.send(Command::Close).unwrap();
                closed(&session);
                assert!(request.expired());
                assert!(request.answer(vec![Zeroizing::new("late".into())]).is_err());
                continue;
            }
            "count" => assert!(ask(&session).answer(vec![]).is_err()),
            _ => ask(&session)
                .answer(vec![Zeroizing::new("wrong".into())])
                .unwrap(),
        }
        assert!(matches!(next(&session),Event::Error(e) if !e.contains(&server.secret)));
        closed(&session);
    }
}

#[test]
#[ignore = "requires local AsyncSSH fixtures"]
fn jump_checks_destination_trust_and_closes_with_its_parent() {
    let endpoint = Server::start();
    let middle = fixture(Some(&endpoint));
    let first = fixture(Some(&middle));
    let a = connect(config(&first));
    assert!(matches!(next(&a), Event::Connected));
    sees(&a, "fixture-ready");
    let b = connect_via(config(&middle), None, a.gateway().unwrap());
    assert!(matches!(next(&b), Event::Connected));
    sees(&b, "fixture-ready");
    // Both targets are reachable directly from the test machine. A fallback
    // to direct TCP would incorrectly authenticate these sessions.
    let refused = connect_via(config(&endpoint), None, a.gateway().unwrap());
    assert!(matches!(next(&refused),Event::Error(reason) if reason.contains("jump")));
    closed(&refused);
    let mut wrong = config(&endpoint);
    wrong.known_fingerprint = Some(middle.fingerprint.clone());
    let mismatch = connect_via(wrong, None, b.gateway().unwrap());
    assert!(matches!(next(&mismatch), Event::Error(reason) if reason.contains("host key changed")));
    closed(&mismatch);
    let stale = b.gateway().unwrap();
    let target = connect_via(endpoint.config(None, false), None, b.gateway().unwrap());
    assert!(
        matches!(next(&target),Event::HostKey{fingerprint,..} if fingerprint==endpoint.fingerprint)
    );
    target.tx.send(Command::Trust(true)).unwrap();
    assert!(matches!(next(&target), Event::Connected));
    sees(&target, "\x1b]7;file:///srv/app\x07");
    assert!(list(&target, "/srv/app").contains(&"logs".to_string()));
    a.tx.send(Command::Close).unwrap();
    closed(&a);
    closed(&b);
    closed(&target);
    assert!(b.gateway().is_none());
    let retry = connect_via(config(&endpoint), None, stale);
    assert!(matches!(next(&retry),Event::Error(reason) if reason.contains("jump")));
    closed(&retry);
}

// A separate test process keeps SSH_AUTH_SOCK private to this one case. Other
// threads never see the test agent and this never uses a personal agent.
#[test]
#[ignore = "requires HOPTERM_TEST_OPENSSH=1 on a clean Linux runner"]
fn native_openssh() {
    if std::env::var("HOPTERM_TEST_OPENSSH").as_deref() != Ok("1") {
        return;
    }
    let Ok(key) = std::env::var("HOPTERM_SSHD_TEST_KEY") else {
        if !cfg!(target_os = "linux") {
            return;
        }
        let python = std::env::var_os("HOPTERM_TEST_PYTHON").unwrap_or_else(|| "python".into());
        let status = Process::new(python)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/loopback/openssh.py"))
            .arg(std::env::current_exe().unwrap())
            .arg("login::native_openssh")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let profile = |auth, shell_integration| Config {
        host: "127.0.0.1".into(),
        port: std::env::var("HOPTERM_SSHD_PORT").unwrap().parse().unwrap(),
        user: std::env::var("HOPTERM_SSHD_USER").unwrap(),
        auth,
        known_fingerprint: Some(std::env::var("HOPTERM_SSHD_FINGERPRINT").unwrap()),
        cols: 84,
        rows: 22,
        monitor: false,
        shell_integration,
    };
    let plain = connect(profile(
        Auth::KeyFile {
            path: key.into(),
            passphrase: None,
        },
        false,
    ));
    until(&plain, |e| matches!(e, Event::Connected));
    let exchange = plain
        .key_exchange()
        .expect("missing negotiated key exchange");
    if let Ok(expected) = std::env::var("HOPTERM_SSHD_EXPECT_KEX") {
        assert_eq!(exchange.as_ref(), expected);
    }
    #[cfg(target_os = "linux")]
    {
        plain
            .tx
            .send(Command::Input(b"printf 'term-%s\\n' available\r".to_vec()))
            .unwrap();
        sees(&plain, "term-available");
        let session = connect(profile(Auth::Agent, true));
        let select = ask(&session);
        assert!(matches!(select.question(),AuthQuestion::Agent(ids)
            if ids.len()==2 && ids[1].comment=="authorized" && ids[0].fingerprint!=ids[1].fingerprint));
        select.choose(1).unwrap();
        until(&session, |e| matches!(e, Event::Connected));
        sees(&session, "\x1b]7;file://");
        session
            .tx
            .send(Command::Input(b"printf 'agent-%s\\n' available\r".to_vec()))
            .unwrap();
        sees(&session, "agent-available");
        session.tx.send(Command::Close).unwrap();
        until(&session, |e| matches!(e, Event::Closed));
    }
    #[cfg(windows)]
    sees(&plain, "HOPTERM-PTY-READY");
    plain.tx.send(Command::Close).unwrap();
    until(&plain, |e| matches!(e, Event::Closed));
}

#[test]
#[ignore = "requires a local AsyncSSH fixture"]
fn interactive_second_factor_requires_explicit_partial_success() {
    let server = fixture(None);
    let mut cfg = config(&server);
    cfg.user = "two-step".to_owned();
    cfg.auth = Auth::Password("never-correct".into());
    let rejected = connect(cfg);
    assert!(matches!(next(&rejected), Event::Error(_)));
    closed(&rejected);
    let mut cfg = config(&server);
    cfg.user = "two-step".to_owned();
    let session = connect(cfg);
    let prompt = ask(&session);
    assert!(
        matches!(prompt.question(),AuthQuestion::Interactive {title,..} if title=="Second factor")
    );
    prompt
        .answer(vec![Zeroizing::new("second-factor".into())])
        .unwrap();
    until(&session, |e| matches!(e, Event::Connected));
    sees(&session, "fixture-ready");
    session.tx.send(Command::Close).unwrap();
    closed(&session);
}
