use super::*;
use crate::model::Theme;
use std::thread::sleep;

fn wait(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(90),
            "Sync worker timed out"
        );
        sleep(Duration::from_millis(20));
    }
}
fn flush(c: &mut Controller, store: &Store, w: &Workspace, v: &mut Option<Vault>) {
    wait(|| {
        c.poll(store, w, v);
        assert!(c.error.is_none(), "Sync failed: {:?}", c.error);
        !c.pending()
    });
}
fn check(setup: &mut Setup, c: &mut Controller, w: &mut Workspace, store: &Store) {
    setup.connect().unwrap();
    wait(|| {
        assert!(!setup.poll(c, w, store).unwrap());
        setup.checked
    });
    assert!(c.link.is_none());
}
fn apply(
    setup: &mut Setup,
    c: &mut Controller,
    w: &mut Workspace,
    v: &mut Option<Vault>,
    store: &Store,
) {
    setup.prepare(w, v).unwrap();
    wait(|| setup.poll(c, w, store).unwrap());
}
fn profile(v: &mut Option<Vault>, password: &str) -> Profile {
    let mut p = Profile {
        key: PathBuf::from("local-only-key"),
        ..Profile::default()
    };
    p.address.host = "test-profile.example".into();
    p.address.user = "fixture".into();
    p.address.method = Method::Password;
    p.address.normalize().unwrap();
    p.credential = Some(
        Credential::store(
            &p.address,
            format!("SHA256:{}", "A".repeat(43)),
            password,
            v.as_mut(),
        )
        .unwrap(),
    );
    p
}

#[test]
fn unusable_encryption_password_stops_before_database_creation() {
    let mut setup = Setup {
        separate: true,
        ..Default::default()
    };
    for secret in [" ".into(), "x".repeat(1025), "é".repeat(513)] {
        setup.account.encryption = secret;
        assert!(setup.connect().is_err());
        assert!(setup.worker.is_none());
    }
    assert!(hopterm_backup::direct::validate_sync_password(&"é".repeat(512)).is_ok());
}

#[test]
fn consent_is_required_before_linking_or_replacing_a_database() {
    let mut setup = Setup::default();
    let mut v = None;
    let w = Workspace::default();
    assert!(setup.prepare(&w, &mut v).is_err());
    setup.checked = true;
    setup.keep_local = true;
    assert!(setup.prepare(&w, &mut v).is_err());
    assert!(setup.worker.is_none());
}
#[test]
fn keychain_login_is_bound_to_the_destination_and_removed_on_cancel() {
    let mut a = Account::default();
    a.host.push_str("db.example");
    a.password.push_str("synthetic password");
    let key = account::remember(&a).unwrap();
    let mut link = Link {
        key: Some(key),
        label: a.label(),
        include: false,
        revision: 1,
        stamp: None,
        count: 1,
    };
    assert!(link.account(None).is_ok());
    link.label = "redirect.example".into();
    assert!(link.account(None).is_err());
    let json = serde_json::to_string(&link).unwrap();
    assert!(!json.contains(&a.password));
    drop(Prepared {
        key: Some(key),
        imported: None,
    });
    assert!(account::recall(key).is_err());
}
#[test]
fn edits_coalesce_and_sync_never_empties_remote_hosts_without_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut w) = Store::open(dir.path()).unwrap();
    let mut c = Controller::open(Some(dir.path()));
    let mut v = None;
    let a = Account::default();
    let p = profile(&mut v, "sample");
    let id = p.id;
    store.save_profile(&mut w, p).unwrap();
    c.link = Some(Link {
        key: None,
        label: a.label(),
        include: false,
        revision: 1,
        stamp: Some(stamp(&w, false)),
        count: 1,
    });
    c.poll(&store, &w, &mut v);
    assert!(!c.pending());
    w.settings.font = 21.;
    store.save(&w).unwrap();
    c.poll(&store, &w, &mut v);
    assert_eq!(c.status(), "Pending");
    w.settings.font = 16.;
    store.save(&w).unwrap();
    c.poll(&store, &w, &mut v);
    assert!(!c.pending());
    store.remove_profile(&mut w, id).unwrap();
    c.poll(&store, &w, &mut v);
    c.schedule(Duration::ZERO);
    c.poll(&store, &w, &mut v);
    assert_eq!(c.error, Some(NO_HOSTS));
    assert!(c.pending.is_none());
}

#[test]
#[ignore = "requires a disposable loopback database with permission to create hopterm_sync"]
fn reinstall_uses_only_a_database_login() {
    let path = std::env::var_os("HOPTERM_SYNC_TEST_JSON").unwrap();
    let mut values: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(values["host"], "127.0.0.1");
    assert_eq!(values["database"], "hopterm_sync");
    let kind = std::env::var("HOPTERM_SYNC_TEST_ENGINE").unwrap();
    values["engine"] = kind.into();
    values["forwarded"] = true.into();
    values["srv"] = false.into();
    values["include"] = false.into();
    values["encryption"] = "".into();
    if values["auth_source"].is_null() {
        values["auth_source"] = "admin".into();
    }
    let login: Account = serde_json::from_value(values).unwrap();
    let mut first = Setup {
        account: login.clone(),
        ..Setup::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let (store, mut w) = Store::open(dir.path()).unwrap();
    let mut v = Some(Vault::create("first disposable vault".into()).unwrap());
    store.save_vault(&mut w, v.as_ref().unwrap()).unwrap();
    store
        .save_profile(&mut w, profile(&mut v, "initial password"))
        .unwrap();
    let mut c = Controller::open(Some(dir.path()));
    check(&mut first, &mut c, &mut w, &store);
    assert!(
        first.found.is_none(),
        "Expected an empty disposable database"
    );
    first.account.include = true;
    apply(&mut first, &mut c, &mut w, &mut v, &store);
    flush(&mut c, &store, &w, &mut v);
    assert_eq!(c.link.as_ref().unwrap().revision, 1);
    for name in [SYNC_FILE, "workspace.json"] {
        let text = fs::read_to_string(dir.path().join(name)).unwrap();
        assert!(!text.contains(&login.password) && !text.contains("initial password"));
    }
    let old_id = w.hosts[0].id;
    let mut edited = profile(&mut v, "updated password");
    edited.id = old_id;
    edited.address.group = "Production".into();
    store.save_profile(&mut w, edited).unwrap();
    w.settings.theme = Theme::Classic;
    w.settings.font = 19.;
    store.save(&w).unwrap();
    // Reopen before the debounce expires. The local stamp must resume the queued change.
    drop((c, store, first, v, w));
    let (store, mut w) = Store::open(dir.path()).unwrap();
    let mut c = Controller::open(Some(dir.path()));
    let mut v = Some(Vault::from_header(w.header.as_ref().unwrap()).unwrap());
    c.poll(&store, &w, &mut v);
    assert!(c.pending());
    c.schedule(Duration::ZERO);
    c.poll(&store, &w, &mut v);
    assert_eq!(c.error, Some(LOCKED));
    v.as_mut()
        .unwrap()
        .unlock("first disposable vault".into())
        .unwrap();
    flush(&mut c, &store, &w, &mut v);
    assert_eq!(c.link.as_ref().unwrap().revision, 2);
    c.forget(&mut w, &store).unwrap();
    drop((c, store, v, w, dir));
    // All original device files and the database keychain entry are gone.
    let other = tempfile::tempdir().unwrap();
    let (store, mut w) = Store::open(other.path()).unwrap();
    let mut c = Controller::open(Some(other.path()));
    let mut v = Some(Vault::create("brand new master password".into()).unwrap());
    store.save_vault(&mut w, v.as_ref().unwrap()).unwrap();
    let mut setup = Setup {
        account: login.clone(),
        ..Setup::default()
    };
    check(&mut setup, &mut c, &mut w, &store);
    assert_eq!(setup.revision, 2);
    assert!(w.hosts.is_empty() && setup.account.include);
    apply(&mut setup, &mut c, &mut w, &mut v, &store);
    c.poll(&store, &w, &mut v);
    assert!(!c.pending() && w.settings.theme == Theme::Classic && w.settings.font == 19.);
    assert_eq!(w.hosts.len(), 1);
    let p = &w.hosts[0];
    assert!(p.address.group == "Production" && p.key.as_os_str().is_empty() && w.trust.is_empty());
    assert!(
        p.credential
            .as_ref()
            .unwrap()
            .read(&p.address, &mut v)
            .unwrap()
            .as_str()
            == "updated password"
    );
    w.settings.font = 20.;
    store.save(&w).unwrap();
    flush(&mut c, &store, &w, &mut v);
    assert_eq!(c.link.as_ref().unwrap().revision, 3);
    let latest = login.discover(false).unwrap().unwrap();
    assert_eq!(latest.revision, 3);
    let mut changed = login.clone();
    changed.encryption = "wrong decryption password".into();
    assert!(changed.discover(false).is_err());
    w.settings.font = 22.;
    let data = capture(&w, &mut v, true).unwrap();
    assert_eq!(login.push(2, data), Err(CONFLICT));
    c.forget(&mut w, &store).unwrap();
}

#[test]
fn orphaned_link_never_targets_a_recreated_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let key = account::remember(&Account::default()).unwrap();
    let link = Link {
        key: Some(key),
        label: Account::default().label(),
        include: true,
        revision: 4,
        stamp: None,
        count: 5,
    };
    link.save(&dir.path().join(SYNC_FILE)).unwrap();
    let (store, mut w) = Store::open(dir.path()).unwrap();
    let mut c = Controller::open(Some(dir.path()));
    assert_eq!(c.error, Some(MISSING));
    let mut v = None;
    store
        .save_profile(&mut w, profile(&mut v, "synthetic"))
        .unwrap();
    drop((c, store, w));
    let (store, mut w) = Store::open(dir.path()).unwrap();
    c = Controller::open(Some(dir.path()));
    c.poll(&store, &w, &mut v);
    assert_eq!(c.error, Some(MISSING));
    assert!(c.pending.is_none() && c.due.is_none());
    c.forget(&mut w, &store).unwrap();
    assert!(account::recall(key).is_ok());
    account::forget(key).unwrap();
}

#[test]
fn missing_or_corrupt_sync_file_still_allows_local_login_removal() {
    for corrupt in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (store, mut w) = Store::open(dir.path()).unwrap();
        let key = account::remember(&Account::default()).unwrap();
        w.sync_binding = Some(key);
        store.save(&w).unwrap();
        if corrupt {
            fs::write(dir.path().join(SYNC_FILE), b"{").unwrap();
        }
        let mut c = Controller::open(Some(dir.path()));
        c.poll(&store, &w, &mut None);
        assert_eq!(c.error, Some(MISSING));
        assert!(c.pending.is_none() && c.due.is_none());
        c.forget(&mut w, &store).unwrap();
        assert!(account::recall(key).is_err());
        assert!(w.sync_binding.is_none());
        assert!(!dir.path().join(SYNC_FILE).exists());
        drop(store);
        let (store, w) = Store::open(dir.path()).unwrap();
        let mut c = Controller::open(Some(dir.path()));
        c.poll(&store, &w, &mut None);
        assert_eq!(c.status(), "Off");
    }
}

#[test]
fn interrupted_disconnect_can_be_retried_without_a_saved_login() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut w) = Store::open(dir.path()).unwrap();
    let key = account::remember(&Account::default()).unwrap();
    w.sync_binding = Some(key);
    store.save(&w).unwrap();
    let mut c = Controller::open(Some(dir.path()));
    let font = w.settings.font;
    w.settings.font = 0.; // Simulate a refused workspace save after keychain deletion.
    assert_eq!(c.forget(&mut w, &store), Err(SAVE_ERROR));
    assert_eq!(w.sync_binding, Some(key));
    assert!(account::recall(key).is_err());
    assert_eq!(c.error, Some(MISSING));
    w.settings.font = font;
    c.forget(&mut w, &store).unwrap();
    assert_eq!(c.status(), "Off");
    drop(store);
    assert!(Store::open(dir.path()).unwrap().1.sync_binding.is_none());
}

#[test]
fn unacknowledged_write_stays_pending_after_revert_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut w) = Store::open(dir.path()).unwrap();
    let mut c = Controller::open(Some(dir.path()));
    let account = Account::default();
    let key = account::remember(&account).unwrap();
    w.sync_binding = Some(key);
    let link = Link {
        key: Some(key),
        label: account.label(),
        include: false,
        revision: 2,
        stamp: Some(stamp(&w, false)),
        count: 0,
    };
    link.save(&c.path).unwrap();
    c.link = Some(link);
    let original = w.settings.font;
    w.settings.font = 20.;
    store.save(&w).unwrap();
    // Empty synthetic login cannot issue a network request.
    c.begin(&w, &mut None).unwrap();
    w.settings.font = original;
    store.save(&w).unwrap();
    wait(|| {
        c.poll(&store, &w, &mut None);
        c.pending.is_none()
    });
    assert!(c.pending());
    drop(c);
    let mut c = Controller::open(Some(dir.path()));
    c.poll(&store, &w, &mut None);
    assert_eq!(c.status(), "Pending");
    c.forget(&mut w, &store).unwrap();
}

#[test]
fn fresh_restore_without_a_master_key_stages_passwords_in_the_system_store() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut w) = Store::open(dir.path()).unwrap();
    let mut c = Controller::open(Some(dir.path()));
    let mut setup = Setup {
        checked: true,
        revision: 5,
        ..Setup::default()
    };
    setup.account.include = true;
    let mut source = Workspace::default();
    let mut p = Profile::default();
    p.address.host = "sync-keychain.invalid".into();
    p.address.user = "test".into();
    p.address.method = Method::Password;
    p.address.normalize().unwrap();
    p.credential = Some(
        Credential::store(
            &p.address,
            format!("SHA256:{}", "A".repeat(43)),
            "fixture value",
            None,
        )
        .unwrap(),
    );
    source.hosts.push(p);
    let data = capture(&source, &mut None, true).unwrap().encode().unwrap();
    let old = source.hosts.pop().unwrap();
    old.credential.unwrap().delete(&old.address).unwrap();
    setup.found = Some(Remote {
        revision: 5,
        snapshot: Snapshot::parse(&data).unwrap(),
    });
    apply(&mut setup, &mut c, &mut w, &mut None, &store);
    assert_eq!(c.status(), "Synced");
    assert!(w.header.is_none());
    let p = &w.hosts[0];
    let credential = p.credential.as_ref().unwrap();
    assert!(credential.sealed.is_none());
    assert!(credential.read(&p.address, &mut None).unwrap().as_str() == "fixture value");
    let e = capture(&w, &mut None, true).unwrap();
    let encoded = std::thread::spawn(move || e.encode().unwrap())
        .join()
        .unwrap();
    assert!(*encoded == *data);
    assert!(
        !fs::read_to_string(dir.path().join("workspace.json"))
            .unwrap()
            .contains("fixture value")
    );
    let id = p.id;
    store.remove_profile(&mut w, id).unwrap();
    c.forget(&mut w, &store).unwrap();
}
