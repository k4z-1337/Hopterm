use super::*;

#[test]
fn privilege_boundary_accepts_only_fixed_actions_and_hex() {
    for op in [
        "client-start",
        "client-stop.abc",
        "client-identity.unknown",
        "client-start.a.b",
        "gateway-stop",
        "client-start...",
        "..",
        "client-status -arg",
        "client-identity.0123456789012345678901234567890/",
    ] {
        assert!(Action::parse(op).is_err());
    }
    assert!(Action::parse("client-status").is_ok());
    assert!(
        Action::parse(&format!(
            "client-start.{}.{}",
            "a".repeat(32),
            "2".repeat(64)
        ))
        .is_ok()
    );
}

#[test]
#[ignore = "Only with verified local Windows Rosenpass build or in disposable CI"]
fn windows_rose_exchange() -> Result<()> {
    use std::net::UdpSocket;
    let temp = tempfile::tempdir().unwrap();
    let a = tempfile::tempdir_in(temp.path()).unwrap();
    let b = tempfile::tempdir_in(temp.path()).unwrap();
    let own = keys::disposable(a.path())?;
    assert_eq!(own.identity, keys::load(a.path())?.identity);
    let peer = keys::disposable(b.path())?;
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let endpoint = socket.local_addr().unwrap().to_string();
    drop(socket);
    let mut server = keys::Exchange::start(a.path(), &own, &peer.identity, &endpoint, None)?;
    let mut client = keys::Exchange::start(
        b.path(),
        &peer,
        &own.identity,
        "127.0.0.1:0",
        Some(&endpoint),
    )?;
    let (mut left, mut right) = (None, None);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(35) {
        left = server.poll()?.or(left);
        right = client.poll()?.or(right);
        if let (Some(x), Some(y)) = (&left, &right) {
            assert!(x.as_slice() == y.as_slice(), "Peer secrets differ");
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Rosenpass did not report a complete exchange".into())
}
