//! Operator policy and bounded Linux probes. No vault access.
#[cfg(feature = "local-approval")]
mod restart;
use hopterm_resources::{Memory, root_used_percent};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    env, fs,
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const CONFIG: &str = "Invalid or inaccessible HopTerm MCP configuration";
const DENIED: &str = "Request outside the configured policy";
const FAILED: &str = "SSH probe unavailable";
const INVALID: &str = "Invalid probe response";
const LIMIT: usize = 16 * 1024;
const HEALTH: &str = "cat /proc/uptime /proc/loadavg /proc/meminfo && LC_ALL=C df -Pk /";

#[derive(Clone)]
pub struct Broker(Option<Arc<Policy>>);

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Policy {
    ssh: PathBuf,
    hosts: Vec<Host>,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Host {
    alias: String,
    host: String,
    user: String,
    port: u16,
    identity: PathBuf,
    #[serde(default)]
    health: bool,
    #[serde(default)]
    services: Vec<String>,
    #[serde(default)]
    restart_user_services: Vec<String>,
}

impl Broker {
    pub fn load() -> Result<Self, &'static str> {
        let Some(path) = env::var_os("HOPTERM_MCP_CONFIG") else {
            return Ok(Self(None));
        };
        let path = PathBuf::from(path);
        let data = read_local(&path, 64 * 1024, true)?;
        let policy = Policy::parse(&data)?;
        if !policy.ssh.is_file() {
            return Err(CONFIG);
        }
        for host in &policy.hosts {
            check_identity(&host.identity)?;
        }
        Ok(Self(Some(Arc::new(policy))))
    }

    pub fn list(&self) -> Value {
        let Some(policy) = &self.0 else {
            return json!([]);
        };
        Value::Array(
            policy
                .hosts
                .iter()
                .map(|h| {
                    let mut listing = json!({
                        "alias": h.alias, "health": h.health, "services": h.services
                    });
                    if !h.restart_user_services.is_empty() {
                        listing["restart_user_services"] = json!(&h.restart_user_services);
                    }
                    listing
                })
                .collect(),
        )
    }

    pub fn restart_enabled(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|p| p.hosts.iter().any(|h| !h.restart_user_services.is_empty()))
    }

    fn lookup(&self, alias: &str) -> Result<(&Path, &Host), &'static str> {
        let policy = self.0.as_ref().ok_or(DENIED)?;
        let host = policy
            .hosts
            .iter()
            .find(|h| h.alias == alias)
            .ok_or(DENIED)?;
        Ok((&policy.ssh, host))
    }

    pub async fn health(&self, alias: &str) -> Result<Value, &'static str> {
        let (ssh, host) = self.lookup(alias)?;
        if !host.health {
            return Err(DENIED);
        }
        let text = run(ssh, host, HEALTH).await?;
        parse_health(&host.alias, &text).ok_or(INVALID)
    }

    pub async fn service(&self, alias: &str, service: &str) -> Result<Value, &'static str> {
        let (ssh, host) = self.lookup(alias)?;
        // Only interpolate the exact, validated policy value into the remote command.
        let unit = host
            .services
            .iter()
            .find(|s| s.as_str() == service)
            .ok_or(DENIED)?;
        let query = format!("systemctl show --property=ActiveState --value -- {unit}");
        let output = run(ssh, host, &query).await?;
        let state = parse_state(&output).ok_or(INVALID)?;
        Ok(json!({"alias": host.alias, "service": unit, "active_state": state}))
    }
}

fn name(value: &str, extra: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn address(host: &str) -> bool {
    host.parse::<IpAddr>().is_ok()
        || host.len() <= 253
            && host
                .split('.')
                .all(|s| s.len() <= 63 && name(s, "-") && !s.ends_with('-'))
}

fn local_path(path: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_)))
        || raw[2..].contains(':')
    {
        return false;
    }
    path.is_absolute()
        && !raw.starts_with("//")
        && !raw.contains(['%', '$'])
        && !raw.chars().any(char::is_control)
        && !raw
            .split(std::path::is_separator)
            .any(|s| matches!(s, "." | ".."))
}

impl Policy {
    fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        let p: Self = serde_json::from_slice(bytes).map_err(|_| CONFIG)?;
        if !local_path(&p.ssh)
            || !matches!(
                p.ssh.file_name().and_then(|n| n.to_str()),
                Some("ssh" | "ssh.exe")
            )
        {
            return Err(CONFIG);
        }
        let mut aliases = HashSet::new();
        for h in &p.hosts {
            let mut units = HashSet::new();
            let mut restarts = HashSet::new();
            if !name(&h.alias, "._-")
                || h.alias.len() > 64
                || !aliases.insert(&h.alias)
                || !address(&h.host)
                || h.port == 0
                || !name(&h.user, "_-")
                || h.user.len() > 64
                || !h.user.as_bytes()[0].is_ascii_alphabetic()
                || h.user.eq_ignore_ascii_case("root")
                || !local_path(&h.identity)
                || h.identity.extension().is_none_or(|ext| ext != "pub")
                || h.restart_user_services.iter().any(|unit| {
                    !cfg!(feature = "local-approval")
                        || unit.len() > 80
                        || !restarts.insert(unit)
                        || !unit
                            .strip_suffix(".service")
                            .is_some_and(|stem| name(stem, "._-"))
                })
                || h.services.iter().any(|unit| {
                    unit.len() > 255
                        || !units.insert(unit)
                        || !unit
                            .strip_suffix(".service")
                            .is_some_and(|stem| name(stem, "._@-"))
                })
            {
                return Err(CONFIG);
            }
        }
        Ok(p)
    }
}

// Keep the operator configuration private and reject links, pipes and devices.
// On Windows the operator must restrict file access with their account ACL.
fn read_local(path: &Path, max: usize, private: bool) -> Result<Vec<u8>, &'static str> {
    if !local_path(path) {
        return Err(CONFIG);
    }
    let info = fs::symlink_metadata(path).map_err(|_| CONFIG)?;
    if !info.is_file() || info.len() > max as u64 {
        return Err(CONFIG);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if info.permissions().mode() & (if private { 0o077 } else { 0o022 }) != 0 {
            return Err(CONFIG);
        }
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut data = Vec::new();
    fs::File::open(path)
        .map_err(|_| CONFIG)?
        .take(max as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| CONFIG)?;
    if data.len() > max {
        return Err(CONFIG);
    }
    Ok(data)
}

fn check_identity(path: &Path) -> Result<(), &'static str> {
    let raw = read_local(path, LIMIT, false)?;
    let key = std::str::from_utf8(&raw).map_err(|_| CONFIG)?;
    check_public_line(key)
}

// OpenSSH parses the key itself. Reject any other file format before spawning it.
fn check_public_line(key: &str) -> Result<(), &'static str> {
    let mut fields = key.split_ascii_whitespace();
    if key.lines().count() != 1
        || !matches!(
            fields.next(),
            Some(
                "ssh-ed25519"
                    | "ssh-rsa"
                    | "ecdsa-sha2-nistp256"
                    | "ecdsa-sha2-nistp384"
                    | "ecdsa-sha2-nistp521"
                    | "sk-ssh-ed25519@openssh.com"
                    | "sk-ecdsa-sha2-nistp256@openssh.com"
            )
        )
        || !fields.next().is_some_and(|blob| {
            blob.len() >= 32
                && blob
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        })
    {
        return Err(CONFIG);
    }
    Ok(())
}

fn command(ssh: &Path, h: &Host, query: &str) -> Command {
    let mut cmd = Command::new(ssh);
    cmd.args(["-F", "none", "-T"]);
    for option in [
        "BatchMode=yes",
        "StrictHostKeyChecking=yes",
        "UpdateHostKeys=no",
        "IdentitiesOnly=yes",
        "PreferredAuthentications=publickey",
        // Suppress fallback identities if the configured public file disappears.
        "IdentityFile=none",
        "CertificateFile=none",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "ForwardAgent=no",
        "ClearAllForwardings=yes",
        "ForwardX11=no",
        "ConnectTimeout=5",
        "ConnectionAttempts=1",
    ] {
        cmd.args(["-o", option]);
    }
    cmd.arg("-i")
        .arg(&h.identity)
        .arg("-p")
        .arg(h.port.to_string())
        .args(["-l", &h.user, "--", &h.host, query])
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    cmd
}

async fn run(ssh: &Path, h: &Host, query: &str) -> Result<String, &'static str> {
    check_identity(&h.identity)?;
    timeout(Duration::from_secs(12), async {
        let mut child = command(ssh, h, query).spawn().map_err(|_| FAILED)?;
        let output = read_output(child.stdout.take().ok_or(FAILED)?).await?;
        if !child.wait().await.map_err(|_| FAILED)?.success() {
            return Err(FAILED);
        }
        Ok(output)
    })
    .await
    .map_err(|_| "SSH probe timed out")?
}

async fn read_output(reader: impl tokio::io::AsyncRead + Unpin) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    reader
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| FAILED)?;
    if bytes.len() > LIMIT {
        return Err(INVALID);
    }
    String::from_utf8(bytes).map_err(|_| INVALID)
}

fn decimal(field: &str) -> Option<f64> {
    if !field.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    field.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn parse_health(alias: &str, data: &str) -> Option<Value> {
    let mut rows = data.lines();
    let mut uptime = rows.next()?.split_ascii_whitespace();
    let seconds = decimal(uptime.next()?)?;
    decimal(uptime.next()?)?;
    let mut load = rows.next()?.split_ascii_whitespace();
    let averages = [
        decimal(load.next()?)?,
        decimal(load.next()?)?,
        decimal(load.next()?)?,
    ];
    if uptime.next().is_some() || load.count() != 2 {
        return None;
    }
    let memory = Memory::parse(data)?;
    let percent = root_used_percent(data)?;
    Some(json!({
        "alias": alias, "uptime_seconds": seconds, "load_average": averages,
        "memory_total_kib": memory.total_kib, "memory_used_kib": memory.used_kib,
        "root_used_percent": percent
    }))
}

fn parse_state(data: &str) -> Option<&str> {
    match data.trim() {
        s @ ("active" | "inactive" | "failed" | "activating" | "deactivating" | "maintenance"
        | "reloading" | "refreshing") => Some(s),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Value {
        let ssh = if cfg!(windows) {
            r"C:\OpenSSH\ssh.exe"
        } else {
            "/usr/bin/ssh"
        };
        let key = if cfg!(windows) {
            r"C:\keys\agent.pub"
        } else {
            "/keys/agent.pub"
        };
        json!({"ssh": ssh, "hosts": [{
            "alias":"build", "host":"lab.example", "user":"monitor",
            "port":22, "identity":key, "services":["nginx.service"]
        }]})
    }

    fn policy(input: &Value) -> Result<Policy, &'static str> {
        Policy::parse(&serde_json::to_vec(input).unwrap())
    }

    #[tokio::test]
    async fn default_deny_and_exact_grants_hide_host_details() {
        let empty = Broker(None);
        assert_eq!(empty.list(), json!([]));
        assert_eq!(empty.health("unknown").await, Err(DENIED));
        let broker = Broker(Some(Arc::new(policy(&config()).unwrap())));
        assert_eq!(
            broker.list(),
            json!([{"alias":"build","health":false,"services":["nginx.service"]}])
        );
        assert_eq!(broker.health("build").await, Err(DENIED));
        assert_eq!(broker.service("BUILD", "nginx.service").await, Err(DENIED));
        assert_eq!(broker.service("build", "nginx").await, Err(DENIED));
        assert_eq!(broker.service("build", "other.service").await, Err(DENIED));
    }

    #[test]
    fn refuse_unscoped_credentials_invalid_hosts_and_unknown_fields() {
        for (key, value) in [
            ("host", json!("-arg")),
            ("host", json!("user@host")),
            ("port", json!(0)),
            ("user", json!("Root")),
            ("user", json!("0")),
            ("identity", json!("relative.pub")),
            (
                "identity",
                json!(if cfg!(windows) {
                    r"C:\keys\id"
                } else {
                    "/keys/id"
                }),
            ),
            ("password", json!("never-echo-me")),
        ] {
            let mut input = config();
            input["hosts"][0][key] = value;
            assert_eq!(policy(&input).err(), Some(CONFIG));
        }
        let mut bad = config();
        let duplicate = bad["hosts"][0].clone();
        bad["hosts"].as_array_mut().unwrap().push(duplicate);
        assert_eq!(policy(&bad).err(), Some(CONFIG));
        let mut bad = config();
        bad["ssh"] = json!("ssh");
        assert_eq!(policy(&bad).err(), Some(CONFIG));
    }

    #[test]
    fn accept_only_literal_service_names() {
        for service in [
            "*.service",
            "x\ny.service",
            "--all.service",
            "x.socket",
            "x;.service",
            "x y.service",
            "x/a.service",
        ] {
            let mut input = config();
            input["hosts"][0]["services"] = json!([service]);
            assert_eq!(policy(&input).err(), Some(CONFIG));
            let mut input = config();
            input["hosts"][0]["restart_user_services"] = json!([service]);
            assert_eq!(policy(&input).err(), Some(CONFIG));
        }
        for names in [json!(["job@.service"]), json!(["a.service", "a.service"])] {
            let mut input = config();
            input["hosts"][0]["restart_user_services"] = names;
            assert_eq!(policy(&input).err(), Some(CONFIG));
        }
    }

    #[cfg(not(feature = "local-approval"))]
    #[test]
    fn read_only_build_rejects_restart_grants() {
        let mut input = config();
        input["hosts"][0]["restart_user_services"] = json!(["job.service"]);
        assert_eq!(policy(&input).err(), Some(CONFIG));
    }

    #[test]
    fn command_has_only_an_explicit_identity_and_no_forwarding_or_prompts() {
        let p = policy(&config()).unwrap();
        let host = &p.hosts[0];
        let cmd = command(&p.ssh, host, HEALTH);
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_str().unwrap())
            .collect();
        assert!(cmd.get_kill_on_drop());
        assert!(args.starts_with(&["-F", "none", "-T"]));
        assert!(args.ends_with(&[
            "-i",
            host.identity.to_str().unwrap(),
            "-p",
            "22",
            "-l",
            "monitor",
            "--",
            "lab.example",
            HEALTH
        ]));
        for option in [
            "IdentitiesOnly=yes",
            "IdentityFile=none",
            "ForwardAgent=no",
            "BatchMode=yes",
            "PreferredAuthentications=publickey",
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
        ] {
            assert!(args.contains(&option));
        }
    }

    #[test]
    fn reject_unknown_or_multiline_key_formats() {
        let example = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA unit-test";
        assert!(check_public_line(example).is_ok());
        assert!(check_public_line("not a key").is_err());
        assert!(check_public_line(&format!("{example}\n{example}")).is_err());
    }

    #[tokio::test]
    async fn reject_oversize_and_non_utf8_responses() {
        let large = vec![b'x'; LIMIT + 1];
        assert_eq!(read_output(&large[..LIMIT]).await.unwrap().len(), LIMIT);
        assert_eq!(read_output(&large[..]).await, Err(INVALID));
        assert_eq!(read_output(&[0xff][..]).await, Err(INVALID));
    }

    #[test]
    fn health_emits_only_numeric_fields_and_an_alias() {
        let sample = "123.00 100.12\n0.60 1.25 1.10 2/500 103\nMemTotal: 1024 kB\nMemAvailable: 768 kB\nPrivate: ignore-me\n/dev/root 8 3 5 38% /\n";
        assert_eq!(
            parse_health("build", sample),
            Some(json!({
                "alias":"build","uptime_seconds":123.0, "load_average":[0.6,1.25,1.1],
                "memory_total_kib":1024,"memory_used_kib":256,"root_used_percent":38
            }))
        );
        for bad in ["NaN", "-1.2", "0.2\nbanner"] {
            assert!(parse_health("build", &sample.replace("0.60", bad)).is_none());
        }
        assert!(parse_health("build", &sample.replace("MemAvailable", "MemFree")).is_none());
    }

    #[test]
    fn service_output_cannot_include_free_text() {
        assert_eq!(parse_state("reloading\n"), Some("reloading"));
        assert_eq!(parse_state("active\nmore"), None);
        assert_eq!(parse_state("unknown"), None);
    }
}
