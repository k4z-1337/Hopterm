# HopTerm roadmap

Our acceptance test follows one everyday task. Connect to two hosts, identify the busy one, fetch a log, send a replacement file and return to the same shell. A user should always know which machine will receive a command or file.

## Release sequence

| Stage | Deliverable | Evidence required to move on |
| --- | --- | --- |
| Desktop alpha · current | [Native terminal](architecture.md), local shell, SSH tabs and split view, [live resources](resources.md), one remote [SFTP explorer](transfers.md), [optional password vault](../crates/hopterm-vault), [encrypted backups](backup.md) and [read-only agent tools](mcp.md). | Test Linux, Windows and both Mac builds. Run the two-host exercise, check [directory following](architecture.md#follow-the-terminal-directory), compare file hashes and restore to a clean second machine. |
| Beta | Reliable reconnect, recoverable transfers, keyboard and accessibility improvements, stronger cross-platform lock handling. | Simulate dropped connections, lock during unlock, a missing keyring, interrupted restore and a failed disk write. Verify that no data is silently replaced or misdirected. Complete independent security review. |
| Desktop 1.0 | Installation, upgrades, reviewed packages and documented platform limits. | Complete the [release checklist](releases.md). Publish checksums, compatibility results and known issues with each release. |

The [interactive preview](../design/index.html) remains an independent design study. The [resource calculations](../crates/hopterm-resources) and [transfer planner](../crates/hopterm-transfers) have isolated tests. Native gesture acceptance still needs Explorer, Finder, GNOME Files and Dolphin on real desktops. Test Linux X11 and Wayland separately, and record which combinations require a file dialog.

**Security gate.** Exercise [three password choices](architecture.md#local-secrets-and-recovery) with disposable accounts. A master password is optional and strongly recommended for saved credentials. Changing modes must never unlock a protected record. Exercise screen lock, suspend, idle expiry, changed SSH keys, failed writes and recovery after interruption.

## Agent access

Current tools cover approved host aliases, read-only Linux health and allowlisted systemd status. Keep the MCP process separate from desktop credentials. Before adding any changes to a server, design single-purpose actions with exact target previews, operator approval outside the agent, short-lived grants, revocation and a redacted audit log. Do not expose a general command runner. Test denial, expiry, duplicate actions, loss of approval and changed server identities before enabling writes.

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

## After the core

Use the [research inventory](mobaxterm.md) to choose later work. Serial, Mosh, RDP, VNC and X11 forwarding each need independent compatibility trials. Keep general-purpose network services, graphical desktop stacks and unrelated utilities outside the first release. The local workflow requires no subscription or hosted account.
