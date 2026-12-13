//! SFTP checkpoints, retry safety and user cancellation over real SSH.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

const REMOTE: &str = "/srv/app/sample.bin";

struct Copy {
    _dir: tempfile::TempDir,
    local: PathBuf,
    partial: PathBuf,
    data: Vec<u8>,
    modified: u64,
    token: Uuid,
}

impl Copy {
    fn seed(session: &Session) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("sample.bin");
        let token = Uuid::new_v4();
        let partial = dir.path().join(format!(".hopterm-{token}.part"));
        let data = (0..(512 * 1024 + 37))
            .map(|i| (i ^ (i >> 15)) as u8)
            .collect::<Vec<_>>();
        let src = dir.path().join("input");
        fs::write(&src, &data).unwrap();
        transfer(session, 1, true, &src, REMOTE).unwrap();
        session.tx.send(Command::List("/srv/app".into())).unwrap();
        let Event::Directory { entries, .. } =
            until(session, |e| matches!(e, Event::Directory { .. }))
        else {
            unreachable!()
        };
        let modified = entries
            .iter()
            .find(|e| e.name == "sample.bin")
            .unwrap()
            .modified
            .unwrap();
        Self {
            _dir: dir,
            local,
            partial,
            data,
            modified,
            token,
        }
    }

    fn stage(&self, bytes: &[u8]) {
        let mut opts = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.write(true)
            .create_new(true)
            .open(&self.partial)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    fn begin(&self, session: &Session, id: u64, offset: Option<usize>) {
        self.start(session, id, offset, false);
    }

    fn start(&self, session: &Session, id: u64, offset: Option<usize>, verify_remote: bool) {
        let n = offset.unwrap_or(0);
        session
            .tx
            .send(Command::DownloadResumable {
                id,
                local: self.local.clone(),
                remote: REMOTE.into(),
                token: self.token,
                resume: offset.is_some(),
                verify_remote,
                expected_size: self.data.len() as u64,
                expected_modified: self.modified,
                offset: n as u64,
                digest: if n == 0 {
                    [0; 32]
                } else {
                    Sha256::digest(&self.data[..n]).into()
                },
            })
            .unwrap();
    }

    fn checkpoint(&self, session: &Session, id: u64) -> usize {
        let Event::DownloadCheckpoint { bytes, digest, .. } = until(
            session,
            |e| matches!(e,Event::DownloadCheckpoint{id:i,..} | Event::Transfer{id:i,done:true,..} if *i==id),
        ) else {
            panic!("Download finished without saving its prefix")
        };
        let len = bytes as usize;
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(&self.data[..len])));
        len
    }

    fn verify(&self, session: &Session, id: u64) {
        assert_eq!(completed(session, id).unwrap(), self.data.len() as u64);
        assert!(fs::read(&self.local).unwrap() == self.data);
        assert!(!self.partial.exists());
    }
}

#[test]
#[ignore = "requires AsyncSSH"]
fn reconnect_and_resume_after_a_dropped_connection() {
    let server = Server::with_fault(false, "disconnect-read").0;
    let session = server.pinned(false);
    let copy = Copy::seed(&session);
    copy.begin(&session, 2, None);
    let n = copy.checkpoint(&session, 2);
    assert!((1..copy.data.len()).contains(&n));
    while !matches!(next(&session), Event::Closed) {}
    assert!(!copy.local.exists());
    let partial = fs::read(&copy.partial).unwrap();
    assert!(partial.len() >= n && partial == copy.data[..partial.len()]);
    let next = server.pinned(false);
    copy.begin(&next, 3, Some(n));
    copy.verify(&next, 3);
}

#[test]
#[ignore = "requires AsyncSSH"]
fn vanished_partial_resets_its_checkpoint_before_restarting() {
    let server = Server::start();
    let session = server.pinned(false);
    let copy = Copy::seed(&session);
    copy.begin(&session, 2, Some(90_000));
    let reset = until(&session, |e| {
        matches!(
            e,
            Event::DownloadCheckpoint { id: 2, .. }
                | Event::Transfer {
                    id: 2,
                    done: true,
                    ..
                }
        )
    });
    assert!(matches!(reset, Event::DownloadCheckpoint {bytes: 0, digest, ..} if digest == [0; 32]));
    assert!(copy.checkpoint(&session, 2) > 0);
    copy.verify(&session, 2);
}

#[test]
#[ignore = "requires AsyncSSH"]
fn retry_skips_the_durable_prefix_and_verifies_the_tail_after_a_crash() {
    let server = Server::with_fault(false, "deny-first-read,short-read").0;
    let session = server.pinned(false);
    let copy = Copy::seed(&session);
    let prefix = 32 * 1024;
    let extra = prefix + 50_003;
    let mut corrupted = copy.data[..extra].to_vec();
    for (id, index) in [(2, 3), (3, extra - 1)] {
        corrupted[index] ^= 1;
        copy.stage(&corrupted);
        copy.begin(&session, id, Some(prefix));
        assert!(completed(&session, id).unwrap_err().contains("Partial"));
        assert!(!copy.local.exists());
        assert!(fs::read(&copy.partial).unwrap() == corrupted);
        corrupted[index] ^= 1;
        fs::remove_file(&copy.partial).unwrap();
    }
    copy.stage(&copy.data[..extra]);
    // This server flatly refuses a request at offset zero. A restart
    // disguised as resume cannot pass.
    copy.begin(&session, 4, Some(prefix));
    copy.verify(&session, 4);
}

#[test]
#[ignore = "requires AsyncSSH"]
fn remote_verification_blocks_rewrites_even_with_unchanged_size_and_mtime() {
    let server = Server::with_fault(false, "rewrite-prefix,short-read").0;
    let session = server.pinned(false);
    let mut copy = Copy::seed(&session);
    let n = 315_995;
    copy.stage(&copy.data[..n]);
    copy.start(&session, 2, Some(n), true);
    let error = completed(&session, 2).unwrap_err();
    assert!(error.contains("prefix changed"), "{error}");
    assert!(fs::read(&copy.partial).unwrap() == copy.data[..n]);
    assert!(!copy.local.exists());

    // Independently seed the same checkpoint as the updated source. Both
    // the saved digest and remaining bytes must now pass.
    fs::remove_file(&copy.partial).unwrap();
    copy.data[270_000] ^= 1;
    copy.stage(&copy.data[..n + 113]);
    copy.start(&session, 3, Some(n), true);
    copy.verify(&session, 3);
}

#[test]
#[ignore = "requires AsyncSSH"]
fn reject_stale_or_unpinned_retries_links_and_competing_destinations() {
    let server = Server::start();
    let session = server.pinned(false);
    let mut copy = Copy::seed(&session);
    let n = 512;
    copy.stage(&copy.data[..n]);
    let fresh = server.open(None, false);
    assert!(matches!(next(&fresh), Event::HostKey { .. }));
    fresh.tx.send(Command::Trust(true)).unwrap();
    until(&fresh, |e| matches!(e, Event::Connected));
    copy.begin(&fresh, 2, Some(n));
    assert!(completed(&fresh, 2).unwrap_err().contains("fingerprint"));

    copy.modified ^= 1;
    copy.begin(&session, 3, Some(n));
    assert!(completed(&session, 3).unwrap_err().contains("changed"));
    copy.modified ^= 1;
    copy.begin(&session, 4, Some(n + 1));
    assert!(completed(&session, 4).is_err());
    copy.begin(&session, 5, None);
    assert!(completed(&session, 5).is_err());

    let victim = copy.local.with_file_name("other");
    fs::hard_link(&copy.partial, &victim).unwrap();
    copy.begin(&session, 6, Some(n));
    assert!(completed(&session, 6).is_err());
    assert!(fs::read(&victim).unwrap() == copy.data[..n]);
    assert!(!copy.local.exists());
    #[cfg(unix)]
    {
        fs::remove_file(&copy.partial).unwrap();
        std::os::unix::fs::symlink(&victim, &copy.partial).unwrap();
        copy.begin(&session, 7, Some(n));
        assert!(completed(&session, 7).is_err());
        assert!(fs::read(&victim).unwrap() == copy.data[..n]);
        assert!(copy.partial.is_symlink());
    }
    fs::remove_file(&copy.partial).unwrap();
    copy.stage(&copy.data[..n]);
    fs::write(&copy.local, b"other app").unwrap();
    copy.begin(&session, 8, Some(n));
    assert!(completed(&session, 8).is_err());
    assert_eq!(fs::read(&copy.local).unwrap(), b"other app");
    assert!(fs::read(&copy.partial).unwrap() == copy.data[..n]);
}

#[test]
#[ignore = "requires AsyncSSH"]
fn pause_preserves_a_verified_checkpoint_and_explicit_cancel_removes_it() {
    for pause in [true, false] {
        let server = Server::with_fault(false, "slow-download").0;
        let session = server.pinned(false);
        let copy = Copy::seed(&session);
        copy.begin(&session, 2, None);
        let n = copy.checkpoint(&session, 2);
        assert!(n > 0 && n < copy.data.len());
        if pause {
            session.tx.send(Command::Pause(2)).unwrap();
            assert_eq!(
                completed(&session, 2).unwrap_err(),
                hopterm_ssh::TRANSFER_PAUSED
            );
            assert!(!copy.local.exists() && copy.partial.exists());
            copy.begin(&session, 3, Some(n));
            copy.verify(&session, 3);
        } else {
            session.tx.send(Command::Cancel(2)).unwrap();
            assert_eq!(
                completed(&session, 2).unwrap_err(),
                hopterm_ssh::DOWNLOAD_REMOVED
            );
            assert!(!copy.local.exists() && !copy.partial.exists());
        }
    }
}

#[test]
#[ignore = "requires AsyncSSH"]
fn no_overwrite_when_a_destination_appears_before_publish() {
    let server = Server::with_fault(false, "slow-download").0;
    let session = server.pinned(false);
    let copy = Copy::seed(&session);
    copy.begin(&session, 2, None);
    let n = copy.checkpoint(&session, 2);
    fs::write(&copy.local, b"competitor").unwrap();
    assert!(completed(&session, 2).unwrap_err().contains("exists"));
    assert_eq!(fs::read(&copy.local).unwrap(), b"competitor");
    assert!(fs::read(&copy.partial).unwrap() == copy.data);
    fs::remove_file(&copy.local).unwrap();
    copy.begin(&session, 3, Some(n));
    copy.verify(&session, 3);
}
