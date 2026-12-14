use super::*;
use hopterm_ssh::{VpnAction, VpnRequest, connect_files, connect_via};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};

fn submit(
    session: &Session,
    action: VpnAction,
    password: Option<&str>,
) -> Receiver<Result<Vec<u8>, String>> {
    let (reply, rx) = mpsc::sync_channel(1);
    session
        .tx
        .send(Command::Vpn(Box::new(VpnRequest {
            action,
            reply,
            sudo: password.map(|p| zeroize::Zeroizing::new(p.to_owned())),
        })))
        .unwrap();
    rx
}

fn request(session: &Session, action: VpnAction) -> Result<Vec<u8>, String> {
    submit(session, action, None)
        .recv_timeout(Duration::from_secs(15))
        .unwrap()
}

fn admin(session: &Session, action: VpnAction, password: &str) -> Result<Vec<u8>, String> {
    submit(session, action, Some(password))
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
        for action in [
            VpnAction::Identity,
            VpnAction::CheckGateway,
            VpnAction::InstallGateway {
                forward: true,
                package_sha256: "a".repeat(64),
            },
        ] {
            assert!(
                request(&session, action)
                    .unwrap_err()
                    .contains("direct SSH")
            );
        }
        session.tx.send(Command::Close).unwrap();
    }
}

const EMPTY: &[u8] = b"ready ubuntu-24.04 0 0 0 1 1 0 1 0 - 0 0\n";

#[test]
#[ignore = "requires local AsyncSSH fixtures"]
fn setup_preserves_the_reviewed_forwarding_choice_and_quotes_the_exact_scripts() {
    let server = Server::start();
    let session = server.pinned(false);
    assert_eq!(request(&session, VpnAction::CheckGateway).unwrap(), EMPTY);
    for forward in [false, true] {
        assert_eq!(
            request(
                &session,
                VpnAction::InstallGateway {
                    forward,
                    package_sha256: "a".repeat(64)
                }
            )
            .unwrap(),
            b"installed\n"
        );
        let expected = if forward {
            b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 1 0\n"
        } else {
            b"ready ubuntu-24.04 1 1 1 1 1 0 1 1 - 1 0\n"
        };
        assert_eq!(
            request(&session, VpnAction::CheckGateway).unwrap(),
            expected
        );
    }
    session.tx.send(Command::Close).unwrap();
}

#[test]
#[ignore = "requires local AsyncSSH fixtures"]
fn sudo_uses_only_the_prompt_and_waits_for_ready_before_the_payload() {
    for fault in ["", "vpn-no-prompt"] {
        let server = Server::with_fault(false, fault).0;
        let session = server.pinned(false);
        // Fresh, fictitious fixture marker unrelated to the SSH login.
        let password = format!("{}: $()'! ", server.workspace.simple());
        let install = VpnAction::InstallGateway {
            forward: true,
            package_sha256: "a".repeat(64),
        };
        let reply = admin(&session, install, &password);
        assert!(reply.is_ok_and(|bytes| bytes == b"installed\n"));
        let payload = b"public\n;\x00$()";
        let reply = admin(&session, VpnAction::Start(payload.to_vec()), &password);
        assert!(reply.is_ok_and(|bytes| bytes == b"startpublic\n;\x00$()"));
        session.tx.send(Command::Close).unwrap();
        let mut screen = Vec::new();
        until(&session, |event| {
            if let Event::Data(bytes) = event {
                screen.extend_from_slice(bytes);
            }
            matches!(event, Event::Closed)
        });
        let screen = String::from_utf8_lossy(&screen);
        assert!(!screen.contains(&server.workspace.simple().to_string()));
        assert!(!screen.contains("HT_ADMIN_") && !screen.contains("fixture-diagnostic"));
    }
}

#[test]
#[ignore = "requires local AsyncSSH fixtures"]
fn setup_rejects_invalid_credentials_repeated_prompts_and_private_diagnostics() {
    let server = Server::with_fault(false, "vpn-repeat,vpn-install-refused").0;
    let session = server.pinned(false);
    let password = format!("{}: $()'! ", server.workspace.simple());
    for action in [
        VpnAction::CheckGateway,
        VpnAction::InstallGateway {
            forward: false,
            package_sha256: "a".repeat(64),
        },
        VpnAction::Start(b"never sent".to_vec()),
    ] {
        let reply = admin(&session, action, &password);
        assert!(
            reply.is_err_and(|e| e.starts_with("Gateway administrator approval failed")
                && !e.contains(&password)
                && !e.contains("fixture-diagnostic"))
        );
    }
    for invalid in ["", "a\nb", "a\rb", "a\0b", &"x".repeat(1025)] {
        assert!(admin(&session, VpnAction::Stop, invalid).is_err());
    }
    let reply = request(
        &session,
        VpnAction::InstallGateway {
            forward: true,
            package_sha256: "a".repeat(64),
        },
    );
    assert!(reply.is_err_and(|e| e.contains("Could not run setup")
        && !e.contains("fixture-diagnostic")
        && !e.contains('\x1b')));
    assert_eq!(request(&session, VpnAction::CheckGateway).unwrap(), EMPTY);
    session.tx.send(Command::Close).unwrap();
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
    let error = request(&session, VpnAction::Start(b"explain".to_vec())).unwrap_err();
    // The helper's reason replaces the generic Set up gateway advice.
    assert_eq!(
        error,
        "Gateway action failed: Disconnect the existing VPN first[2J."
    );
    assert!(!error.contains("fixture-diagnostic") && !error.contains('\x1b'));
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
    let pending = submit(&session, VpnAction::Start(b"hold".to_vec()), None);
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
