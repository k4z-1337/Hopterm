# HopTerm roadmap

[Desktop 1.6.0](https://github.com/mclol0/Hopterm/releases/tag/v1.6.0) is the current stable release for Windows x64, Ubuntu 24.04 x64, Apple silicon and Intel Mac. See [what ships today](mobaxterm.md#available-in-160) and [which clients you need to install separately](compatibility.md#shells-and-installed-clients).

## Planned improvements

Version 1.6.0 adds a Windows VPN client. Version 1.5.0 added Mac support. Version 1.4.0 added transfer recovery, dynamic forwarding and the Linux VPN preview. Remaining checks and unscheduled features are listed below.

- [x] **Transfer recovery** — [Pause uploads and downloads](transfers.md#pause-and-resume-files), review interrupted regular files after a restart and resume downloads from a verified checkpoint.
- [x] **Dynamic forwarding** — [Open a loopback SOCKS5 proxy](tunnels.md#use-a-socks5-proxy) through one SSH tab with explicit consent.

- [x] **Remote editor** — [Edit UTF-8, UTF-16 or ISO-8859-1](transfers.md#edit-remote-text). Preserve the detected encoding and line ending convention, and block characters the selected encoding cannot represent.
- [x] **Folder comparison** — [Filter large comparisons](transfers.md#compare-two-remote-folders) incrementally, keep valid selections and review updated metadata before copying.
- [x] **Live resources** — [Pause monitoring on hidden tabs](resources.md), resume promptly on focus and preserve manual pauses.

## Compatibility and release checks

- [ ] **VPN preview** — [WireGuard with Rosenpass on Windows, macOS and Linux](vpn.md) supports this computer only, with selected IPv4 networks or full IPv4 routing and an active-session kill switch. Exercise real internet gateways, key rotation under load, DNS, sleep, roaming, recovery and firewall coexistence. Verify the kill switch on each platform. Test Windows and Mac full routing and recovery on physical Wi-Fi and Ethernet networks.

- [ ] **SSH** — Exercise jump chains, keyboard-interactive login and saved local forwards with interrupted connections and server-side limits. Verify each hop independently.
- [ ] **Recovery** — Test laptop sleep, VPN changes and expired SSH agent keys. Confirm [workspace recovery](workspace.md) distinguishes a fresh login from a tmux reattachment and never replays command history.
- [ ] **File transfers** — Verify drag, drop and paste with Explorer, Finder, GNOME Files and Dolphin. Test Wayland and X11 separately. Document where users need the file dialog.
- [x] **Terminal tools** — [Reviewed broadcasts](terminal.md#send-a-command-to-several-tabs) have automated coverage with a local shell and a disposable SSH session, including reconnecting during review.
- [ ] **Installed clients** — Test serial, Mosh, RDP, VNC and X11 with the [supported external programs](compatibility.md#shells-and-installed-clients) on each applicable OS.
- [ ] **Credentials and restore** — Test all [three password choices](security.md#choose-how-to-sign-in) through screen lock, suspend, idle expiry, changed host keys and failed writes. Verify encrypted recovery on a clean computer and obtain an independent security review.
- [ ] **Distribution** — Test automatic upgrades on clean machines, including read-only installations, interrupted upgrades and macOS Gatekeeper behavior. Arrange publisher signing and macOS notarization. The [1.6.0 downloads](compatibility.md#check-a-download) have checksums but no publisher signatures.

## Unscheduled features

The [MobaXterm comparison](mobaxterm.md#coverage-limits) tracks the remaining gaps. Examples include resuming folder transfers, S3 browsing, an embedded X server and built-in RDP/VNC viewers. These are candidates for future work. No version has been assigned to them.

## Automated and manual verification

The [desktop crash test](../crates/hopterm/src/recovery_tests.rs) exercises restart and consent across processes. [SSH tests](../crates/hopterm-ssh/tests/loopback.rs) cover network loss, cancelled copies, a stalled subsystem, a second active connection, partial corruption and occupied paths. The [workspace tests](../crates/hopterm/src/model.rs) exercise failed writes and keyring availability. Restore tests create an independent workspace with a new vault. This simulates a second device on one computer.

See [current build results](https://github.com/mclol0/Hopterm/actions/workflows/ci.yml) for automated checks. The [release workflow](releases.md#publish-a-desktop-release) checks that the packages came from the tested commit. The manual checks above remain open.

## Agent access

Agents see only the approved host aliases and operations in the [MCP policy](mcp.md). The optional restart tool covers individually listed user services. The operator must approve each request in a local window. The broker rechecks the policy and identity before issuing the command. Test the confirmation flow on each desktop and verify revocation under a real SSH agent before expanding this list.

## Usability tests

Give a new user the installed build and two disposable hosts. Ask them to identify the busy host, fetch a log, send a replacement and return to the same shell. Observe the first attempt without showing shortcuts. Record task time, misdirected clicks and places where the user needs help.

1. Connect from a fresh installation, identify the host fingerprint, then reopen the saved session.
2. Identify the host under load in a split. Collapse the graphs, switch hosts, then bring the graphs back.
3. Open **Files** in two shells on the same host. Change their working directories independently. Browse manually in one explorer, change that shell’s directory again and turn **Follow terminal** back on. Confirm the latest valid directory appears. With a missing signal, check that the last path and status remain visible and the app sends no shell commands.
4. Drag files and a folder from the OS file manager into a server directory. Drag a remote log out to the desktop. Explain which copy will remain after a filename conflict.
5. Copy a folder in the OS file manager, focus the server file list and paste with Ctrl+V or Cmd+V. Check that plain text never starts an upload. Repeat a round trip using only the keyboard and native upload and download dialogs.
6. Close the file view during a transfer, switch hosts and confirm where the job went. Cancel, inspect the destination and restart under an unused name.
7. Switch between dark and light appearances. Pick another theme, reopen the app and check that it remembers the selection.
8. Make a [manual backup](backup.md#make-a-local-backup-first) with one selected password. Restore it on a new computer and verify that only the selected password returns. Repeat with [database sync](backup.md#database-sync), which includes either all saved SSH passwords or none. Verify host fingerprints again in both cases.
9. Start without a master password, try the OS store, then enable the vault. Lock it and verify that switching modes never reveals a protected password. Recover separately backed-up records into a new store without modifying the locked vault.

Any wrong-host action, unrequested replacement, lost terminal input or misleading success state blocks release. Test the largest supported font size, 125% and 200% scaling, reduced motion and screen reader names. Offer visible controls for every task.

## Performance targets

These are engineering targets. Record OS, CPU, memory, display scale, renderer, build and fixture with every result.

- **Typing.** Aim for p95 under 33 ms from key event to visible local echo on a 60 Hz GPU display. Repeat during a 1 GiB transfer and live collection. Measure software rendering separately.
- **Idle.** Avoid continuous redraws. Measure CPU and resident memory after five minutes with one tab and then eight tabs, keeping one pane visible in both runs. Charge scrollback to a bounded per-pane budget.
- **Transfers.** Hold buffer limits constant as file size grows. Measure progress, throughput, peak memory and cancellation latency. Check file hashes independently.
- **Monitoring.** Keep two-second sampling on the focused Linux SSH session. Aim for zero new requests on hidden tabs. Measure overhead against the [monitoring budget](resources.md#release-checks).
