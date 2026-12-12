# HopTerm roadmap

The first useful release should handle one everyday task end to end. Connect to two hosts, identify the busy one, fetch a log, send a replacement file and return to the same shell. A user should always know which machine will receive a command or file.

## Release sequence

| Stage | Deliverable | Evidence required to move on |
| --- | --- | --- |
| Foundation · current | [Interactive preview](../design/index.html), [resource calculations](../crates/hopterm-resources), cross-platform CI | Pass deterministic metric tests, run the Linux kernel smoke test and exercise the preview with no network. |
| Native shell prototype | A Rust window, local shell, terminal grid, host tree, one split and a two-pane drag experiment | Complete the [desktop trials](architecture.md) on three operating systems. Record input latency and native drag capability separately. |
| Connected alpha | Host verification, key and password login, SSH tabs, saved profiles, [live resources](resources.md) and [SFTP](transfers.md) | Complete the two-host task. Change focus during transfer, disconnect one host and verify the original destination and file hashes. The other shell stays interactive. |
| Recovery beta | Session recovery, profile import, safe remote editing, jump host, simple local forwarding and optional [backup server](backup.md) | Restore on a clean second device. Simulate a missing keyring and an offline backup host. Verify that an interrupted restore preserves the previous workspace. |
| Desktop 1.0 | Polished keyboard and pointer controls, installation, upgrades, accessibility and recovery | Run the [release checklist](releases.md). Publish only reviewed builds with checksums, test results and known platform limits. |

**First engineering task.** Add a `hopterm` desktop crate beside the existing resource library. Open one system shell, draw the visible grid, type, select, copy, resize and close cleanly. Run it on all four native runners before implementing session persistence. In parallel, test the operating-system drag APIs with synthetic folders. Decide on the window toolkit only after both experiments.

## Usability tests

Give a new user the installed build and two disposable hosts. Observe the first attempt without showing shortcuts. Record task time, misdirected clicks and places where the user needs help.

1. Connect from a fresh installation, identify the host fingerprint, then reopen the saved session.
2. Identify the host under load in a split. Collapse the graphs, switch hosts, then bring the graphs back.
3. Upload a folder and retrieve a log without a mouse. Repeat by dragging. Explain which copy will remain after a filename conflict.
4. Pause a transfer, close the file view, return and resume. Switch hosts and confirm where the job was sent.
5. Enable backup for one profile only. Restore it from a new computer and explain why trust must be verified again.

Any wrong-host action, unrequested replacement, lost terminal input or misleading success state blocks release. Test the largest supported font size, 125% and 200% scaling, reduced motion and screen reader names. Offer visible controls for every task.

## Performance targets

These are engineering targets. Record OS, CPU, memory, display scale, renderer, build and fixture with every result.

- **Typing.** Aim for p95 under 33 ms from key event to visible local echo on a 60 Hz GPU display. Repeat during a 1 GiB transfer and live collection. Measure software rendering separately.
- **Idle.** Avoid continuous redraws. Measure CPU and resident memory after five minutes with one pane and eight panes. Charge scrollback to a bounded per-pane budget.
- **Transfers.** Hold buffer limits constant as file size grows. Measure progress, throughput, peak memory and cancellation latency. Check file hashes independently.
- **Monitoring.** Sample focused hosts every two seconds. Pause hidden panes. Measure overhead against the [monitoring budget](resources.md#release-checks).

## After the core

Use the [research inventory](mobaxterm.md) to choose later work. Serial, Mosh, RDP, VNC and X11 forwarding each need independent compatibility trials. Keep general-purpose network services, graphical desktop stacks and unrelated utilities outside the first release. No subscription or hosted account is required for the planned local workflow.
