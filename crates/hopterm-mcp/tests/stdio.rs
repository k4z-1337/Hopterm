//! Exercise the real binary with an empty allowlist or a disposable local fixture.
//! Never use the developer's configuration, SSH agent, hosts or network.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(10);

struct Client {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    id: u32,
}

impl Client {
    fn start() -> Self {
        Self::configured(None)
    }

    fn configured(policy: Option<&Path>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hopterm-mcp"));
        command.env_remove("HOPTERM_MCP_CONFIG");
        if let Some(path) = policy {
            command.env("HOPTERM_MCP_CONFIG", path);
        }
        let mut child = command
            .env_remove("SSH_AUTH_SOCK")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            child,
            lines,
            id: 0,
        }
    }

    async fn send(&mut self, message: Value) {
        let bytes = format!("{message}\n");
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(bytes.as_bytes())
            .await
            .unwrap();
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))
            .await;
        let line = timeout(LIMIT, self.lines.next_line())
            .await
            .expect("response timeout")
            .unwrap()
            .expect("unexpected EOF on stdout");
        assert!(!line.contains("marker-private"), "private data in response");
        let reply: Value = serde_json::from_str(&line).expect("stdout must contain JSON-RPC only");
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], self.id);
        reply
    }

    async fn initialize(&mut self, version: &str) {
        let response = self
            .call(
                "initialize",
                json!({
                    "protocolVersion":version,"capabilities":{},
                    "clientInfo":{"name":"hopterm-smoke","version":"1"}
                }),
            )
            .await;
        let result = &response["result"];
        assert_eq!(result["protocolVersion"], version);
        assert_eq!(result["serverInfo"]["name"], "hopterm-mcp");
        assert!(result["capabilities"]["tools"].is_object());
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
    }

    async fn finish(mut self) {
        drop(self.child.stdin.take());
        let output = timeout(LIMIT, self.child.wait_with_output())
            .await
            .expect("failed to stop on EOF")
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert_eq!(self.lines.next_line().await.unwrap(), None);
    }
}

fn check_tools(response: &Value) {
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    for (name, keys) in [
        ("hopterm_hosts", &[][..]),
        ("hopterm_health", &["alias"][..]),
        ("hopterm_service_status", &["alias", "service"][..]),
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .expect("missing tool");
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
        let schema = &tool["inputSchema"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["type"], "object");
        assert_eq!(
            schema["properties"].as_object().map_or(0, |obj| obj.len()),
            keys.len()
        );
        for key in keys {
            assert_eq!(schema["properties"][key]["type"], "string");
            assert!(schema["required"].as_array().unwrap().contains(&json!(key)));
        }
    }
}

#[tokio::test]
async fn tool_contract_and_default_deny() {
    let mut client = Client::start();
    client.initialize("2025-11-25").await;
    check_tools(&client.call("tools/list", json!({})).await);
    for (tool, args) in [
        ("hopterm_hosts", json!({"password":"marker-private"})),
        ("hopterm_health", json!({})),
        (
            "hopterm_health",
            json!({"alias":"missing", "command":"marker-private"}),
        ),
        ("hopterm_service_status", json!({"alias":"missing"})),
        (
            "hopterm_service_status",
            json!({"alias":"missing", "service":123}),
        ),
        (
            "hopterm_service_status",
            json!({"alias":"missing", "service":"demo.service", "token":"marker-private"}),
        ),
        ("marker-private", json!({})),
    ] {
        let reply = client
            .call("tools/call", json!({"name":tool,"arguments":args}))
            .await;
        assert_eq!(reply["error"]["code"], -32602);
    }
    for input in [
        json!({"name":"hopterm_health","arguments":{"alias":"marker-private"}}),
        json!({"name":"hopterm_service_status","arguments":{"alias":"marker-private","service":"demo.service"}}),
    ] {
        let reply = client.call("tools/call", input).await;
        assert_eq!(reply["result"]["isError"], true);
    }
    let hosts = client
        .call("tools/call", json!({"name":"hopterm_hosts"}))
        .await;
    assert_eq!(hosts["result"]["structuredContent"], json!({"hosts":[]}));
    assert_eq!(hosts["result"]["isError"], false);
    client.finish().await;
}

#[tokio::test]
async fn handshake_and_per_request_metadata() {
    for version in ["2024-11-05", "2025-03-26", "2025-06-18"] {
        let mut client = Client::start();
        client.initialize(version).await;
        check_tools(&client.call("tools/list", json!({})).await);
        client.finish().await;
    }

    let mut client = Client::start();
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion":"2026-07-28",
        "io.modelcontextprotocol/clientInfo":{"name":"hopterm-smoke","version":"1"},
        "io.modelcontextprotocol/clientCapabilities":{}
    });
    check_tools(&client.call("tools/list", json!({"_meta":meta})).await);
    let hosts = client
        .call(
            "tools/call",
            json!({"_meta":meta,"name":"hopterm_hosts","arguments":{}}),
        )
        .await;
    assert_eq!(hosts["result"]["structuredContent"], json!({"hosts":[]}));
    client.finish().await;
}

#[cfg(feature = "local-approval")]
#[tokio::test]
async fn restart_is_discoverable_only_by_policy_and_never_accepts_an_mcp_approval() {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("approval-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    let ssh = fixture
        .0
        .join(format!("ssh{}", std::env::consts::EXE_SUFFIX));
    let policy = fixture.0.join("policy.json");
    let key = fixture.0.join("marker-private.pub");
    fs::write(&ssh, "inert stand-in").unwrap();
    fs::write(&key, "ssh-ed25519 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").unwrap();
    let config = json!({"ssh":ssh,"hosts":[{
        "alias":"lab","host":"marker-private.invalid","user":"worker",
        "port":22,"identity":key,"services":["status.service"],
        "restart_user_services":["worker.service"]
    }]});
    fs::write(&policy, config.to_string()).unwrap();
    #[cfg(unix)]
    for path in [&policy, &key] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut client = Client::configured(Some(&policy));
    client.initialize("2025-11-25").await;
    let name = "hopterm_restart_user_service";
    let list = client.call("tools/list", json!({})).await;
    let tool = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap();
    assert_eq!(tool["annotations"]["readOnlyHint"], false);
    assert_eq!(tool["annotations"]["destructiveHint"], true);
    assert_eq!(tool["annotations"]["idempotentHint"], false);
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    let hosts = client
        .call("tools/call", json!({"name":"hopterm_hosts"}))
        .await;
    assert_eq!(
        hosts["result"]["structuredContent"]["hosts"][0]["restart_user_services"],
        json!(["worker.service"])
    );
    for field in ["approved", "nonce", "command"] {
        let mut args = json!({"alias":"lab","service":"worker.service"});
        args[field] = json!("marker-private");
        let reply = client
            .call("tools/call", json!({"name":name, "arguments":args}))
            .await;
        assert_eq!(reply["error"]["code"], -32602);
    }
    for unit in ["status.service", "worker.service;id", "*.service"] {
        let reply = client
            .call(
                "tools/call",
                json!({"name":name,"arguments":{"alias":"lab","service":unit}}),
            )
            .await;
        assert_eq!(reply["result"]["isError"], true);
    }
    client.finish().await;
}

// Build a tiny, native stand-in so the same test exercises Windows, macOS and
// Linux process spawning. Only the absolute path in the test policy is used.
const STUB: &str = r#"
fn main() {
    use std::io::Write;
    let log = std::env::current_exe().unwrap().with_file_name("calls");
    let mut calls = std::fs::OpenOptions::new().append(true).create(true).open(log).unwrap();
    writeln!(calls, "probe").unwrap();
    eprintln!("marker-private-stderr");
    match std::env::args().last().unwrap().as_str() {
        "cat /proc/uptime /proc/loadavg /proc/meminfo && LC_ALL=C df -Pk /" => {
            println!("123.00 100.12\n0.60 1.25 1.10 2/500 103");
            println!("MemTotal: 1024 kB\nMemAvailable: 768 kB\nPrivate: marker-private-raw");
            println!("/dev/root 8 3 5 38% /");
        }
        "systemctl show --property=ActiveState --value -- demo.service" => println!("active"),
        _ => std::process::exit(1),
    }
}
"#;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn configured_tools_return_only_approved_fields() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("marker-private-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    let ssh = fixture
        .0
        .join(format!("ssh{}", std::env::consts::EXE_SUFFIX));
    let source = fixture.0.join("stub.rs");
    fs::write(&source, STUB).unwrap();
    let built = std::process::Command::new("rustc")
        .arg(source)
        .arg("-o")
        .arg(&ssh)
        .status()
        .unwrap();
    assert!(built.success());
    let key = fixture.0.join("marker-private.pub");
    let policy = fixture.0.join("policy.json");
    let config = json!({"ssh":ssh,"hosts":[{
        "alias":"demo","host":"marker-private.invalid","user":"marker-private",
        "port":2222,"identity":key,"health":true,"services":["demo.service"]
    }]});
    fs::write(
        &key,
        "ssh-ed25519 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA marker-private",
    )
    .unwrap();
    fs::write(&policy, config.to_string()).unwrap();
    #[cfg(unix)]
    for path in [&policy, &key] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut client = Client::configured(Some(&policy));
    client.initialize("2025-11-25").await;
    for (name, arguments, expected) in [
        (
            "hopterm_hosts",
            json!({}),
            json!({"hosts":[{"alias":"demo","health":true,"services":["demo.service"]}]}),
        ),
        (
            "hopterm_health",
            json!({"alias":"demo"}),
            json!({
                "alias":"demo","uptime_seconds":123.0,"load_average":[0.6,1.25,1.1],
                "memory_total_kib":1024,"memory_used_kib":256,"root_used_percent":38
            }),
        ),
        (
            "hopterm_service_status",
            json!({"alias":"demo","service":"demo.service"}),
            json!({"alias":"demo","service":"demo.service","active_state":"active"}),
        ),
    ] {
        let reply = client
            .call("tools/call", json!({"name":name,"arguments":arguments}))
            .await;
        let result = &reply["result"];
        assert_eq!(result["isError"], false, "{name}");
        assert_eq!(result["structuredContent"], expected);
        assert_eq!(
            result["content"],
            json!([{"type":"text","text":expected.to_string()}])
        );
    }
    let denied = client.call("tools/call", json!({
        "name":"hopterm_service_status","arguments":{"alias":"demo","service":"other.service"}
    })).await;
    assert_eq!(denied["result"]["isError"], true);
    client.finish().await;
    let log = fs::read_to_string(fixture.0.join("calls")).unwrap();
    assert_eq!(
        log.lines().count(),
        2,
        "only authorized probes may spawn a child"
    );
}
