# Rust desktop architecture

**Proposed first build** · One native desktop process on Windows, macOS and Linux. A local shell must open offline. A remote session owns its connection, file transfers and optional resource collector. The [backup server](backup.md) is a separate, optional deployment.

The [resource calculation crate](../crates/hopterm-resources) already builds independently. Add a Rust desktop application crate alongside it and start with the modules below. Lock tested dependency versions in `Cargo.lock` and review transitive licenses, advisories and enabled features before each release. The proposed desktop stack still needs a working prototype.

## Where custom UI pays off

Keep the desktop entirely in Rust. The [offline preview](../design/index.html) is a design reference only. Build HopTerm’s own terminal grid, focus routing, split layout, file drop targets and small metric plots. Keep the platform window, accessibility, IME and drag integrations behind narrow interfaces. A transfer request carries an immutable source, destination, host generation and copy operation.

Before committing to iced, run the [desktop drop tests](transfers.md#prove-native-drag-and-drop-early). If the toolkit cannot expose the right drag target or integrate file promises, prototype a thin platform adapter. If it blocks input correctness or misses the latency budget, evaluate a custom window and rendering layer using [winit](https://github.com/rust-windowing/winit) and [wgpu](https://github.com/gfx-rs/wgpu). Compare using the same fixtures and hardware. Keep the SSH, terminal parser and cryptographic implementations independent of this choice.

## What owns each part

| Module | Responsibility | First choice |
| --- | --- | --- |
| Desktop | Main thread, windows, tabs, splits, focus, actions and a custom terminal widget | [iced](https://github.com/iced-rs/iced) with [advanced widgets, wgpu and tiny-skia](https://docs.rs/crate/iced/latest/features). Keep a software rendering path for machines without a suitable GPU. |
| Terminal | One parser and grid per pane, bounded scrollback, selection, input encoding and rendering snapshots | [alacritty_terminal](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/) and its re-exported VTE parser. HopTerm owns the widget and keyboard mapping. |
| Local | Shell discovery, child process, PTY I/O, resize, termination and reaping | [portable-pty](https://docs.rs/portable-pty/latest/portable_pty/). Isolate blocking reads and writes from the UI and async executor. |
| Remote | Connection lifecycle, host verification, user authentication and channel allocation | One [Tokio](https://docs.rs/tokio/latest/tokio/) runtime for network work and one [russh client handle](https://docs.rs/russh/latest/russh/client/struct.Handle.html) per live connection. |
| Files and resources | Independent channel lifetimes, transfer progress and focused-host measurements | [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/) for files and a separate [collector](resources.md) for Linux targets. |
| Profiles | Hosts, folders, preferences, trust records, migrations and opaque credential IDs | One database worker owns the [rusqlite connection](https://docs.rs/rusqlite/latest/rusqlite/struct.Connection.html). A separate secret-store worker handles OS prompts. |

## From a keystroke to a frame

1. **Route input.** Handle explicit app shortcuts first and leave ordinary shell combinations such as Ctrl+C intact. Track terminal cursor, mouse, keypad and paste modes. Render [IME preedit](https://docs.rs/iced/latest/iced/advanced/input_method/enum.Event.html) at the cursor and send committed text exactly once. Review multiline or control-bearing pastes before sending. Never synthesize a trailing Enter.
2. **Move bytes.** Treat PTY and SSH as ordered byte streams with resize and close operations. Use [bounded queues](https://docs.rs/tokio/latest/tokio/sync/) with maximum chunk sizes. Slow producers when full. Coalesce redraws and progress updates while preserving terminal bytes. Reserve a separate control path so cancellation still works during floods.
3. **Parse continuously.** Feed raw chunks to the pane's single parser owner, including across split UTF-8 and escape sequences. Route [terminal replies](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/event/enum.Event.html) back to that pane. Deny escape-driven clipboard reads and writes initially. Treat remote titles and links as untrusted text. Keep verified host identity in app-controlled UI.
4. **Paint on demand.** Cache visible rows and update them from [grid damage](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/term/struct.Term.html#method.damage). Track selection, cursor and composition separately. On resize or missed frame revisions, repaint the full viewport. Hidden panes continue parsing without drawing. Start with 10,000 scrollback lines and a memory budget per pane, then measure.

## From a saved host to a working session

Give each attempt a fresh connection ID. Accept events only for the current pane and connection. On close or reconnect, cancel pending prompts and transfers, stop sampling, close channels and discard late results. Never replay buffered keystrokes into a new connection.

- **Verify before login.** Implement [server-key verification](https://docs.rs/russh/latest/russh/client/trait.Handler.html#method.check_server_key) against a local host and port record. Show the algorithm and SHA-256 fingerprint on first contact for [independent verification](https://www.rfc-editor.org/rfc/rfc4251.html#section-4.1). Require explicit acceptance. Block changed keys and handle rotation separately. Do not restore trust from imported profiles.
- **Authenticate deliberately.** Offer the selected agent identity, key file or password, plus keyboard-interactive prompts. Keep challenges out of storage and agent forwarding off. A failed method must never cause an automatic retry with unrelated saved credentials.
- **Open the shell first.** Request a PTY and shell on one [SSH channel](https://docs.rs/russh/latest/russh/struct.Channel.html). Request the SFTP subsystem on another when Files opens. Run approved monitoring on a third. Respect [per-channel request rules](https://www.rfc-editor.org/rfc/rfc4254.html#section-6.5). If the server restricts channels, release monitoring first and keep the shell alive. Show the unavailable feature explicitly.
- **Protect existing files.** Stage transfers to unique temporary names, confine downloads to the chosen destination and refuse path traversal. Confirm replacements. Check [rename support](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html) before promising atomic replacement. Preserve the old file if a safe replacement is unavailable.

## Local secrets and recovery

Use [keyring-core](https://docs.rs/keyring-core/latest/keyring_core/) with explicit providers for [Windows Credential Manager](https://docs.rs/windows-native-keyring-store/latest/windows_native_keyring_store/), [macOS Keychain](https://docs.rs/apple-native-keyring-store/latest/apple_native_keyring_store/) and [Linux Secret Service](https://docs.rs/zbus-secret-service-keyring-store/latest/zbus_secret_service_keyring_store/). Test locked and missing stores. In those cases, prompt for each use and disable saving and unattended backups. Restrict local database access to the current user. Host metadata remains sensitive even without passwords.

Use [redacted diagnostics](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude) limited to operation names, durations and error categories. Exclude terminal content, credentials, full paths and connection strings. [Backups](backup.md) export allowlisted records and explicitly selected passwords through a separate encrypted format. The desktop never uploads its live SQLite file.

## First week decision gates

These are proposed tests, with no measured results yet. Use release builds, fixed fixtures and recorded hardware, OS, display scale and renderer. Run on all three desktop systems and exercise both Wayland and X11 on Linux.

| Day | Evidence required | If it fails |
| --- | --- | --- |
| 1 | Open, resize and exit a local shell on each OS. Repeat 20 times and check for orphan processes. Test GPU and forced software rendering. | Isolate PTY or renderer issues before adding tabs. Keep rendering backend-neutral. |
| 2 | Replay the same byte stream in random chunks. Compare final grids and exercise Vim, tmux, full-width glyphs, IME, paste and mouse selection. | Fix input translation or cell layout before visual polish. If iced blocks required input, evaluate a dedicated window and rendering layer. |
| 3 | Connect to a disposable SSH server with key, agent and interactive login. Reject a changed host key before requesting credentials. Test unavailable credential stores. | Keep unsupported authentication methods disabled and document gaps. Never relax verification. |
| 4 | Type during a large SFTP transfer with [resources](resources.md) enabled. Repeat with one allowed session channel, a slow link and a disconnect. | Bound transfer concurrency, release the collector and retest. No second login without consent. |
| 5 | Measure local echo latency, startup, idle CPU and memory with one and eight panes. Target p95 under 33 ms from key event to first frame containing the echo on a 60 Hz GPU test machine. Measure software separately. | Profile parsing, text layout and paint individually. Record hardware-specific failures before committing to the renderer. |

After these gates, finish the [first workspace workflows](mobaxterm.md). Validate [restore on a clean device](backup.md) before shipping password backup. Keep additional protocols, desktop sharing and bundled utilities off the critical path.
