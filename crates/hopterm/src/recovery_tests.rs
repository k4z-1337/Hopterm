use super::*;
use crate::session::Direction;
use std::{fs, path::Path, time::Instant};

fn test_tab() -> Tab {
    let mut tab = Tab::empty(41, "Workshop".into());
    let mut p = Profile::default();
    p.address.host = "test.invalid".into();
    p.address.user = "sample".into();
    tab.key = Some(format!("SHA256:{}", "A".repeat(43)));
    tab.profile = Some(p);
    tab.state = State::Live;
    tab
}

#[test]
fn opening_a_workspace_does_not_reconnect_or_send_unfinished_uploads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.bin");
    let ctx = Context::default();
    fs::write(&path, b"fixture").unwrap();
    let mut app = App::open(&ctx, Some(dir.path().to_owned()));
    app.add(test_tab());
    app.work
        .trust
        .insert("[test.invalid]:22".into(), app.tabs[0].key.clone().unwrap());
    app.persist().unwrap();
    app.tabs[0].transfer(Direction::Upload, path.clone(), "/source.bin".into());
    assert!(app.interrupted().is_empty());
    app.tabs[0].files.jobs[0].bytes = 3;
    app.tabs[0].checkpoint();
    drop(app);

    let mut app = App::open(&ctx, Some(dir.path().to_owned()));
    app.add(Tab::empty(1, "Local".into()));
    app.offer_recovery();
    assert!(matches!(app.dialog, Some(Dialog::Recover(None))));
    assert_eq!(app.tabs.len(), 1);
    let item = app.interrupted().pop().unwrap();
    assert_eq!(item.bytes, 3);
    assert!(app.resume_transfer(&item, false).is_err());
    app.add(test_tab());
    // A tab that accepted a new key in-session must reconnect with the pin.
    assert!(app.resume_transfer(&item, false).is_err());
    app.tabs[1].pinned_at_connect = true;
    app.tabs[1].profile.as_mut().unwrap().address.user = "different".into();
    assert!(app.resume_transfer(&item, false).is_err());
    app.tabs[1].profile.as_mut().unwrap().address.user = "sample".into();
    app.tabs[1].key = None;
    assert!(app.resume_transfer(&item, false).is_err());
    app.tabs[1].key = Some(item.fingerprint.clone());
    let key = app.work.trust.remove(&item.endpoint()).unwrap();
    assert!(app.resume_transfer(&item, false).is_err());
    app.work.trust.insert(item.endpoint(), key);
    assert!(app.tabs[1].files.jobs.is_empty());
    fs::write(&path, b"edited fixture").unwrap();
    assert!(app.resume_transfer(&item, false).is_err());
    app.journal.as_ref().unwrap().forget(item.token).unwrap();
    assert!(app.interrupted().is_empty());
    assert_eq!(fs::read(path).unwrap(), b"edited fixture");
    assert!(uploads::Journal::open(dir.path()).unwrap().all().is_empty());
}

#[test]
fn corrupt_journal_and_failed_persistence_never_send_a_tracked_upload() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("pending-uploads.json");
    fs::write(&db, b"invalid").unwrap();
    assert!(uploads::Journal::open(dir.path()).is_err());
    assert_eq!(fs::read(&db).unwrap(), b"invalid");
    fs::remove_file(&db).unwrap();
    let mut app = App::open(&Context::default(), Some(dir.path().to_owned()));
    app.add(test_tab());
    fs::create_dir(&db).unwrap();
    let path = dir.path().join("x");
    fs::write(&path, b"x").unwrap();
    app.tabs[0].transfer(Direction::Upload, path, "/x".into());
    let job = &app.tabs[0].files.jobs[0];
    assert!(job.done && job.error.is_some() && job.token.is_none());
    let id = job.id;
    app.tabs[0].recover_uploads = false;
    app.tabs[0].retry(id);
    let retry = app.tabs[0].files.jobs.last().unwrap();
    assert!(retry.recovery_requested && retry.error.is_some());
    assert!(app.interrupted().is_empty());
}

#[test]
fn disabled_recovery_survives_retry_and_trust_must_be_current() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::open(&Context::default(), Some(dir.path().to_owned()));
    app.add(test_tab());
    let t = &mut app.tabs[0];
    t.recover_uploads = false;
    let path = dir.path().join("example");
    fs::write(&path, b"data").unwrap();
    let id = t.transfer(Direction::Upload, path, "/example".into());
    t.files.jobs[0].done = true;
    t.files.jobs[0].error = Some("Interrupted".into());
    t.recover_uploads = true;
    t.retry(id);
    let j = t.files.jobs.last().unwrap();
    assert!(!j.recovery_requested && j.token.is_none());
    assert!(!dir.path().join("pending-uploads.json").exists());
    assert!(!t.trusted(&app.work));
    app.work
        .trust
        .insert("[test.invalid]:22".into(), t.key.clone().unwrap());
    assert!(t.trusted(&app.work));
    app.work.trust.clear();
    assert!(!t.trusted(&app.work));
}

// This ignored integration test uses the real desktop state machine across three
// processes. The parent owns a temporary workspace and a loopback-only fixture.
#[test]
#[ignore = "requires HOPTERM_TEST_PYTHON with AsyncSSH"]
fn abrupt_exit_and_resume() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command as Process, Stdio},
    };
    if let Some(dir) = std::env::var_os("HOPTERM_TEST_CHILD_DIR") {
        child(Path::new(&dir));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let pw = uuid::Uuid::new_v4().to_string();
    let mut server = Process::new(std::env::var_os("HOPTERM_TEST_PYTHON").unwrap())
        .args(["-u", "-W", "ignore"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-smoke.py"))
        .env("HOPTERM_TEST_PASSWORD", &pw)
        .env("HOPTERM_TEST_APPEND_ONLY", "1")
        .env("HOPTERM_TEST_SFTP_FAULT", "slow-write,slow-download")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ready: serde_json::Value = serde_json::from_str(&line).unwrap();
    let run = |phase: &str| {
        Process::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "recovery_tests::abrupt_exit_and_resume",
                "--nocapture",
            ])
            .env("HOPTERM_TEST_CHILD_DIR", temp.path())
            .env("HOPTERM_TEST_PHASE", phase)
            .env("HOPTERM_TEST_PASSWORD", &pw)
            .env(
                "HOPTERM_TEST_PORT",
                ready["port"].as_u64().unwrap().to_string(),
            )
            .env(
                "HOPTERM_TEST_FINGERPRINT",
                ready["fingerprint"].as_str().unwrap(),
            )
            .status()
            .unwrap()
    };
    let first = run("interrupt");
    let success = first.code() == Some(77)
        && run("recover").code() == Some(78)
        && run("recover-download").success();
    drop(server.stdin.take());
    let _ = server.wait();
    assert!(
        success,
        "Expected deliberate exits during upload and download, then recovery"
    );
    let db = fs::read_to_string(temp.path().join("pending-uploads.json")).unwrap();
    assert_eq!(db, "{}");
}

fn pump(app: &mut App, ctx: &Context, until: impl Fn(&Tab) -> bool) {
    let start = Instant::now();
    let t = &mut app.tabs[app.active];
    loop {
        t.poll(ctx);
        assert!(t.state != State::Closed, "session closed: {:?}", t.error);
        assert!(start.elapsed() < Duration::from_secs(50), "timeout");
        if until(t) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn child(dir: &Path) {
    let ctx = Context::default();
    let mut app = App::open(&ctx, Some(dir.to_owned()));
    let stage = std::env::var("HOPTERM_TEST_PHASE").unwrap();
    let path = dir.join("payload.bin");
    let remote = "/srv/app/payload.bin";
    let bytes: Vec<u8> = (0..16 * 1024 * 1024 + 97)
        .map(|i| (i % 251) as u8)
        .collect();
    if stage == "interrupt" {
        fs::File::create_new(&path).unwrap();
        fs::write(&path, &bytes).unwrap();
        let t = smoke::fixture(1);
        let profile = t.profile.as_ref().unwrap();
        app.work
            .trust
            .insert(profile.address.endpoint(), t.key.clone().unwrap());
        app.persist().unwrap();
        app.add(t);
        pump(&mut app, &ctx, |t| t.state == State::Live);
        app.tabs[0].transfer(Direction::Upload, path, remote.into());
        pump(&mut app, &ctx, |t| {
            t.files.jobs[0].done || t.files.jobs[0].bytes > 0
        });
        let job = &app.tabs[0].files.jobs[0];
        assert!(
            !job.done && job.bytes > 0 && job.token.is_some(),
            "{:?}",
            job.error
        );
        // No Tab::drop, window quit callback, or last-minute persistence.
        std::process::exit(77);
    }
    app.add(Tab::empty(1, "Local".into()));
    app.offer_recovery();
    assert!(matches!(app.dialog, Some(Dialog::Recover(None))));
    let receipt = app.interrupted().pop().unwrap();
    assert!(receipt.bytes > 0 && receipt.bytes < receipt.total);
    let download = stage == "recover-download";
    let dst = dir.join("received").join("payload.bin");
    assert_eq!(receipt.local, if download { &dst } else { &path }.as_path());
    assert_eq!(receipt.remote, remote);
    assert_eq!(receipt.download_sha256.is_some(), download);
    if download {
        use sha2::{Digest, Sha256};
        let digest: [u8; 32] = Sha256::digest(&bytes[..receipt.bytes as usize]).into();
        assert_eq!(receipt.download_sha256, Some(digest));
        assert!(!dst.exists());
    }
    assert!(app.resume_transfer(&receipt, false).is_err());
    app.add(smoke::fixture(2));
    pump(&mut app, &ctx, |t| t.state == State::Live);
    assert!(app.tabs[1].files.jobs.is_empty());
    app.resume_transfer(&receipt, false).unwrap();
    assert!(app.resume_transfer(&receipt, false).is_err());
    pump(&mut app, &ctx, |t| t.files.jobs[0].done);
    let job = &app.tabs[1].files.jobs[0];
    assert!(job.error.is_none(), "{:?}", job.error);
    assert_eq!(job.bytes, bytes.len() as u64);
    assert!(app.interrupted().is_empty());
    if download {
        assert!(fs::read(&dst).unwrap() == bytes);
        assert!(
            !dst.with_file_name(format!(".hopterm-{}.part", receipt.token))
                .exists()
        );
        return;
    }
    fs::create_dir(dst.parent().unwrap()).unwrap();
    app.tabs[1].list(session::Listing::Browse, "/srv/app".into());
    pump(&mut app, &ctx, |t| {
        t.files.listing.is_none() && t.files.download_source(remote).is_some()
    });
    let t = &mut app.tabs[1];
    let id = t.transfer(Direction::Download, dst.clone(), remote.into());
    pump(&mut app, &ctx, |t| {
        t.files.jobs[1].bytes > 0 || t.files.jobs[1].done
    });
    let job = &app.tabs[1].files.jobs[1];
    assert!(!job.done && job.token.is_some(), "{:?}", job.error);
    app.tabs[1].send(Command::Pause(id));
    pump(&mut app, &ctx, |t| t.files.jobs[1].done);
    assert_eq!(
        app.tabs[1].files.jobs[1].error.as_deref(),
        Some(hopterm_ssh::TRANSFER_PAUSED)
    );
    let item = app.interrupted().pop().unwrap();
    assert!(item.download_sha256.is_some() && item.bytes > 0);
    assert!(!dst.exists());
    app.resume_transfer(&item, false).unwrap();
    pump(&mut app, &ctx, |t| {
        t.files.jobs[2].bytes > 0 || t.files.jobs[2].done
    });
    assert!(!app.tabs[1].files.jobs[2].done);
    assert!(app.interrupted().is_empty());
    // No shutdown callback can update an offset or clean up the partial.
    std::process::exit(78);
}
