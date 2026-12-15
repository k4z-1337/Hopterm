<p align="center">
  <img src="design/hopterm.png" alt="HopTerm frog with a terminal prompt" width="88" height="88">
</p>

<h1 align="center">HopTerm</h1>
<p align="center"><strong>Many hosts. One terminal.</strong><br>Windows · macOS · Linux</p>
<p align="center">
  <a href="https://github.com/k4z-1337/Hopterm/actions/workflows/ci.yml"><img src="https://github.com/k4z-1337/Hopterm/actions/workflows/ci.yml/badge.svg" alt="Build and test status"></a>
  &nbsp; <a href="https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13">Download 1.6.13</a> · <a href="#planned-work">Planned work</a> · <a href="docs/mobaxterm.md">MobaXterm comparison</a> · <a href="#contributing">Contributing</a>
</p>

HopTerm is an open-source terminal built with Rust and egui. Run local shells and multiple SSH sessions side by side. Each SSH tab has its own SFTP explorer. Switch tabs to see that server’s files and, on Linux hosts, live CPU, memory, disk and network graphs.

**Everyone is welcome to contribute.** Try a build, [report a bug](https://github.com/k4z-1337/Hopterm/issues/new), suggest a feature or open a pull request. See [how to get started](#contributing) and the [roadmap](docs/roadmap.md).

![HopTerm on Windows with an SSH terminal, the server’s current folder and live resource charts](design/desktop.png)

*Native Windows app connected to a disposable SSH test server with sample files and metrics.* [Light theme](design/light.png) · [Split view](design/split.png) · [New connection](design/editor.png)

## [Download HopTerm 1.6.13](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13)

| System | Install | Portable |
| --- | --- | --- |
| Windows x64 | [Setup](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-x86_64-pc-windows-msvc-setup.exe) | [ZIP](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-x86_64-pc-windows-msvc.zip) |
| Ubuntu 24.04 x64 | [Debian package](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-x86_64-unknown-linux-gnu.deb) | [tar.gz](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-x86_64-unknown-linux-gnu.tar.gz) |
| Mac with Apple silicon | [Disk image](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-aarch64-apple-darwin.dmg) | [tar.gz](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-aarch64-apple-darwin.tar.gz) |
| Intel Mac | [Disk image](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-x86_64-apple-darwin.dmg) | [tar.gz](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/hopterm-v1.6.13-x86_64-apple-darwin.tar.gz) |

**Unsigned downloads.** The packages have no publisher signature. The Mac app has an ad hoc signature and lacks notarization. Your system may block it. [Check the SHA-256 hashes](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/SHA256SUMS) and read [installation, upgrades and known limits](docs/compatibility.md). A checksum alone cannot prove who published a file.

The [security model](docs/security.md) still needs independent review. Test recovery with disposable accounts and keep a separate encrypted backup before relying on sync.

## What’s new in 1.6.13

- **Uploads start right away.** Dropping or pasting files uploads them without the review box.
- **Replace or skip existing files.** If a file with the same name already exists, HopTerm asks Replace or Skip, with Remember my choice. Change it later in Settings → General → Uploads.
- **Safer replacing.** HopTerm uploads the new file in full first, keeps the old file’s permissions and puts the old file back if the swap fails. Folders and links are never replaced.
- **Interrupted uploads resume on their own** when you reconnect, or when you drop the same file again.
- Also in 1.6.12: the move to [github.com/k4z-1337/Hopterm](https://github.com/k4z-1337/Hopterm).

**Can’t open 1.6.1 or 1.6.2?** Download [HopTerm 1.6.13](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13) and run Windows Setup or extract the ZIP to a fresh folder. Your profiles and settings stay in place.

**Upgrading from 1.6.12?** Use **Help → Check for updates** or let the daily check run. Supported installations apply verified updates on normal quit. For a system `.deb`, use your package manager.

**Upgrading from 1.6.11 or older?** [Download 1.6.13](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13) once and install it yourself. **Help → Check for updates** can’t find it from those versions. Quit HopTerm, then run Windows Setup as the same user, install the `.deb` with your package manager, replace the Mac app or extract the portable archive to a fresh folder. [Update behavior by platform](docs/compatibility.md#automatic-updates) · [All release notes](https://github.com/k4z-1337/Hopterm/releases)

## Planned work

[Roadmap and testing priorities](docs/roadmap.md) · [VPN coverage by platform](docs/roadmap.md#vpn-preview) · [Unscheduled features](docs/roadmap.md#unscheduled-features)

| Area | Available in 1.6.13 | Remaining work |
| --- | --- | --- |
| Distribution | Automatic updates on supported installations, with signed checksums. | Publisher signing, Mac notarization and clean-machine validation. |
| Connections and recovery | Use jump hosts, interactive login, local, reverse or SOCKS5 tunnels and optional tmux reattachment. | Test recovery after sleep, VPN changes and expired SSH agent keys. |
| VPN preview | Windows x64, Mac and Linux clients, Linux gateway, WireGuard with Rosenpass. | Windows and Mac full routing, live DNS, link loss, sleep and roaming. |
| Desktop integration | Drop or paste files into the server browser. Drag files out on supported desktops. | Check native gestures in Explorer, Finder, GNOME Files and Dolphin. |
| Passwords and recovery | Optional master password or OS keychain. Encrypted sync to PostgreSQL, MySQL or MongoDB. | Check screen lock, suspend and clean-machine restores. Independent security review remains open. |

**[Unscheduled features](docs/roadmap.md#unscheduled-features)** include resuming folder transfers, S3 browsing, an embedded X server and built-in RDP/VNC viewers.

**Available through other apps.** Choose **Session → Shells & other clients** to launch [installed programs](docs/compatibility.md#shells-and-installed-clients) for RDP, VNC, X11 and serial connections.

See the [feature comparison](docs/mobaxterm.md#coverage-limits) for other gaps.

## Get started

1. Choose **Session → New SSH connection**. Enter the host and username. Add an optional name such as “Production web”. Choose a password, key file, OpenSSH agent identity or keyboard-interactive login. For a jump host, select an open, verified SSH tab. Verify each server fingerprint independently.
2. Double-click a saved host to connect, or select it and press **Enter**. Right-click to rename, edit, duplicate, copy the address or **Open SFTP only**. [Import CSV or Windows PuTTY profiles](docs/compatibility.md#import-ssh-hosts) from **Session → Import SSH hosts**.
3. Open a second tab and press **Ctrl+Shift+D** to split the view. Click a pane to switch the file list and graphs. Use **Ctrl+K** to search commands, hosts and tabs. Use **⌘** in place of Ctrl on macOS.

**Upgrading from 1.0.0?** Version 1.1.0 fixed false “SSH channel request refused” errors. If you opt to save a password, HopTerm stores it after authentication even when the server denies a terminal. If the older client never stored your login, check **Save connection profile**, select **Password → Vault** and choose **Connect & save** once. [Troubleshoot saved logins](docs/security.md#saved-login-troubleshooting)

Right-click in a terminal for Copy, Paste, Select all, Copy line, Copy screen and Find. Use Shift + right-click inside programs that capture the mouse. The SSH status bar shows **Hybrid** when the server supports [hybrid key exchange](docs/security.md#ssh-key-exchange).

### Work with files

- **Follow the shell.** Try `cd /tmp`. [Follow terminal](docs/transfers.md#follow-terminal) is on by default. It needs Bash integration, compatible OSC 7 reports or a persistent tmux session. Browsing manually pins the folder. Recheck **Follow terminal** to catch up.
- **Transfer files.** Drop files or folders into the remote list or focus it and press **Ctrl+V** (**Cmd+V** on Mac) to paste copied files. Uploads start right away, and HopTerm asks before replacing an existing file. Use **Download** everywhere or drag out a staged copy on Windows, macOS and supported Wayland desktops.
- **Recover a transfer.** Leave recovery enabled to resume [individual uploads](docs/transfers.md#resume-an-upload) and [downloads](docs/transfers.md#resume-a-download), including regular files selected together. Folder transfers and temporary clipboard or drag copies start over.
- **Edit and compare.** Press **F4** to edit, **Ctrl+S** to save or **Alt+Enter** for permissions. Some Windows OpenSSH files [open read-only](docs/transfers.md#edit-remote-text). Focus **Files** and press **Ctrl+Shift+M** to [compare two remote folders](docs/transfers.md#compare-two-remote-folders). Right-click selected files and choose [Copy to server…](docs/transfers.md#copy-directly-to-another-ssh-tab) to send them to another tab.

### Session tools

| Task | Where to find it |
| --- | --- |
| Open a local folder | **Session → Open local folder**. The Windows installer adds [Open in HopTerm](docs/compatibility.md#open-in-hopterm) to Explorer. Portable users can enable it in Settings. |
| Arrange and reopen tabs | **View** offers stacked, side-by-side, four-pane and detached terminals. [Saved workspaces](docs/workspace.md#named-workspaces) open fresh sessions. To reattach a running shell, enable [Keep shell running on server](docs/workspace.md#keep-a-remote-job-running) when connecting and choose **Resume workspace** on startup. |
| Monitor Linux over SSH | **View → Resource details** lets you pick a filesystem and network interface, check file handles and export [recent samples](docs/resources.md) to CSV. |
| Forward a port | **Tools → SSH tunnels** supports [local, reverse and SOCKS5 tunnels](docs/tunnels.md). Save a local preset to reopen manually. [Screenshot](design/tunnels.png) |
| Route this computer through a VPN | **Tools → WireGuard VPN** includes [Windows setup](docs/vpn.md#set-up-a-windows-client) and [gateway setup over SSH](docs/vpn.md#install-through-an-open-ssh-tab). The preview uses the signed 1.6.6 Linux package for the gateway helper. |
| Work across terminals | **Tools → Macros & broadcast** lets you review commands and target tabs before sending. [Terminal tools](docs/terminal.md) also cover highlighting, linked scrolling, transcripts and clipboard requests. |
| Navigate by keyboard | **Ctrl+Shift+F** searches terminal history. **F6** switches between the shell and Files. In Files, **Ctrl+L** edits the path, **Ctrl+F** filters and **F5** refreshes. |

## Save and restore

The [master passphrase](docs/security.md#choose-how-to-sign-in) is optional and recommended for saved SSH passwords. It requires at least eight characters. In **Settings → Security**, choose **Once per session** to unlock until you quit or lock manually. **No master password…** moves existing passwords to the system keychain after verifying your passphrase. You can also enter passwords each time.

**[Encrypted database sync](docs/backup.md#database-sync).** In **Tools → Sync & backups**, connect to PostgreSQL, MySQL or a MongoDB replica set. HopTerm finds `hopterm_sync` or creates it if the login has permission. Choose whether to include **all saved SSH passwords** with your profiles and appearance settings. Select **Start sync** and wait for **Synced** before wiping a device.

Edit synced profiles on one computer at a time. HopTerm uploads changes while it runs and pauses if another computer has written a newer revision. [After reinstalling](docs/backup.md#recover-after-a-reinstall), reconnect to the same database, review the profiles and choose **Restore & sync**. For vault protection, set up and unlock a master key before restoring SSH passwords. Without a vault, approved logins go into the system keychain. Recheck server fingerprints and reselect local private keys.

**Manual backup.** To select passwords individually, save a separate [encrypted file](docs/backup.md#make-a-local-backup-first) or use the [optional SSH backup service](docs/backup.md#set-up-a-private-backup-server).

## Connect an agent

The separate [MCP server](docs/mcp.md) starts with an empty host list. You can allow Linux health checks for named hosts and restarts of specific per-user systemd services. Each restart needs confirmation on your desktop. Agents have no vault access or general-purpose shell tool. Use `hopterm-mcp` from a portable archive or build it with `cargo build --release --locked -p hopterm-mcp`.

## Build from source

Install [stable Rust](https://rustup.rs/) and the [native build dependencies](docs/releases.md#build-the-desktop). Clone this repository or extract the [1.6.13 source ZIP](https://github.com/k4z-1337/Hopterm/archive/refs/tags/v1.6.13.zip). From the project root, run

```sh
cargo run --locked -p hopterm
```

For a newer development build, see [how to download CI artifacts](docs/releases.md#try-a-ci-build).

## Explore the design study

The separate [browser prototype](design/index.html) runs offline from an extracted checkout. Try `cd logs` at its simulated prompt. It never executes commands or sends files to a server. Browser downloads can create local copies. See the original [dark](design/terminal.png) and [light](design/explorer.png) studies.

## Contributing

First contribution? A reproducible bug report, a clearer setup step or a test on your OS is a good place to start. For code changes, fork the repository, make a branch and [open a pull request](https://github.com/k4z-1337/Hopterm/compare). Describe what changed, how you tested it and which operating system you used. Include a screenshot with sample data for visible UI changes.

Start with the [build and test guide](docs/releases.md). The [architecture](docs/architecture.md) maps the native app to its Rust crates. The [roadmap](docs/roadmap.md) lists planned improvements and manual checks you can help with.

```sh
cargo test --locked --workspace
cargo run --release --locked -p hopterm-resources --example measure
```

The benchmark measures parsing and calculations in [hopterm-resources](crates/hopterm-resources). [hopterm-transfers](crates/hopterm-transfers) checks the active session and folder before upload. The [SSH client](crates/hopterm-ssh) and [backup service](crates/hopterm-backup) have separate integration tests.

[Open an issue](https://github.com/k4z-1337/Hopterm/issues/new) with your OS, steps to reproduce, expected result and actual result. Use sample hostnames and files. Remove credentials, private keys, terminal history and identifying server details before posting.

## License

Use HopTerm under either the [MIT License](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
