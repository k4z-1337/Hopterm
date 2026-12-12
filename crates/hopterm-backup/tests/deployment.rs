//! Opt-in CI exercise. Never adopt an operator's Compose project or volume.
use hopterm_backup::{DEFAULT_PORT, generate_recovery_code, restore, upload};
use std::{
    net::{Ipv4Addr, TcpListener},
    path::Path,
    process::Command,
    time::Duration,
};
use zeroize::Zeroizing;

struct Project(String);

impl Project {
    fn compose(&self) -> Command {
        let mut cmd = Command::new("docker");
        cmd.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/backup"))
            .args([
                "compose",
                "--project-name",
                &self.0,
                "--file",
                "compose.yaml",
            ]);
        cmd
    }

    fn run(&self, args: &[&str]) {
        assert!(self.compose().args(args).status().unwrap().success());
    }

    fn pair(&self) -> Zeroizing<String> {
        let output = self
            .compose()
            .args(["exec", "-T", "backup", "hopterm-backup", "pair"])
            .output()
            .unwrap();
        assert!(output.status.success(), "Could not pair the test service");
        let token = Zeroizing::new(String::from_utf8(output.stdout).unwrap());
        assert!(token.trim().starts_with("hts1_"));
        token
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = self
            .compose()
            .args(["down", "--volumes", "--timeout", "3"])
            .status();
    }
}

#[test]
#[ignore = "requires a disposable Docker host and explicit HOPTERM_TEST_DOCKER=1"]
fn encrypted_snapshot_survives_recreation() {
    assert_eq!(std::env::var("HOPTERM_TEST_DOCKER").as_deref(), Ok("1"));
    drop(
        TcpListener::bind((Ipv4Addr::LOCALHOST, DEFAULT_PORT)).expect("Backup port already in use"),
    );
    let project = Project(format!("hopterm-test-{:016x}", getrandom::u64().unwrap()));
    project.run(&["up", "--build", "--detach", "--wait"]);
    let old = project.pair();
    let code = generate_recovery_code().unwrap();
    let data = b"test profile for a disposable container";
    // A running container can briefly precede port readiness.
    for attempt in 0..30 {
        if std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, DEFAULT_PORT)).is_ok() {
            break;
        }
        assert!(attempt < 29, "Container never became ready");
        std::thread::sleep(Duration::from_millis(250));
    }
    assert_eq!(upload(DEFAULT_PORT, old.trim(), &code, data), Ok(1));
    project.run(&["up", "--detach", "--wait", "--force-recreate", "--no-build"]);
    let token = project.pair();
    assert!(restore(DEFAULT_PORT, old.trim(), &code, None).is_err());
    assert_eq!(
        restore(DEFAULT_PORT, token.trim(), &code, Some(1)).unwrap(),
        data
    );
    project.run(&["exec", "-T", "backup", "hopterm-backup", "revoke"]);
    assert!(restore(DEFAULT_PORT, token.trim(), &code, None).is_err());
}
