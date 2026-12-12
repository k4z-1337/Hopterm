use hopterm_backup::{
    MAX_PLAINTEXT, generate_recovery_code, load_file, save_file, validate_recovery_code,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Scratch(PathBuf, Option<PathBuf>);
impl Scratch {
    fn new() -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("backup-{}", getrandom::u64().unwrap()));
        fs::create_dir(&dir).unwrap();
        Self(dir, None)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|part| part == needle)
}

const SAMPLE: &[u8] = br#"{"alias":"private-host","example_password":"test-marker-not-real"}"#;

#[test]
fn local_encrypted_files_are_unique_and_never_overwrite() {
    let scratch = Scratch::new();
    let path = scratch.0.join("first.hopbackup");
    let other = scratch.0.join("second.hopbackup");
    let code = generate_recovery_code().unwrap();
    assert_eq!(code.len(), 53);
    validate_recovery_code(&code).unwrap();
    assert!(validate_recovery_code(&code[1..]).is_err());
    assert!(validate_recovery_code(&code.replace("htr1_", "hts1_")).is_err());
    let mut typo = code.clone();
    typo.replace_range(5..6, if &code[5..6] == "A" { "B" } else { "A" });
    assert!(validate_recovery_code(&typo).is_err());
    save_file(&path, &code, SAMPLE).unwrap();
    save_file(&other, &code, SAMPLE).unwrap();
    assert!(save_file(&path, &code, b"replacement").is_err());
    assert_eq!(load_file(&path, &code).unwrap(), SAMPLE);
    let sealed = fs::read(&path).unwrap();
    assert_ne!(sealed, fs::read(&other).unwrap());
    assert!(!contains(&sealed, b"private-host"));
    assert!(!contains(&sealed, code.as_bytes()));
    assert!(load_file(&path, &generate_recovery_code().unwrap()).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
    }
}

#[test]
fn tampering_truncation_and_oversized_input_fail_closed() {
    let scratch = Scratch::new();
    let path = scratch.0.join("target");
    let code = generate_recovery_code().unwrap();
    assert!(save_file(&path, &code, &[]).is_err());
    assert!(save_file(&path, &code, &vec![0; MAX_PLAINTEXT + 1]).is_err());
    assert!(!path.exists());
    save_file(&path, &code, SAMPLE).unwrap();
    let bytes = fs::read(&path).unwrap();
    for offset in [0, 15, 16, 40, bytes.len() - 1] {
        let mut damaged = bytes.clone();
        damaged[offset] ^= 1;
        fs::write(&path, damaged).unwrap();
        assert!(load_file(&path, &code).is_err());
    }
    for len in [0, 8, 39, bytes.len() - 1] {
        fs::write(&path, &bytes[..len]).unwrap();
        assert!(load_file(&path, &code).is_err());
    }
}

#[cfg(feature = "server")]
mod service {
    use super::*;
    use base64ct::{Base64UrlUnpadded, Encoding};
    use hopterm_backup::{restore, upload};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{SocketAddr, TcpStream},
        process::{Child, Command, Stdio},
        time::Duration,
    };

    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Scratch {
        fn command(&self) -> Command {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_hopterm-backup"));
            for key in [
                "HOPTERM_BACKUP_DATABASE_URL",
                "HOPTERM_BACKUP_DATABASE_URL_FILE",
                "HOPTERM_BACKUP_DB",
                "HOPTERM_BACKUP_ALLOW_PLAINTEXT",
                "HOPTERM_TEST_DATABASE_URL_FILE",
            ] {
                cmd.env_remove(key);
            }
            if let Some(path) = &self.1 {
                cmd.env("HOPTERM_BACKUP_DATABASE_URL_FILE", path)
                    .env("HOPTERM_BACKUP_ALLOW_PLAINTEXT", "1");
            } else {
                cmd.env("HOPTERM_BACKUP_DB", self.0.join("snapshot.db"));
            }
            cmd.env("HOPTERM_BACKUP_PORT", "0").current_dir(&self.0);
            cmd
        }

        fn admin(&self, args: &[&str]) -> String {
            let output = self.command().args(args).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        fn start(&self) -> (Server, u16) {
            let mut server = Server(
                self.command()
                    .arg("serve")
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let mut ready = String::new();
            BufReader::new(server.0.stdout.take().unwrap())
                .read_line(&mut ready)
                .unwrap();
            let address: SocketAddr = ready.trim().parse().unwrap();
            assert!(address.ip().is_loopback());
            (server, address.port())
        }
    }

    #[test]
    fn invalid_remote_settings_never_use_sqlite_or_print_secrets() {
        let dir = Scratch::new();
        for url in [
            "",
            "unsupported://user:test-marker@localhost/db",
            "postgres://test-marker",
            "mysql://test-marker",
            "mongodb://test-marker",
            "postgres://a:b@host/db\nsecond-line",
        ] {
            let out = dir
                .command()
                .env_remove("HOPTERM_BACKUP_DB")
                .env("HOPTERM_BACKUP_DATABASE_URL", url)
                .arg("history")
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert!(!contains(&out.stderr, b"test-marker") && out.stdout.is_empty());
        }
        let missing = dir
            .command()
            .env_remove("HOPTERM_BACKUP_DB")
            .arg("history")
            .output()
            .unwrap();
        assert!(!missing.status.success());
        let clash = dir
            .command()
            .env(
                "HOPTERM_BACKUP_DATABASE_URL",
                "mysql://a:test-marker@host/db",
            )
            .arg("history")
            .output()
            .unwrap();
        assert!(!clash.status.success());
        assert!(dir.0.read_dir().unwrap().next().is_none());
    }

    #[cfg(any(
        feature = "postgres-store",
        feature = "mysql-store",
        feature = "mongo-store"
    ))]
    #[test]
    #[ignore = "requires a disposable, empty loopback database and HOPTERM_TEST_DATABASE_URL_FILE"]
    fn remote_store_roundtrip() {
        let mut d = Scratch::new();
        let path = std::env::var_os("HOPTERM_TEST_DATABASE_URL_FILE")
            .expect("Provide the test database URL file.");
        let url = zeroize::Zeroizing::new(fs::read_to_string(&path).unwrap());
        let authority = url.split_once("://").unwrap().1.split('/').next().unwrap();
        let host = authority.rsplit_once('@').unwrap().1;
        assert!(
            host.starts_with("127.0.0.1:") && host[10..].parse::<u16>().is_ok(),
            "Only disposable loopback fixtures are supported."
        );
        d.1 = Some(Path::new(&path).canonicalize().unwrap());
        // None of the disposable test servers have a trusted TLS certificate.
        let unsafe_transport = d
            .command()
            .env_remove("HOPTERM_BACKUP_ALLOW_PLAINTEXT")
            .arg("history")
            .output()
            .unwrap();
        assert!(
            !unsafe_transport.status.success(),
            "TLS must be verified by default"
        );
        assert!(!contains(&unsafe_transport.stderr, url.trim().as_bytes()));
        assert_eq!(
            d.admin(&["history"]).lines().count(),
            1,
            "Expected a new test database."
        );
        let token = d.admin(&["pair"]);
        let code = generate_recovery_code().unwrap();
        let (server, port) = d.start();
        assert!(restore(port, &token, &code, None).is_err());
        let mut competing = pending(port, &token);
        let mut revoked = pending(port, &token);
        assert_eq!(upload(port, &token, &code, SAMPLE), Ok(1));
        d.admin(&["export", "1", "one.hopbackup"]);
        let sealed = fs::read(d.0.join("one.hopbackup")).unwrap();
        assert!(!contains(&sealed, b"test-marker-not-real"));
        assert_eq!(
            load_file(&d.0.join("one.hopbackup"), &code).unwrap(),
            SAMPLE
        );
        let reply = |s: &mut TcpStream| {
            s.write_all(&(sealed.len() as u32).to_be_bytes()).unwrap();
            s.write_all(&sealed).unwrap();
            let mut status = [0];
            s.read_exact(&mut status).unwrap();
            status[0]
        };
        assert_eq!(
            reply(&mut competing),
            3,
            "concurrent writer must be rejected"
        );
        let next = d.admin(&["pair"]);
        assert_eq!(
            reply(&mut revoked),
            1,
            "recheck authentication when committing"
        );
        assert!(restore(port, &token, &code, None).is_err());
        let large = vec![b'G'; MAX_PLAINTEXT];
        assert_eq!(upload(port, &next, &code, &large), Ok(2));
        drop(server);
        let (_running, port) = d.start();
        assert_eq!(restore(port, &next, &code, None).unwrap(), large);
        assert_eq!(restore(port, &next, &code, Some(1)).unwrap(), SAMPLE);
        assert_eq!(d.admin(&["history"]).lines().count(), 3);
        assert!(
            !d.command()
                .args(["prune-before", "3"])
                .output()
                .unwrap()
                .status
                .success()
        );
        d.admin(&["prune-before", "2"]);
        assert!(restore(port, &next, &code, Some(1)).is_err());
        assert_eq!(d.admin(&["history"]).lines().count(), 2);
        d.admin(&["revoke"]);
        assert!(restore(port, &next, &code, None).is_err());
    }

    #[test]
    fn loopback_restore_across_restart_rotation_export_and_pruning() {
        let dir = Scratch::new();
        let code = generate_recovery_code().unwrap();
        let token = dir.admin(&["pair"]);
        assert!(validate_recovery_code(&token).is_err());
        let (server, port) = dir.start();
        assert!(restore(port, &token, &code, None).is_err());
        assert_eq!(upload(port, &token, &code, SAMPLE), Ok(1));
        assert_eq!(upload(port, &token, &code, b"second"), Ok(2));
        drop(server);
        let db = fs::read(dir.0.join("snapshot.db")).unwrap();
        for marker in [
            b"private-host".as_slice(),
            b"test-marker-not-real",
            code.as_bytes(),
            token.as_bytes(),
        ] {
            assert!(!contains(&db, marker));
        }
        let (_running, port) = dir.start();
        let replacement = dir.admin(&["pair"]);
        assert!(restore(port, &token, &code, None).is_err());
        assert!(upload(port, &token, &code, b"blocked").is_err());
        assert!(restore(port, &replacement, &generate_recovery_code().unwrap(), None).is_err());
        assert_eq!(restore(port, &replacement, &code, None).unwrap(), b"second");
        assert_eq!(restore(port, &replacement, &code, Some(1)).unwrap(), SAMPLE);
        assert!(restore(port, &replacement, &code, Some(3)).is_err());
        assert_eq!(dir.admin(&["history"]).lines().count(), 3);
        dir.admin(&["export", "1", "offline.hopbackup"]);
        assert_eq!(
            load_file(&dir.0.join("offline.hopbackup"), &code).unwrap(),
            SAMPLE
        );
        assert!(
            !dir.command()
                .args(["prune-before", "3"])
                .output()
                .unwrap()
                .status
                .success()
        );
        dir.admin(&["prune-before", "2"]);
        assert!(restore(port, &replacement, &code, Some(1)).is_err());
        assert_eq!(restore(port, &replacement, &code, None).unwrap(), b"second");
        dir.admin(&["revoke"]);
        assert!(restore(port, &replacement, &code, None).is_err());
    }

    // Hold an authorized upload between obtaining its revision and committing.
    fn pending(port: u16, token: &str) -> TcpStream {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut raw = [0; 36];
        Base64UrlUnpadded::decode(&token[5..], &mut raw).unwrap();
        socket.write_all(b"HOPNET01\x01").unwrap();
        socket.write_all(&raw[..32]).unwrap();
        let mut reply = [0; 9];
        socket.read_exact(&mut reply).unwrap();
        assert_eq!(reply[0], 0);
        socket
    }

    #[test]
    fn interrupted_oversized_and_stale_uploads_preserve_current_revision() {
        let dir = Scratch::new();
        let code = generate_recovery_code().unwrap();
        let token = dir.admin(&["pair"]);
        let (_running, port) = dir.start();
        let mut short = pending(port, &token);
        short.write_all(&1000u32.to_be_bytes()).unwrap();
        short.write_all(b"truncated").unwrap();
        drop(short);
        let mut huge = pending(port, &token);
        huge.write_all(&u32::MAX.to_be_bytes()).unwrap();
        drop(huge);
        let mut stale = pending(port, &token);
        assert_eq!(upload(port, &token, &code, SAMPLE), Ok(1));
        dir.admin(&["export", "1", "stale.hopbackup"]);
        let bytes = fs::read(dir.0.join("stale.hopbackup")).unwrap();
        stale
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .unwrap();
        stale.write_all(&bytes).unwrap();
        let mut status = [0];
        stale.read_exact(&mut status).unwrap();
        assert_eq!(status, [3]); // conflict
        assert_eq!(restore(port, &token, &code, None).unwrap(), SAMPLE);
        assert_eq!(dir.admin(&["history"]).lines().count(), 2);
    }
}
