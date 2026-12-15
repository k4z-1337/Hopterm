# HopTerm roadmap

**Desktop 1.6.13** · Reviewed 15 December 2026 · [Latest release](https://github.com/k4z-1337/Hopterm/releases/latest) · [Build results](https://github.com/k4z-1337/Hopterm/actions/workflows/ci.yml) · [Feature comparison](mobaxterm.md)

The next priority is testing VPN recovery, file transfers and saved logins on real desktops. The VPN is a preview on all three operating systems.

## Recent changes

- [1.6.13](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13) uploads dropped and pasted files right away, asks before replacing an existing file and resumes interrupted uploads on reconnect.
- [1.6.12](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.12) follows the project to its new GitHub address, k4z-1337/Hopterm. Versions 1.6.11 and older need one manual install because their updater doesn’t follow the move.
- [1.6.11](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.11) gives each of the ten themes its own terminal colors, opens separate terminal windows over Remote Desktop and with software drawing, and shows the exact used disk space.
- [1.6.10](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.10) pins the Linux gateway installer to the signed 1.6.9 package, whose helper passes the WireGuard key through a pipe. Connect updates an older private gateway helper in place.
- [1.6.9](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.9) makes the VPN one Connect button. Connect refreshes this PC's tools, installs and updates the gateway, adds ufw rules commented HopTerm VPN for the VPN ports and forwarding when ufw is active, enables forwarding, trusts the gateway key on first use, verifies traffic through the tunnel and rolls both sides back on failure. The gateway helper passes its WireGuard key through a pipe so a confining AppArmor profile for wg needs no exception.
- [1.6.8](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.8) lets the Windows VPN start when another product, such as Mullvad, holds the top Windows Filtering Platform priority. The kill switch records the priority Windows assigns and refuses to start, or reports incomplete protection, while a higher-priority hard permit or deciding callout could release its blocks. Windows VPN errors now show the helper's reason.
- [1.6.7](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.7) pins the Linux gateway installer to the signed 1.6.6 package, so automatic VPN ports work end to end. Set up gateway updates an older private gateway helper in place when its stamp still matches and no VPN is running.
- [1.6.6](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.6) checks for other programs on the gateway's VPN ports and, with updated tools on both sides, picks a free WireGuard/Rosenpass pair from 51820 to 51899. The Linux gateway installer stayed pinned to 1.6.2 in that release.
- [1.6.5](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.5) adds tabbed Settings with ten themes, accent colors and compact density, Smart colors for plain terminal output, and a simpler VPN Connect flow with clearer gateway errors. Theme choices beyond Dark, Light and Classic blue are stored per device, so older versions and sync keep working. The Linux gateway installer stays pinned to 1.6.2.
- [1.6.4](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.4) draws Remote Desktop and software-rendered sessions through GDI and sends only changed pixels. It was confirmed responsive over RDP on Windows Server 2025. Separate terminal windows are unavailable with GDI drawing.
- [1.6.3](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.3) adds [Windows Server startup recovery](compatibility.md#windows-server-and-remote-desktop), Direct3D 12 and Microsoft WARP. The Linux gateway installer remains pinned to the signed 1.6.2 package.
- [1.6.2](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.2) isolates managed gateway tools from system-wide installations. The Ubuntu check reproduces an unknown owner on `/usr/local/bin` and verifies key generation without touching existing tools.
- [1.6.1](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.1) adds [gateway setup over SSH](vpn.md#install-through-an-open-ssh-tab) from Windows, Mac and Linux. HopTerm checks for missing tools and asks before installing or changing IPv4 forwarding.
- [1.6.0](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.0) adds the Windows VPN client and in-app setup. [1.5.0](https://github.com/k4z-1337/Hopterm/releases/tag/v1.5.0) added the Mac VPN clients.
- [1.4.0](https://github.com/k4z-1337/Hopterm/releases/tag/v1.4.0) introduced the Linux VPN, individual transfer recovery, SOCKS5 forwarding and renewed approval after a [broadcast](terminal.md#send-a-command-to-several-tabs) target reconnects.
- [1.3.0](https://github.com/k4z-1337/Hopterm/releases/tag/v1.3.0) added host naming, vault unlock choices, more [editor encodings](transfers.md#edit-remote-text), [folder filtering](transfers.md#compare-two-remote-folders) and automatic pauses for [background monitoring](resources.md).
- [1.2.0](https://github.com/k4z-1337/Hopterm/releases/tag/v1.2.0) added GitHub updates, release notes in the app, the terminal context menu and hybrid SSH key exchange where supported.

## Planned improvements

| Area | What works today | What still needs testing |
| --- | --- | --- |
| [Windows startup](compatibility.md#windows-server-and-remote-desktop) | GDI drawing over Remote Desktop with Direct3D 12, WARP and OpenGL fallbacks, and visible initialization errors. Interactive use was confirmed on Windows Server 2025 over RDP. | Check disconnect and reconnect, high-DPI servers and low-core machines. Check separate terminal windows over Remote Desktop, including moving one to another monitor. |
| [VPN](vpn.md) | Windows x64, Apple silicon, Intel Mac and Linux clients can pair with one Linux gateway. | Check full routing and DNS on physical networks, including loss of connectivity. [Platform details](#vpn-preview) |
| [Files](transfers.md) | One SFTP browser follows each terminal by default. Drop or paste files, edit text, compare folders and [resume regular files](transfers.md#pause-and-resume-files) after a restart. | Check native drag and paste in Explorer, Finder, GNOME Files and Dolphin. Record Wayland and X11 separately. Use **Copy file** or **Download** for outgoing files on X11. |
| [Sessions](workspace.md) | Multiple SSH tabs, jump hosts, optional tmux reattachment and [local, reverse and SOCKS5 forwarding](tunnels.md). | Interrupt jump chains, keyboard-interactive logins and saved forwards. Check sleep, network changes and expired agent keys. Confirm recovery never replays commands. |
| [Saved logins](security.md#choose-how-to-sign-in) | Use an optional master password, the system keychain or no saved passwords. The vault can stay unlocked until exit. | Exercise suspend, screen lock, idle expiry, changed host keys and failed writes in each mode. Seek independent review of password handling and recovery. |
| [Backup and restore](backup.md#database-sync) | A fresh install can recover profiles, appearance and optional passwords from PostgreSQL, MySQL or MongoDB. Only one computer should write at a time. | Restore on clean machines with all three engines. Check stale writes, unavailable keychains and interrupted restores. |
| [Updates](compatibility.md#automatic-updates) | Supported installs verify signed update checksums and show release notes. | Test power loss, read-only installations and Gatekeeper. Obtain Windows and Mac publisher signatures and Mac notarization. |

## VPN preview

[Set up this computer](vpn.md) with a trusted Linux SSH gateway. WireGuard carries the traffic. Rosenpass rotates the shared key. Choose selected IPv4 networks or full IPv4 routing with external IPv6 blocked. Closing HopTerm leaves the session running. Use **Disconnect** to remove the local kill switch.

| Platform | Automated coverage | Still open |
| --- | --- | --- |
| [Windows x64 client](vpn.md#set-up-a-windows-client) · 1.6.0 | [Hosted Windows tests](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/scripts/check-windows-vpn.ps1) exercise installation, upgrade rollback, WireGuardNT loopback peers, Rosenpass key delivery, selected routes and protection after adapter loss. Full-mode filters are checked inside a transaction and rolled back before activation. | Interactive administrator approval, a real Windows-to-Linux connection, full routing, live DNS and recovery after Wi-Fi or Ethernet loss. |
| [Mac client](vpn.md#set-up-a-mac-client) · 1.5.0 | [Native tests](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/scripts/check-mac-vpn.py) exercise a loopback handshake, service startup, packet filter syntax, selected routes and reconnect on both architectures. | Graphical approval, full-mode DNS and packet filtering under active network traffic. |
| [Linux client and gateway](vpn.md#set-up-a-linux-gateway-or-linux-client) · 1.4.0 | [Isolated network tests](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/scripts/vpn-smoke.py) cover routes, IPv6 blocking, interface loss and cleanup. A [two-guest test](https://github.com/k4z-1337/Hopterm/actions/runs/49083414018) exercised both modes on 1.5.0. | The [installer check](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/scripts/check-gateway-install.py) covers a fresh Ubuntu server, repeat setup and key reuse. Test Debian, cloud firewalls, graphical approval and live DNS on physical networks. |

On each platform, check key rotation under load, suspend, roaming and traffic after link failure. Use disposable hosts with console access. The kill switch applies to the active session. Do not rely on it across a reboot.

## Compatibility and release checks

- Verify [installed clients](compatibility.md#shells-and-installed-clients) for serial, Mosh, RDP, VNC and X11 on each applicable OS.
- Check [MCP agent access](mcp.md) with a real SSH agent. Test policy revocation and desktop approval for individual user-service restarts. A health check grants no general shell access.
- Repeat the [desktop usability tests](#usability-tests) and [performance measurements](#performance-targets) below with packaged builds. Record the OS and build for each result.

## Unscheduled features

These are candidates without a target release. See the [full list of MobaXterm gaps](mobaxterm.md#coverage-limits).

- Resume folder trees and temporary drag or clipboard transfers. Currently these restart from the beginning.
- Browse S3 storage, search across remote file contents and compare nested directories.
- Add an embedded X server and native RDP and VNC viewers. Current integrations launch installed clients.
- Share session catalogs across a team. Personal database sync does not merge concurrent edits.

## Automated and manual verification

[Crash recovery tests](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/crates/hopterm/src/recovery_tests.rs) exercise restart and consent across processes. [Loopback SSH tests](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/crates/hopterm-ssh/tests/loopback.rs) cover network loss, partial file corruption and destination conflicts. [Desktop tests](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/crates/hopterm/src/model.rs) cover failed writes and keyring availability. [Direct PostgreSQL recovery](https://github.com/k4z-1337/Hopterm/blob/v1.6.13/scripts/sync-smoke.py) restores into a fresh workspace. Native gestures and clean-machine recovery still require manual testing.

The [release checklist](releases.md#publish-a-desktop-release) describes how to review this page, match downloads to a tested commit and verify release checksums.

## Usability tests

Give a new user the installed build and two disposable hosts. Ask them to identify the busy host, fetch a log, send a replacement and return to the same shell. Observe the first attempt without showing shortcuts. Record task time, misdirected clicks and places where the user needs help.

1. Connect from a fresh installation, identify the host fingerprint, then reopen the saved session.
2. Identify the host under load in a split. Collapse the graphs, switch hosts, then bring the graphs back.
3. Open **Files** in two shells on the same host. Change their working directories independently. Browse manually in one explorer, change that shell’s directory again and turn **Follow terminal** back on. Confirm the latest valid directory appears. With a missing signal, check that the last path and status remain visible and the app sends no shell commands.
4. Drag files and a folder from the OS file manager into a server directory. Drag a remote log out to the desktop where supported. On X11 use **Copy file** or **Download**. Explain which copy will remain after a filename conflict.
5. Copy a folder in the OS file manager, focus the server file list and paste with Ctrl+V or Cmd+V. Check that plain text never starts an upload. Repeat a round trip using only the keyboard and native upload and download dialogs.
6. Close the file view during a transfer, switch hosts and confirm where the job went. Cancel, inspect the destination and restart under an unused name. Then quit during a regular file transfer. Reopen HopTerm and confirm the paths before resuming. Compare file hashes.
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
