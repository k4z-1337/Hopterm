# Give an agent read-only access to a server

HopTerm MCP runs locally and starts a short SSH process for an approved measurement. The agent calls tools by alias. No HopTerm password, private key, arbitrary command, remote MCP listener or cloud account is required. **Without a configuration the host list is empty.** The server is a separate Rust executable. It works independently of the desktop app and its credential stores.

## Try it without a server

Build from the repository root with stable Rust.

```sh
cargo test --locked -p hopterm-mcp
cargo build --release --locked -p hopterm-mcp
```

Add the resulting `target/release/hopterm-mcp` executable to your MCP client as a local **stdio** server. On Windows use `hopterm-mcp.exe`. Start with no arguments and no environment setting. Ask the agent to call `hopterm_hosts`. Expect `{"hosts":[]}`.

## Approve one host

1. Use a dedicated, non-root Linux account with read-only access to the intended metrics. Have the administrator restrict that SSH key to the approved probes on the **server** as well. Use an isolated SSH agent containing only this monitoring identity. Verify the host key independently and put the verified entry in the broker account’s default OpenSSH known-hosts file. Nonstandard ports need their own entries.
2. Save the example below as `policy.json` outside the checkout. Replace all paths, the host and the account. The `identity` must point to the matching **public** key. The private half stays with the operator’s SSH agent. Use absolute, local, trusted paths. The policy and the public key must be regular files. Keep the policy, executable and parent directories outside any agent-writable workspace.
3. Reference the policy through the `HOPTERM_MCP_CONFIG` environment variable in the local MCP client. Restart the server. Check that only the intended alias and service appear. Test both an allowed request and a denied one before enabling automation.

```json
{
  "ssh": "/usr/bin/ssh",
  "hosts": [
    {
      "alias": "staging",
      "host": "staging.example.org",
      "user": "monitor",
      "port": 22,
      "identity": "/home/operator/.ssh/monitor.pub",
      "health": true,
      "services": ["nginx.service"]
    }
  ]
}
```

On Linux and macOS use `chmod 600 /absolute/path/to/policy.json` and prevent other users from writing the public key. On Windows, restrict access to the operator account with file permissions. Windows paths in JSON can use forward slashes, such as `C:/Windows/System32/OpenSSH/ssh.exe` and `C:/Users/operator/.ssh/monitor.pub`. The public key selector must contain one OpenSSH public key. Passwords and unknown fields are rejected. Use separate policies for different agents.

For clients that accept an `mcpServers` object, adapt these paths. Other clients expose the same command and environment through settings.

```json
{
  "mcpServers": {
    "hopterm": {
      "command": "/absolute/path/to/hopterm-mcp",
      "env": {
        "HOPTERM_MCP_CONFIG": "/absolute/path/to/policy.json"
      }
    }
  }
}
```

## Instructions for the agent

> Use HopTerm to check staging. List the permitted hosts first. Report load, memory and disk usage, then check nginx.service if it is allowed. If access is denied or unavailable, report the gap. Do not ask me for passwords or private keys.

| Tool | Arguments | Result |
| --- | --- | --- |
| `hopterm_hosts` | `{}` | Approved aliases, health permission and service names |
| `hopterm_health` | `{"alias":"staging"}` | Uptime in seconds, [1, 5 and 15 minute load averages](https://man7.org/linux/man-pages/man5/proc_loadavg.5.html), memory in KiB and root filesystem percentage |
| `hopterm_service_status` | `{"alias":"staging","service":"nginx.service"}` | The named [systemd unit’s active state](https://www.freedesktop.org/software/systemd/man/latest/systemctl.html), which alone does not prove application health |

Set `health` to false or omit it to deny metrics. Omit `services` to deny every service. Names must match exactly. No tool can restart a service, access a file, send shell input, explore additional servers or unlock the [vault](security.md).

## Trust and operational limits

- **Isolate the broker.** This allowlist limits MCP calls only. An agent with independent shell access, permission to replace the server or policy, or access to the same SSH agent socket could act outside it. Use a trusted local launcher, restricted process account and server-side permissions. Grant the AI client only the tools it needs. Keep the operator’s general-purpose SSH agent out of reach.
- **Remote authentication.** The broker uses [OpenSSH](https://man.openbsd.org/ssh_config) with strict host verification, one public key selector and no forwarding, interactive login, custom SSH configuration or trust updates. A missing host key or unavailable identity fails closed. Health needs readable Linux kernel files and `df`. Service checks need systemd.
- **Output.** Only allowlisted values leave the broker. The [Rust MCP SDK](https://docs.rs/rmcp/) carries JSON over stdio. Requests are bounded to 64 KiB per line. Up to four probes run concurrently per process, with 12 seconds and 16 KiB of stdout per probe. The broker withholds raw output, stderr and key paths. The MCP client may log the selected aliases and returned measures.
- **Revocation.** Stop the broker, remove access from the policy and restart. For immediate credential revocation, also withdraw the dedicated key on the SSH server and from its SSH agent. A policy edit alone does not reload an existing process.
- **Validation.** [Protocol tests](../crates/hopterm-mcp/tests/stdio.rs) exercise real subprocesses with an empty list and an isolated SSH stand-in. The stand-in checks response filtering and denied operations. Review the actual account permissions and host identity before enabling a real connection.
