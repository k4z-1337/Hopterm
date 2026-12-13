//! One transient launchd job per explicitly reviewed connection. Nothing is
//! installed in LaunchDaemons. The filter belongs to the recovery record and
//! stays in place if the worker dies.
use super::*;
use sha2::{Digest, Sha256};
use std::{thread::sleep, time::Duration};

const LAUNCHCTL: &str = "/bin/launchctl";
const RETRY: &str = "Mac VPN startup incomplete. Disconnect to release any retained kill switch.";
const BAD: &str = "Invalid VPN session record";
const PENDING: &str = "VPN worker did not stop. Protection is retained.";

pub(super) fn path(name: &str) -> PathBuf {
    Path::new(SESSION).join(name)
}

fn plist(marker: &str) -> Result<String, String> {
    if !token(marker, 32) {
        return Err(BAD.into());
    }
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{PREFIX}{marker}</string>
<key>ProgramArguments</key><array>
<string>{HELPER}</string><string>supervise-{marker}</string>
</array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><false/>
<key>AbandonProcessGroup</key><false/>
<key>ProcessType</key><string>Background</string>
<key>Umask</key><integer>63</integer>
<key>SoftResourceLimits</key><dict><key>Core</key><integer>0</integer></dict>
</dict></plist>
"#
    ))
}

fn save(setup: &Setup) -> Result<String, String> {
    use base64ct::{Base64, Encoding};
    let tmp = stage(ROOT)?;
    let dir = tmp.path();
    let marker = hex::encode(Sha256::digest(dir.as_os_str().as_encoded_bytes()))[..32].to_owned();
    let public = Base64::decode_vec(&setup.peer.rp).map_err(|_| BAD)?;
    for (name, value) in [
        ("launch.plist", plist(&marker)?.as_bytes()),
        ("marker", marker.as_bytes()),
        ("peer.pub", &public),
    ] {
        private_file(&dir.join(name))?
            .write_all(value)
            .map_err(|_| BAD)?;
    }
    serde_json::to_writer(private_file(&dir.join("pair.json"))?, setup).map_err(|_| BAD)?;
    fs::rename(dir, SESSION).map_err(|_| "Cannot save VPN session")?;
    Ok(marker)
}

pub(super) fn marker() -> Result<Option<String>, String> {
    if !Path::new(SESSION).try_exists().map_err(|_| BAD)? {
        return Ok(None);
    }
    private_dir(SESSION, false)?;
    let id = fs::read_to_string(path("marker")).map_err(|_| BAD)?;
    if !token(&id, 32) {
        return Err(BAD.into());
    }
    Ok(Some(id))
}
pub(super) fn load() -> Result<Setup, String> {
    let bytes = fs::read(path("pair.json")).map_err(|_| BAD)?;
    if bytes.len() as u64 > LIMIT {
        return Err(BAD.into());
    }
    client(&bytes)
}

fn registered(marker: &str) -> Result<bool, String> {
    let out = program(LAUNCHCTL)
        .args(["print", &format!("system/{PREFIX}{marker}")])
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| PENDING)?;
    if out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.contains(&format!("supervise-{marker}")) || !text.contains(HELPER) {
            return Err("Refusing to change an unrelated launchd service".into());
        }
        return Ok(true);
    }
    // launchctl ESRCH on current macOS. A successful domain query on its
    // own cannot establish that a specific job is absent.
    if matches!(out.status.code(), Some(3 | 113)) {
        return Ok(false);
    }
    Err("Unable to determine the VPN service state".into())
}

pub(super) fn start(setup: Setup) -> Result<(), String> {
    if marker()?.is_some() {
        return Err("Disconnect the existing Mac VPN first".into());
    }
    if keys::existing()? != setup.own {
        return Err("Local VPN keys changed. Prepare keys again.".into());
    }
    network::preflight(&setup.plan)?;
    let id = save(&setup)?;
    if !program(LAUNCHCTL)
        .args(["bootstrap", "system"])
        .arg(path("launch.plist"))
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err(RETRY.into());
    }
    for _ in 0..150 {
        if path("failed").exists() {
            break;
        }
        if path("ready").is_file() && registered(&id)? {
            return Ok(());
        }
        sleep(Duration::from_millis(100))
    }
    let _ = private_file(&path("stop"));
    Err(RETRY.into())
}

pub(super) fn stop() -> Result<(), String> {
    let Some(id) = marker()? else { return Ok(()) };
    let setup = load()?;
    if !path("stop").exists() {
        private_file(&path("stop"))?;
    }
    if registered(&id)? {
        for _ in 0..40 {
            if path("finished").exists() {
                break;
            }
            sleep(Duration::from_millis(100))
        }
        if !program(LAUNCHCTL)
            .args(["bootout", &format!("system/{PREFIX}{id}")])
            .status()
            .is_ok_and(|s| s.success())
        {
            return Err(PENDING.into());
        }
        for _ in 0..50 {
            if !registered(&id)? {
                break;
            }
            sleep(Duration::from_millis(100))
        }
        if registered(&id)? {
            return Err(PENDING.into());
        }
    }
    network::stop(&setup.plan, Path::new(SESSION))?;
    let retired = stage(ROOT)?;
    fs::rename(SESSION, retired.path().join("retired")).map_err(|_| BAD)?;
    Ok(())
}

pub(super) fn status() -> Result<String, String> {
    let Some(id) = marker()? else {
        return Ok("Stopped".into());
    };
    let setup = load()?;
    if !path("ready").exists()
        || path("failed").exists()
        || !registered(&id)?
        || !network::protected(&setup.plan, Path::new(SESSION))?
    {
        return Ok("VPN protection incomplete. Disconnect and retry".into());
    }
    if !fs::metadata(path("heartbeat"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(12))
    {
        return Ok("Rosenpass is not running. Disconnect and retry".into());
    }
    let device = worker::interface()?;
    let output = command("wg")?
        .args(["show", &device, "latest-handshakes"])
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| BAD)?;
    if !output.status.success() {
        return Err(BAD.into());
    }
    handshake(
        std::str::from_utf8(&output.stdout).map_err(|_| BAD)?,
        &setup.peer.wg,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| BAD)?
            .as_secs(),
    )
}

#[test]
fn launch_plist_rejects_markup_and_contains_no_secrets() {
    assert!(plist("<string>").is_err());
    let id = "abcdef0123456789abcdef0123456789";
    let text = plist(id).unwrap();
    assert!(text.contains(&format!("<string>supervise-{id}</string>")));
    assert!(!text.contains("keyfile") && !text.contains("sh -c"));
}

#[test]
#[ignore = "only on a disposable hosted Mac, with a fresh client identity"]
fn launched_job_checks_identity_before_networking() -> Result<(), String> {
    if std::env::var("HOPTERM_TEST_MAC_VPN").as_deref() != Ok("1")
        || rustix::process::getuid().as_raw() != 0
    {
        return Err("Requires an isolated Mac runner".into());
    }
    use base64ct::{Base64, Encoding};
    let own = keys::existing()?;
    if marker()?.is_some() {
        return Err("Refusing an existing VPN record".into());
    }
    let foreign = Identity {
        wg: Base64::encode_string(&[6; 32]),
        rp: Base64::encode_string(&vec![8; hopterm_vpn::RP_BYTES]),
    };
    // A mismatched local identity stops the launchd worker before it can
    // create an interface. The check exercises a real bootstrap and bootout.
    let setup = Setup {
        plan: Plan::client("192.0.2.251", Some("198.51.100.96/28"), "")?,
        own: foreign,
        peer: own,
    };
    setup.validate()?;
    let id = save(&setup)?;
    if !program(LAUNCHCTL)
        .args(["bootstrap", "system"])
        .arg(path("launch.plist"))
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err("Test launchd bootstrap failed".into());
    }
    for _ in 0..80 {
        if path("finished").exists() {
            break;
        }
        sleep(Duration::from_millis(100));
    }
    let denied =
        path("finished").exists() && path("failed").exists() && !path("utun.name").exists();
    if !registered(&id)? {
        return Err("Missing launchd job".into());
    }
    stop()?;
    if !denied || marker()?.is_some() {
        return Err("Test guard did not fail closed".into());
    }
    Ok(())
}
