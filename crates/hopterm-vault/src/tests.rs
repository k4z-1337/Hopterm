use super::*;

const MASTER: &str = "synthetic test phrase only";
const NEW: &str = "other synthetic test phrase";
const HOST: Binding<'static> = Binding {
    record_id: [1; 16],
    host_key_sha256: [2; 32],
    host: "test.example",
    port: 22,
    username: "guest",
};

#[test]
fn rejects_bad_inputs_before_derivation() {
    for phrase in [
        "short",
        "abcdefg",
        "🗝🗝🗝🗝🗝🗝🗝",
        "                     ",
        &"x".repeat(1025),
    ] {
        assert!(matches!(
            Vault::create(phrase.into()),
            Err(Error::InvalidPassphrase)
        ));
    }
    let mut bytes = [0; 109];
    bytes[..4].copy_from_slice(b"HTV\x01");
    for len in [0, 4, 107, 109] {
        assert!(matches!(
            Vault::from_header(&bytes[..len]),
            Err(Error::InvalidFormat)
        ));
    }
    bytes[3] = 2;
    assert!(matches!(
        Vault::from_header(&bytes[..108]),
        Err(Error::InvalidFormat)
    ));
}

#[test]
fn authenticates_records_and_every_binding_field() {
    let mut vault = Vault::create(MASTER.into()).unwrap();
    let sealed = vault.seal(&HOST, b"test".to_vec()).unwrap();
    assert_ne!(sealed, vault.seal(&HOST, b"test".to_vec()).unwrap());
    for binding in [
        Binding {
            record_id: [9; 16],
            ..HOST
        },
        Binding {
            host_key_sha256: [9; 32],
            ..HOST
        },
        Binding { port: 2222, ..HOST },
        Binding {
            host: "other.example",
            ..HOST
        },
        Binding {
            username: "other",
            ..HOST
        },
    ] {
        assert_eq!(
            vault.with_password(&binding, &sealed, |_| ()),
            Err(Error::Authentication)
        );
    }
    for i in 0..sealed.len() {
        let mut edited = sealed.clone();
        edited[i] ^= 1;
        assert!(
            vault
                .with_password(&HOST, &edited, |_| panic!("released invalid data"))
                .is_err()
        );
    }
    for len in 0..sealed.len() {
        assert!(vault.with_password(&HOST, &sealed[..len], |_| ()).is_err());
    }
    assert!(vault.seal(&HOST, vec![0; MAX_SECRET + 1]).is_err());
    let mut oversized = sealed.clone();
    oversized.resize(MAX_SECRET + crypto::OVERHEAD + format::RECORD.len() + 1, 0);
    assert_eq!(
        vault.with_password(&HOST, &oversized, |_| ()),
        Err(Error::InvalidLength)
    );
    for host in ["", "HOST", "../malformed", "evil\0.example", "127.0.0.01"] {
        assert_eq!(
            vault.seal(&Binding { host, ..HOST }, vec![1]),
            Err(Error::InvalidBinding)
        );
    }
}

#[test]
fn rewrap_requires_old_password_and_preserves_records() {
    let mut vault = Vault::create(MASTER.into()).unwrap();
    let first = vault.header().to_vec();
    let data = vault.seal(&HOST, b"demo".to_vec()).unwrap();
    assert_eq!(
        vault.change_passphrase(NEW.into(), MASTER.into()),
        Err(Error::Authentication)
    );
    assert_eq!(vault.header(), first);
    vault.change_passphrase(MASTER.into(), NEW.into()).unwrap();
    assert!(vault.same_identity(&first));
    assert!(vault.is_unlocked());
    assert_eq!(&vault.header()[..20], &first[..20]);
    assert_ne!(&vault.header()[20..36], &first[20..36]);
    let mut reopened = Vault::from_header(vault.header()).unwrap();
    assert_eq!(
        reopened.with_password(&HOST, &data, |_| ()),
        Err(Error::Locked)
    );
    assert_eq!(reopened.unlock(MASTER.into()), Err(Error::Authentication));
    reopened.unlock(NEW.into()).unwrap();
    assert!(
        reopened
            .with_password(&HOST, &data, |p| p == b"demo")
            .unwrap()
    );
    reopened.lock();
    assert_eq!(
        reopened.with_password(&HOST, &data, |_| ()),
        Err(Error::Locked)
    );
}

#[test]
fn corrupted_header_never_opens() {
    let vault = Vault::create(MASTER.into()).unwrap();
    let mut changed = vault.header().to_vec();
    changed[4] ^= 1;
    let mut tampered = Vault::from_header(&changed).unwrap();
    assert!(!tampered.same_identity(vault.header()));
    assert_eq!(tampered.unlock(MASTER.into()), Err(Error::Authentication));
    assert_eq!(tampered.seal(&HOST, vec![1]), Err(Error::Locked));
}

#[test]
fn os_signals_and_expiry_remove_the_key() {
    let vault = Vault::create(MASTER.into()).unwrap();
    for event in [
        Event::ScreenLocked,
        Event::Suspend,
        Event::Tick,
        Event::UserActivity,
    ] {
        // Inject the clock state without sleeping or repeating the KDF.
        let mut session = Vault::from_header(vault.header()).unwrap();
        session.key = Some(Zeroizing::new(vec![42; 32]));
        let mut now = session.last_activity;
        if matches!(event, Event::Tick | Event::UserActivity) {
            now += IDLE_LIMIT;
        }
        session.on_event_at(event, now);
        assert!(!session.is_unlocked());
        assert!(session.key.is_none());
        assert_eq!(session.seal(&HOST, vec![1]), Err(Error::Locked));
    }
}

#[test]
fn exactly_eight_characters_work_for_creation_and_rotation() {
    let mut v = Vault::create("vault888".into()).unwrap();
    let sealed = v.seal(&HOST, b"test".to_vec()).unwrap();
    assert!(
        v.change_passphrase("vault888".into(), "vault77".into())
            .is_err()
    );
    let next = "鍵1234567";
    v.change_passphrase("vault888".into(), next.into()).unwrap();
    v.lock();
    v.unlock(next.into()).unwrap();
    v.with_password(&HOST, &sealed, |p| assert_eq!(p, b"test"))
        .unwrap();
}

#[test]
fn session_retains_only_the_in_memory_key_until_locked() {
    let mut vault = Vault::create(MASTER.into()).unwrap();
    let header = vault.header().to_vec();
    let record = vault.seal(&HOST, b"example".to_vec()).unwrap();
    vault.set_idle_lock(false);
    vault.last_activity = Instant::now() - IDLE_LIMIT * 3;
    vault.on_event(Event::Tick);
    vault
        .with_password(&HOST, &record, |pw| assert_eq!(pw, b"example"))
        .unwrap();
    assert!(!Vault::from_header(&header).unwrap().is_unlocked());
    vault.on_event(Event::ScreenLocked);
    assert!(!vault.is_unlocked());
    vault.key = Some(Zeroizing::new(vec![4; 32]));
    vault.on_event(Event::Suspend);
    assert!(!vault.is_unlocked());
    vault.key = Some(Zeroizing::new(vec![4; 32]));
    vault.set_idle_lock(true);
    vault.last_activity = Instant::now() - IDLE_LIMIT;
    vault.set_idle_lock(false);
    assert!(!vault.is_unlocked());
}
