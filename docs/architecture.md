# Rust desktop architecture

The [desktop application](../crates/hopterm) is a native Rust process on Windows, macOS and Linux. A local shell opens offline. Each SSH tab owns a connection, a terminal grid, its remote file view and its latest measurements. The [MCP executable](mcp.md) and [backup service](backup.md) run separately and neither is needed to open a shell. The [browser study](../design/index.html) has no role in the desktop runtime.

## What owns each part

| Component | Boundary |
| --- | --- |
| [Desktop](../crates/hopterm/src) | [eframe and egui](https://docs.rs/eframe/0.33.3/eframe/) with Glow and, on Windows, a Direct3D 12 renderer. Owns tabs, split focus, theme, profile editing and the visible file and resource panels. |
| [Controls](../crates/hopterm-ui) | The desktop, terminal and approval windows share egui buttons and vector icons. Focus, hover and press change the paint without moving the hit area. |
| [Terminal](../crates/hopterm-terminal) | One [Alacritty terminal grid](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/) per pane, a custom egui renderer, keyboard and IME handling, mouse selection, clipboard review and 5,000 lines of scrollback. |
| [Local shell](../crates/hopterm-terminal/src/pty.rs) | [portable-pty](https://docs.rs/portable-pty/latest/portable_pty/) launches a real child shell, connects its byte streams and handles resize and termination. |
| [SSH](../crates/hopterm-ssh/src/connection.rs) | A worker with a [Tokio](https://docs.rs/tokio/latest/tokio/) runtime and a [russh client](https://docs.rs/russh/latest/russh/client/struct.Handle.html) per connection. The GUI exchanges commands and typed events with the worker. |
| [Files](transfers.md) | [hopterm-transfers](../crates/hopterm-transfers) binds pending uploads to the visible destination. [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/) handles SFTP v3 on a dedicated channel. |
| [Live resources](resources.md) | A fixed read-only program on a separate SSH channel queries Linux counters. [hopterm-resources](../crates/hopterm-resources) calculates rates using server uptime. |
| [Workspace](../crates/hopterm/src/model.rs) | An exclusive file lock and a JSON document hold settings, host profiles, trust records and references to protected credentials. The app writes a temporary sibling, syncs it, then replaces the previous file. |
| [Local secrets](security.md) | [hopterm-vault](../crates/hopterm-vault) protects passwords with a master password. An explicit alternative uses the [OS keyring](https://docs.rs/keyring/3.6.3/keyring/). |
| [Database sync and backups](backup.md) | The [desktop sync worker](../crates/hopterm/src/sync.rs) uses [direct database connections](../crates/hopterm-backup/src/server/direct.rs) to PostgreSQL, MySQL or MongoDB. It verifies the last revision before appending an encrypted snapshot. The optional manual service uses a separate token and database. |
| [VPN preview](vpn.md) | The [desktop](../crates/hopterm/src/vpn.rs) uses a verified SSH connection for [gateway setup](vpn.md#install-through-an-open-ssh-tab) and public key pairing. The SSH worker runs fixed programs on separate channels and keeps sudo prompts out of the terminal. A separate [privileged helper](../crates/hopterm-vpn) owns the network session and Rosenpass key rotation. Windows isolates [WireGuardNT](../crates/hopterm-wireguard) and [Windows Filtering Platform](../crates/hopterm-wfp) integration in dedicated crates. |

## Windows rendering

A Remote Desktop session starts with GDI drawing: egui is rasterized on the CPU, compared with the previous frame in tiles, and only changed tiles are copied to the window. Direct3D 12, Microsoft WARP and OpenGL remain fallbacks. A local session tries OpenGL first, then Direct3D 12 and WARP. [Force software rendering](compatibility.md#windows-server-and-remote-desktop) to test this path independently. Windows initialization errors use a native dialog so the message is visible before egui can draw.

## Opening a local directory

On Windows, setup and Settings use the same per-user Explorer registration code. Four static verbs launch the executable directly. The desktop gets a known-folder lookup. Other entries pass one quoted path. HopTerm starts the shell with the working directory set on the child process. No folder name is interpolated into shell input.

If the workspace lock is held, the launcher sends only the absolute directory to the owner. The `launch-v1` directory under the local configuration folder holds short-lived requests. A UUID, atomic claim, live file lock and three-second deadline keep abandoned launches from opening tabs after a restart. The listener wakes the UI for pending requests. The window validates the path again and acknowledges opening the local tab. Open dialogs block delivery. This mechanism carries no commands, SSH profiles or credentials.

## From a keystroke to a frame

The focused terminal translates keyboard input and committed IME text into bytes. A resize changes the grid and signals the owning PTY or SSH channel. A pasted tab or line break triggers review. The [input layer](../crates/hopterm-terminal/src/input.rs) rejects oversized text, unsafe control sequences and direction overrides. OSC 52 clipboard writes require per-tab opt-in and review. Reads are disabled. See [Terminal tools](terminal.md).

The [tab](../crates/hopterm/src/session.rs) drains events into its own parser. UTF-8 and escape sequences may span chunks. The terminal sends [protocol replies](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/event/enum.Event.html) back to the originating session. The [renderer](../crates/hopterm-terminal/src/paint.rs) draws visible cells, the cursor, selection and text composition. A split changes the displayed panes and input focus without combining streams. Each SSH worker [wakes the UI](../crates/hopterm-ssh/src/lib.rs) after successfully queueing an event. Registration also catches up with messages that arrived before the first paint.

The [command palette](../crates/hopterm/src/actions.rs) searches available menu commands, open tabs and saved hosts. [Find in terminal](../crates/hopterm-terminal/src/search.rs) searches literal text in a single grid and its scrollback, including wrapped lines. Search input stays in the app. Enter selects older matches, Shift+Enter selects newer matches and Escape returns focus to the shell.

## From a saved host to a working session

1. **Verify the host.** The [key verifier](https://docs.rs/russh/latest/russh/client/trait.Handler.html#method.check_server_key) checks the SHA-256 fingerprint for the server and port. Compare the first-use fingerprint [independently](https://www.rfc-editor.org/rfc/rfc4251.html#section-4.1). A changed known key stops the handshake. Existing local trust survives a profile import.
2. **Authenticate.** HopTerm first verifies the server key. The selected method uses a password, a key file with an optional passphrase, an OpenSSH agent identity or keyboard-interactive prompts. Each prompt owns a one-use response channel. [Jump sessions](security.md#ssh-sign-in-and-jump-hosts) open an independent SSH handshake through an existing trusted connection.
3. **Open the terminal.** Request an `xterm-256color` PTY. Use a shell request for the server's normal shell or a fixed exec request for optional Bash integration. No keystrokes collected during authentication are replayed.
4. **Add optional channels.** Files and monitoring share the transport with the shell. Each uses an independent [SSH channel](https://docs.rs/russh/latest/russh/struct.Channel.html) in accordance with [RFC 4254](https://www.rfc-editor.org/rfc/rfc4254.html#section-6.5). Restricted servers may refuse extra channels. A denied SFTP or monitoring request should leave the shell usable.
5. **Disconnect.** The tab invalidates pending uploads, stops sampling and marks unfinished transfers as interrupted. A new connection must verify the server again. There is no automatic file resume or keystroke replay.

### Follow the terminal directory

Each SSH tab starts with **Follow terminal** enabled. The optional [Bash setup](../crates/hopterm-ssh/src/bash.txt) starts an interactive Bash with a temporary initialization stream, sources the user's readable `~/.bashrc` and adds a prompt hook. It does not write startup files. Disable this integration when you want the account's ordinary login shell or the server disallows exec requests.

[OSC 7](https://wezterm.org/shell-integration.html#osc-7-escape-sequence-to-set-the-working-directory) reports a directory. The [parser](../crates/hopterm-terminal/src/osc.rs) bounds the sequence, decodes an absolute UTF-8 path once and rejects malformed escapes, controls and traversal components. A named host must match the profile. A hostless report belongs only to that terminal stream. The tab resolves and lists the folder through its own SFTP channel. It never injects `pwd` or `cd` into the shell.

Any program with terminal output can emit a directory hint. It can redirect the file **view** within the connected account. It cannot switch SSH connections. Check the folder shown in Files before dropping files. Manual navigation pins the displayed directory while the tab continues tracking shell hints. Turning follow back on requests the latest path. See the [transfer checks](transfers.md#smoke-tests-and-release-criteria) for pending gestures and queued jobs.

## Local secrets and recovery

The default is to save no password. We strongly recommend the optional master password for saved credentials. A sealed record is bound to its vault, ID, host, port, username and host-key fingerprint. Unlocking the OS store cannot decrypt a vault record. A profile in the OS store uses an entry keyed by the credential ID, fingerprint, endpoint and user. A failed lookup requires user action.

Hostnames, local key paths and trust decisions remain readable on disk. Keep the workspace private to the user. [Encrypted backups](backup.md) copy only portable data and explicitly selected passwords. Independent recovery cannot unlock the original vault.

The manual backup worker can write an encrypted file, use an existing loopback forward or request a [dedicated channel](../crates/hopterm-ssh/src/backup.rs) on the approved SSH tab. Approval covers one operation on that live session and requires a matching trusted fingerprint. Only the server’s `127.0.0.1:8741` is reachable through this channel. Upload and verified readback use separate requests on the same SSH connection. The worker never starts a listener or retries on another route. Limit [diagnostics](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude) to operation names, durations and error categories.

## Desktop acceptance tests

Repeat on Windows, both Mac architectures and Linux under Wayland and X11. Record the build, hardware, OS, display scale and renderer.

- Open, resize and exit a local shell twenty times. Check for orphan processes. Exercise Vim, tmux, full-width glyphs, IME, selection, paste and live theme changes.
- Check first use, changed keys, failed authentication and unavailable credential stores on disposable accounts. Confirm that neither an unlock nor a profile import overrides host verification.
- Follow two shells on one server independently. Type during a large SFTP transfer with monitoring enabled. Repeat on a slow connection and with a one-channel limit.
- Measure startup, idle CPU, memory and p95 local echo latency with one and eight tabs. Track the [performance targets](roadmap.md#performance-targets) and report software rendering separately.
- Test recovery on a clean device before relying on password backups. Review dependencies, licenses and enabled features in the committed lockfile before [publishing](releases.md).

The [feature inventory](mobaxterm.md) covers longer-term options. Earlier design candidates included [Iced](https://github.com/iced-rs/iced) with [advanced widgets](https://docs.rs/crate/iced/latest/features), its [IME interface](https://docs.rs/iced/latest/iced/advanced/input_method/enum.Event.html), and a custom [winit](https://github.com/rust-windowing/winit) and [wgpu](https://github.com/gfx-rs/wgpu) renderer. The same egui interface runs on each renderer.
