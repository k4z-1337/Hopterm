# HopTerm roadmap

The first useful release should handle one everyday task end to end. Connect to two hosts, identify the busy one, fetch a log, send a replacement file and return to the same shell. A user should always know which machine will receive a command or file.

## Release sequence

| Stage | Deliverable | Evidence required to move on |
| --- | --- | --- |
| Foundation · current | [Interactive preview](../design/index.html), [resource calculations](../crates/hopterm-resources), [transfer planner](../crates/hopterm-transfers), [vault core](../crates/hopterm-vault), [read-only agent tools](mcp.md) and cross-platform CI | Test metric fixtures and Linux kernel readings. Check password rotation, tamper rejection and vault locks. Exercise the offline preview, reject stale drops and deny unauthorized MCP requests. |
| Native shell prototype | A Rust window, local shell, terminal grid, host tree and one split. Start in Dark with a one-click Light switch and additional themes in Settings. | Complete the [desktop trials](architecture.md). Test native file gestures against a simulated server folder beside the terminal. Check focus and contrast across themes. |
| Connected alpha | Host verification, key and password login, SSH tabs, saved profiles, [live resources](resources.md) and one [SFTP explorer](transfers.md) beside the shell. **Follow terminal** is on by default for each session. | Complete the two-host task. Check [directory following](architecture.md#follow-the-terminal-directory), switch focus during transfer, disconnect one host and verify the original destination and file hashes. The other shell stays interactive. |
| Recovery beta | Session recovery, profile import, safe remote editing, jump host, simple local forwarding and optional [backup server](backup.md) | Restore on a clean second device. Simulate a missing keyring and an offline backup host. Verify that an interrupted restore preserves the previous workspace. |
| Desktop 1.0 | Polished keyboard and pointer controls, installation, upgrades, accessibility and recovery | Run the [release checklist](releases.md). Publish only reviewed builds with checksums, test results and known platform limits. |

**First engineering task.** Add a `hopterm` desktop crate beside the existing libraries. Open one system shell, draw the visible grid, type, select, copy, resize and close cleanly. Run it on all four native runners before implementing session persistence. In parallel, test file and folder drag in both directions and clipboard uploads with Explorer, Finder, GNOME Files and Dolphin. Check Linux X11 and Wayland separately. Record which targets support each gesture and confirm that keyboard controls work everywhere before choosing the window toolkit.

**Connected alpha security gate.** Offer [three password choices](architecture.md#local-secrets-and-recovery). Recommend the optional master password for saved credentials. Users may also choose the OS credential store or enter a password every time. Verify that changing modes cannot unlock a protected record. Exercise screen lock, suspend, idle expiry, a changed host key, failed writes and restart after an interrupted password change. Require a security review before using real credentials.

## Agent access

Start with read-only Linux health and allowlisted systemd status. Keep the MCP process separate from desktop credentials. Before adding any changes to a server, design single-purpose actions with exact target previews, operator approval outside the agent, short-lived grants, revocation and a redacted audit log. Do not expose a general command runner. Test denial, expiry, duplicate actions, loss of approval and changed server identities before enabling writes.

## Usability tests

Give a new user the installed build and two disposable hosts. Observe the first attempt without showing shortcuts. Record task time, misdirected clicks and places where the user needs help.

1. Connect from a fresh installation, identify the host fingerprint, then reopen the saved session.
2. Identify the host under load in a split. Collapse the graphs, switch hosts, then bring the graphs back.
3. Open **Files** in two shells on the same host. Change their working directories independently. Browse manually in one explorer, change that shell’s directory again and turn **Follow terminal** back on. Confirm the latest valid directory appears. With a missing signal, check that the last path and status remain visible and the app sends no shell commands.
4. Drag files and a folder from the OS file manager into a server directory. Drag a remote log out to the desktop. Explain which copy will remain after a filename conflict.
5. Copy a folder in the OS file manager, focus the server file list and paste with Ctrl+V or Cmd+V. Check that plain text never starts an upload. Repeat a round trip using only the keyboard and native upload and download dialogs.
6. Pause a transfer, close the file view, return and resume. Switch hosts and confirm where the job was sent.
7. Switch from Dark to Light in one click. Pick another theme, reopen the app and check that it remembers the selection.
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

Use the [research inventory](mobaxterm.md) to choose later work. Serial, Mosh, RDP, VNC and X11 forwarding each need independent compatibility trials. Keep general-purpose network services, graphical desktop stacks and unrelated utilities outside the first release. No subscription or hosted account is required for the planned local workflow.
