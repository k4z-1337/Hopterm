# HopTerm roadmap

Our acceptance test follows one everyday task. Connect to two hosts, identify the busy one, fetch a log, send a replacement file and return to the same shell. A user should always know which machine will receive a command or file.

## Release sequence

| Stage | Deliverable | Evidence required to move on |
| --- | --- | --- |
| Desktop alpha | [Native terminal](architecture.md), local shell, SSH tabs and split view, [live resources](resources.md), one remote [SFTP explorer](transfers.md), [optional password vault](../crates/hopterm-vault), [encrypted backups](backup.md) and [agent tools](mcp.md). | Test Linux, Windows and both Mac builds. Run the two-host exercise, check [directory following](architecture.md#follow-the-terminal-directory), compare file hashes and restore to a clean second machine. |
| Beta | Test reconnects and transfer retries on unreliable networks. Improve keyboard navigation, accessibility and cross-platform lock handling. | Simulate dropped connections, lock during unlock, a missing keyring, interrupted restore and a failed disk write. Verify that no data is silently replaced or misdirected. Complete independent security review. |
| Desktop 1.0 · candidate | [Installers and upgrades](compatibility.md), recovery of interrupted file uploads, keyboard navigation and documented platform limits. | Complete the [release checklist](releases.md). Publish checksums, compatibility results and known issues with each release. |

The [interactive preview](../design/index.html) remains an independent design study. The [resource calculations](../crates/hopterm-resources) and [transfer planner](../crates/hopterm-transfers) have isolated tests. Native gesture acceptance still needs Explorer, Finder, GNOME Files and Dolphin on real desktops. Test Linux X11 and Wayland separately, and record which combinations require a file dialog.

**Security gate.** Exercise [three password choices](architecture.md#local-secrets-and-recovery) with disposable accounts. A master password is optional and strongly recommended for saved credentials. Changing modes must never unlock a protected record. Exercise screen lock, suspend, idle expiry, changed SSH keys, failed writes and recovery after interruption.

## Candidate verification

The [desktop crash test](../crates/hopterm/src/recovery_tests.rs) exercises restart and consent across processes. [SSH tests](../crates/hopterm-ssh/tests/loopback.rs) cover network loss, cancelled copies, a stalled subsystem, a second active connection, partial corruption and occupied paths. The [workspace tests](../crates/hopterm/src/model.rs) exercise failed writes and keyring availability. Restore tests create an independent workspace with a new vault. This simulates a second device on one computer.

The remaining release checks include manual desktop gestures, screen lock and suspend on each platform, an independent security review, clean-machine installation and recovery, publisher signatures and notarization. Keep those results separate from the [automated build status](https://github.com/mclol0/Hopterm/actions/workflows/ci.yml).

## Agent access

Agents see only the approved host aliases and operations in the [MCP policy](mcp.md). The optional restart tool covers individually listed user services. The operator must approve each request in a local window. The broker rechecks the policy and identity before issuing the command. Test the confirmation flow on each desktop and verify revocation under a real SSH agent before expanding this list.

## Usability tests

Give a new user the installed build and two disposable hosts. Observe the first attempt without showing shortcuts. Record task time, misdirected clicks and places where the user needs help.

1. Connect from a fresh installation, identify the host fingerprint, then reopen the saved session.
2. Identify the host under load in a split. Collapse the graphs, switch hosts, then bring the graphs back.
3. Open **Files** in two shells on the same host. Change their working directories independently. Browse manually in one explorer, change that shell’s directory again and turn **Follow terminal** back on. Confirm the latest valid directory appears. With a missing signal, check that the last path and status remain visible and the app sends no shell commands.
4. Drag files and a folder from the OS file manager into a server directory. Drag a remote log out to the desktop. Explain which copy will remain after a filename conflict.
5. Copy a folder in the OS file manager, focus the server file list and paste with Ctrl+V or Cmd+V. Check that plain text never starts an upload. Repeat a round trip using only the keyboard and native upload and download dialogs.
6. Close the file view during a transfer, switch hosts and confirm where the job went. Cancel, inspect the destination and restart under an unused name.
7. Switch between dark and light appearances. Pick another theme, reopen the app and check that it remembers the selection.
8. Enable password backup for one profile only. Restore it from a new computer and explain why trust must be verified again.
9. Start without a master password, try the OS store, then enable the vault. Lock it and verify that switching modes never reveals a protected password. Recover separately backed-up records into a new store without modifying the locked vault.

Any wrong-host action, unrequested replacement, lost terminal input or misleading success state blocks release. Test the largest supported font size, 125% and 200% scaling, reduced motion and screen reader names. Offer visible controls for every task.

## Performance targets

These are engineering targets. Record OS, CPU, memory, display scale, renderer, build and fixture with every result.

- **Typing.** Aim for p95 under 33 ms from key event to visible local echo on a 60 Hz GPU display. Repeat during a 1 GiB transfer and live collection. Measure software rendering separately.
- **Idle.** Avoid continuous redraws. Measure CPU and resident memory after five minutes with one pane and eight panes. Charge scrollback to a bounded per-pane budget.
- **Transfers.** Hold buffer limits constant as file size grows. Measure progress, throughput, peak memory and cancellation latency. Check file hashes independently.
- **Monitoring.** Sample focused hosts every two seconds. Pause hidden panes. Measure overhead against the [monitoring budget](resources.md#release-checks).

## Feature coverage beyond the first release

Use the [MobaXterm comparison](mobaxterm.md) to track coverage and remaining gaps. Keep the basic SSH workflow visible. Expose additional protocols through the session picker, session tools through the Tools menu and every action through command search. Treat cross-platform testing, permission checks and clear disconnect behavior as part of each feature.

1. **Connection reliability.** Add jump hosts and keyboard-interactive MFA. Keep verification and login prompts specific to each hop. Extend forwarding with saved configurations and explicit reconnect choices.
2. **Resume work.** Offer an opt-in workspace restore. Distinguish reattaching a still-running remote shell through a server session manager from starting a new shell. Never replay command history. Restore tab layout and directory context separately from the existing upload review.
3. **Editing and automation.** Add a remote editor with conflict checks, file comparison, previewed macros, opt-in logging and clearly selected multi-session actions. Require review of the target tabs.
4. **Additional sessions.** Test serial, Mosh, remote desktops, X11 and the other protocols in the comparison independently. Keep legacy protocols, graphical components, bundled services and managed deployment tools optional. Never enable a network service by default.

These are project goals. The comparison lists what is available in the candidate. The local workflow requires no subscription or hosted account.
