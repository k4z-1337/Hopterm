use super::*;
use hopterm_ssh::{VpnAction, VpnRequest, connect_files, connect_via};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};

fn submit(session: &Session, action: VpnAction) -> Receiver<Result<Vec<u8>, String>> {
    let (reply, rx) = mpsc::sync_channel(1);
    session
        .tx
        .send(Command::Vpn(Box::new(VpnRequest { action, reply })))
        .unwrap();
    rx
}

fn request(session: &Session, action: VpnAction) -> Result<Vec<u8>, String> {
    submit(session, action)
        .recv_timeout(Duration::from_secs(15))
        .unwrap()
}

#[test]
#[ignore = "requires local AsyncSSH fixtures"]
fn only_the_direct_previously_pinned_shell_can_run_the_helper() {
    let server = Server::start();
    let first = server.open(None, false);
    assert!(matches!(next(&first), Event::HostKey { .. }));
    first.tx.send(Command::Trust(true)).unwrap();
    assert!(matches!(next(&first), Event::Connected));
    let files = connect_files(server.config(Some(server.fingerprint.clone()), false), None);
    assert!(matches!(next(&files), Event::Connected));
    let middle = login::fixture(Some(&server));
    let gateway = connect(login::config(&middle));
    assert!(matches!(next(&gateway), Event::Connected));
    let jumped = connect_via(
        server.config(Some(server.fingerprint.clone()), false),
        None,
        gateway.gateway().unwrap(),
    );
    assert!(matches!(next(&jumped), Event::Connected));
    for session in [first, files, jumped] {
        assert!(
            request(&session, VpnAction::Identity)
                .unwrap_err()
                .contains("direct SSH")
        );
        session.tx.send(Command::Close).unwrap();
    }
}

#[test]
#[ignore = "requires local AsyncSSH fixtures"]
fn bounded_non_pty_exchange_filters_diagnostics_and_requires_success() {
    let server = Server::start();
    let session = server.pinned(false);
    for (action, expected) in [
        (VpnAction::Identity, "identity"),
        (VpnAction::Start(b"\n;\x00$()".to_vec()), "start\n;\x00$()"),
        (VpnAction::Status, "status"),
        (VpnAction::Stop, "stop"),
    ] {
        assert_eq!(request(&session, action).unwrap(), expected.as_bytes());
    }
    let large = VpnAction::Start(vec![b'k'; 2 * 1024 * 1024]);
    assert_eq!(
        request(&session, large).unwrap(),
        format!("start{}", "k".repeat(24)).as_bytes()
    );
    for fault in ["refuse", "oversize", "no-status"] {
        let error = request(&session, VpnAction::Start(fault.as_bytes().to_vec())).unwrap_err();
        assert!(!error.contains("fixture-diagnostic") && !error.contains('\x1b'));
    }
    assert_eq!(request(&session, VpnAction::Status).unwrap(), b"status");
    session.tx.send(Command::Close).unwrap();
    until(&session, |event| {
        if let Event::Data(data) = event {
            assert!(!String::from_utf8_lossy(data).contains("fixture-diagnostic"));
        }
        matches!(event, Event::Closed)
    });
}

#[test]
#[ignore = "requires local AsyncSSH fixtures"]
fn pending_control_request_leaves_shell_live_and_dies_with_it() {
    let server = Server::start();
    let session = server.pinned(false);
    let pending = submit(&session, VpnAction::Start(b"hold".to_vec()));
    assert!(
        request(&session, VpnAction::Stop)
            .unwrap_err()
            .contains("in progress")
    );
    session.tx.send(Command::Input(b"pwd\r".to_vec())).unwrap();
    sees(&session, "/srv/app\r\n");
    session.tx.send(Command::Close).unwrap();
    until(&session, |e| matches!(e, Event::Closed));
    assert_eq!(
        pending.recv_timeout(Duration::from_secs(2)),
        Err(RecvTimeoutError::Disconnected)
    );
}
