# Rust desktop architecture

**Proposed first build** · One native desktop process on Windows, macOS and Linux. A local shell must open offline. A remote session owns its connection, file transfers and optional resource collector. The [backup server](backup.md) is a separate, optional deployment.

The [resource calculations](../crates/hopterm-resources), [transfer planner](../crates/hopterm-transfers) and [optional vault](../crates/hopterm-vault) build independently. The standalone [MCP server](mcp.md) uses its own policy and OpenSSH process. It has no dependency on the vault. Add a Rust desktop application crate alongside them and start with the modules below. Lock tested dependency versions in `Cargo.lock` and review transitive licenses, advisories and enabled features before each release. The proposed desktop stack still needs a working prototype.

## Where custom UI pays off

Keep the desktop entirely in Rust. The [offline preview](../design/index.html) is a design reference only. Build HopTerm’s own terminal grid, focus routing, split layout, server file explorer and small metric plots. Isolate platform windowing, accessibility, IME, file clipboard and drag operations behind narrow interfaces.

Start in **Dark**. A visible control switches to **Light** with one click and back again. Offer additional themes in Settings and remember the selection. Use named colors for terminal text, selection, focus, file drop targets, warnings and resource plots. Repaint the visible workspace on a theme change while preserving terminal contents, focus, paths and active jobs.

Before committing to iced, run the [desktop transfer tests](transfers.md). If the toolkit cannot identify the drop target, read native file lists or fulfill file promises, prototype a thin platform adapter. If it blocks input correctness or misses the latency budget, evaluate a custom window and rendering layer using [winit](https://github.com/rust-windowing/winit) and [wgpu](https://github.com/gfx-rs/wgpu). Compare using the same fixtures and hardware. Keep the SSH, terminal parser and cryptographic implementations independent of this choice.

## What owns each part

| Module | Responsibility | First choice |
| --- | --- | --- |
| Desktop | Main thread, windows, tabs, splits, focus, actions and a custom terminal widget | [iced](https://github.com/iced-rs/iced) with [advanced widgets, wgpu and tiny-skia](https://docs.rs/crate/iced/latest/features). Keep a software rendering path for machines without a suitable GPU. |
| Terminal | One parser and grid per pane, bounded scrollback, selection, input encoding and rendering snapshots | [alacritty_terminal](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/) and its re-exported VTE parser. HopTerm owns the widget and keyboard mapping. |
| Local | Shell discovery, child process, PTY I/O, resize, termination and reaping | [portable-pty](https://docs.rs/portable-pty/latest/portable_pty/). Isolate blocking reads and writes from the UI and async executor. |
| Remote | Connection lifecycle, host verification, user authentication and channel allocation | One [Tokio](https://docs.rs/tokio/latest/tokio/) runtime for network work and one [russh client handle](https://docs.rs/russh/latest/russh/client/struct.Handle.html) per live connection. |
| Files and resources | Independent channel lifetimes, transfer progress and focused-host measurements | [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/) for files and a separate [collector](resources.md) for Linux targets. |
| Profiles | Hosts, folders, preferences, trust records, migrations and opaque credential IDs | One database worker owns the [rusqlite connection](https://docs.rs/rusqlite/latest/rusqlite/struct.Connection.html). A separate secret-store worker handles OS prompts. |

## File gestures and focus

**Files** opens a single explorer beside the terminal. Show the verified SSH account, host and editable remote path. Leave local browsing to the OS file manager and native pickers. A local shell has no remote explorer.

- **Upload.** Accept files and folders dragged from the OS onto a named directory or the displayed path. With the file list focused, Ctrl+V on Windows or Linux and Cmd+V on macOS request the OS clipboard’s file list. Use the displayed server folder for paste. Never interpret clipboard text as a file request or inject dropped paths into the shell. Preserve normal text input in the path editor and terminal.
- **Download.** Drag selected server items out to the desktop or an OS folder. Bind the item and verified connection when the gesture begins. If focus or host changes before acceptance, cancel the gesture. Keep accepted jobs bound to their original endpoints.
- **Fallback.** Always provide keyboard-accessible **Upload files…**, **Upload folder…** and **Download to…** actions backed by system dialogs. Test incoming drag, file paste and outgoing drag independently for both files and folders in Explorer, Finder, GNOME Files and Dolphin. Record X11 and Wayland results separately. Document unsupported gestures per target.

### Follow the terminal directory

Enable **Follow terminal** by default from the first SSH milestone. Each terminal session owns its follow setting, displayed folder and latest valid shell directory. Keep these separate even for two shells connected to the same host. Switching focus restores the matching explorer state.

1. Accept a directory hint such as a [shell-emitted OSC 7 file URL](https://wezterm.org/shell-integration.html#osc-7-escape-sequence-to-set-the-working-directory) from the matching terminal stream. Handle split sequences and cap their length. Treat output as untrusted. Reject a different host, stale connection, malformed encoding, control characters and non-absolute paths. Never change the SSH destination or open a local URL in response.
2. Check the path against the same session’s SFTP namespace. Apply only the newest successful listing while following. Until the first valid signal, show the SFTP home and **Waiting for terminal path**. If a signal is missing or unusable, keep the last folder visible with an explicit status. Never infer the directory from prompt text or inject `pwd` or `cd`.
3. Manual navigation pauses following for this session. Keep tracking valid hints in the background. Turning **Follow terminal** back on jumps to the latest safe path. Discard late listings after manual navigation or reconnect. A changing directory cannot redirect a pending paste, drop or accepted transfer. Require a new gesture if the displayed destination changes before acceptance.

## From a keystroke to a frame

1. **Route input.** Handle explicit app shortcuts first and leave ordinary shell combinations such as Ctrl+C intact. Track terminal cursor, mouse, keypad and paste modes. Render [IME preedit](https://docs.rs/iced/latest/iced/advanced/input_method/enum.Event.html) at the cursor and send committed text exactly once. Review multiline or control-bearing pastes before sending. Never synthesize a trailing Enter.
2. **Move bytes.** Treat PTY and SSH as ordered byte streams with resize and close operations. Use [bounded queues](https://docs.rs/tokio/latest/tokio/sync/) with maximum chunk sizes. Slow producers when full. Coalesce redraws and progress updates while preserving terminal bytes. Reserve a separate control path so cancellation still works during floods.
3. **Parse continuously.** Feed raw chunks to the pane's single parser owner, including across split UTF-8 and escape sequences. Route [terminal replies](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/event/enum.Event.html) back to that pane. Deny escape-driven clipboard reads and writes initially. Treat remote titles and links as untrusted text. Keep verified host identity in app-controlled UI.
4. **Paint on demand.** Cache visible rows and update them from [grid damage](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/term/struct.Term.html#method.damage). Track selection, cursor and composition separately. On resize or missed frame revisions, repaint the full viewport. Hidden panes continue parsing without drawing. Start with 10,000 scrollback lines and a memory budget per pane, then measure.

## From a saved host to a working session

Give each attempt a fresh connection ID. Accept events only for the matching pane and connection. On disconnect, cancel pending prompts and gestures, pause active transfers, stop sampling, close channels and discard late results. Recheck identity and partial files before resuming a job. Never replay buffered keystrokes into a new connection.

- **Verify before login.** Implement [server-key verification](https://docs.rs/russh/latest/russh/client/trait.Handler.html#method.check_server_key) against a local host and port record. Show the algorithm and SHA-256 fingerprint on first contact for [independent verification](https://www.rfc-editor.org/rfc/rfc4251.html#section-4.1). Require explicit acceptance. Block changed keys and handle rotation separately. Do not restore trust from imported profiles.
- **Authenticate deliberately.** Offer the selected agent identity, key file or password, plus keyboard-interactive prompts. Keep challenges out of storage and agent forwarding off. A failed method must never cause an automatic retry with unrelated saved credentials.
- **Open the shell first.** Request a PTY and shell on one [SSH channel](https://docs.rs/russh/latest/russh/struct.Channel.html). Request the SFTP subsystem on another when Files opens. Run approved monitoring on a third. Respect [per-channel request rules](https://www.rfc-editor.org/rfc/rfc4254.html#section-6.5). If the server restricts channels, release monitoring first and keep the shell alive. Show the unavailable feature explicitly.
- **Protect existing files.** Stage transfers to unique temporary names, confine downloads to the chosen destination and refuse path traversal. Confirm replacements. Check [rename support](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html) before promising atomic replacement. Preserve the old file if a safe replacement is unavailable.

## Local secrets and recovery

Recommend a **master password** when the user wants to save SSH passwords. It is optional. Keep the following three choices distinct. Never silently switch modes or retain duplicate credentials when changing stores.

| Choice | Behavior |
| --- | --- |
| Ask every time | Persist no password. A saved profile can still remember the server and username. |
| Operating system | Use [keyring-core](https://docs.rs/keyring-core/latest/keyring_core/) with [Windows Credential Manager](https://docs.rs/windows-native-keyring-store/latest/windows_native_keyring_store/), [macOS Keychain](https://docs.rs/apple-native-keyring-store/latest/apple_native_keyring_store/) or [Linux Secret Service](https://docs.rs/zbus-secret-service-keyring-store/latest/zbus_secret_service_keyring_store/). An unavailable store blocks retrieval and saving. Offer a one-time prompt. |
| Master password · recommended | Store only the [vault](../crates/hopterm-vault) header and authenticated ciphertext. Require the master password to unlock the vault. An OS login, mode change or password reset cannot unlock it. |

The Rust vault implements [Argon2id using the second RFC 9106 profile](https://www.rfc-editor.org/rfc/rfc9106.html#section-4) to wrap a random 256-bit key with [XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/latest/chacha20poly1305/). The 108-byte v1 header fixes all KDF parameters. A new passphrase rewraps the same key with a fresh salt and nonce. Require the old passphrase and atomically replace the stored header. Earlier copies of the header remain usable with the earlier password.

Each sealed SSH password is bound to the vault, record, canonical host, port, username and verified host-key fingerprint. Verify the host before requesting a password. A changed binding must fail authentication. A dedicated worker should serialize costly unlock attempts, process periodic idle checks, and signal screen lock and suspend immediately. Invalidate pending unlock results on those transitions. The library wipes the key on lock and checks a five-minute inactivity limit on access. The worker, OS hooks, storage and UI remain integration work.

Restrict local database access to the current user. Host metadata remains sensitive even without passwords. Pause a backup when a selected password is locked. If a master password is lost, only an independently encrypted backup can recover the credentials it already contains. Restore them into a new store. No operation bypasses the original vault.

Use [redacted diagnostics](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude) limited to operation names, durations and error categories. Exclude terminal content, credentials, full paths and connection strings. [Backups](backup.md) export allowlisted records and explicitly selected passwords through a separate encrypted format. The desktop never uploads its live SQLite file.

## First week decision gates

These are proposed tests, with no measured results yet. Use release builds, fixed fixtures and recorded hardware, OS, display scale and renderer. Run on all three desktop systems and exercise both Wayland and X11 on Linux.

| Day | Evidence required | If it fails |
| --- | --- | --- |
| 1 | Open, resize and exit a local shell on each OS. Repeat 20 times and check for orphan processes. Test GPU and forced software rendering. | Isolate PTY or renderer issues before adding tabs. Keep rendering backend-neutral. |
| 2 | Replay the same byte stream in random chunks. Compare final grids and exercise Vim, tmux, full-width glyphs, IME, paste and mouse selection. Switch between Dark and Light mid-session. | Fix input translation or cell layout before visual polish. If iced blocks required input, evaluate a dedicated window and rendering layer. |
| 3 | Connect to a disposable SSH server with key, agent and interactive login. Reject a changed host key before requesting credentials. Test unavailable credential stores. | Keep unsupported authentication methods disabled and document gaps. Never relax verification. |
| 4 | Run the file gesture tests above. Verify independent directory following in two shells on one server. Type during a large SFTP transfer with [resources](resources.md) enabled. Repeat with one allowed session channel, a slow link and a disconnect. | Check keyboard fallbacks, bound transfer concurrency, release the collector and retest. No second login without consent. |
| 5 | Measure local echo latency, startup, idle CPU and memory with one and eight panes. Target p95 under 33 ms from key event to first frame containing the echo on a 60 Hz GPU test machine. Measure software separately. | Profile parsing, text layout and paint individually. Record hardware-specific failures before committing to the renderer. |

After these gates, finish the [first workspace workflows](mobaxterm.md). Validate [restore on a clean device](backup.md) before shipping password backup. Keep additional protocols, desktop sharing and bundled utilities off the critical path.
