<p align="center">
  <img src="design/hopterm.png" alt="HopTerm frog with a terminal prompt" width="88" height="88">
</p>

<h1 align="center">HopTerm</h1>
<p align="center"><strong>Many hosts. One terminal.</strong><br>Windows · macOS · Linux</p>
<p align="center">
  <a href="https://github.com/mclol0/Hopterm/actions/workflows/ci.yml"><img src="https://github.com/mclol0/Hopterm/actions/workflows/ci.yml/badge.svg" alt="Build and test status"></a>
  &nbsp; <a href="docs/roadmap.md">Roadmap</a> · <a href="docs/mobaxterm.md">MobaXterm comparison</a> · <a href="docs/architecture.md">Rust architecture</a>
</p>

HopTerm is an open-source Rust terminal for Windows, macOS and Linux. Open a local shell or connect over SSH. The remote file explorer follows your working directory, and the graphs show the load on the server you're using.

![HopTerm on Windows with an SSH terminal, the server’s current folder and live resource charts](design/desktop.png)

*Native Windows app connected to a disposable SSH test server with sample files and metrics.* [Light theme](design/light.png) · [Split view](design/split.png) · [New connection](design/editor.png)

## [Download HopTerm 1.1.0](https://github.com/mclol0/Hopterm/releases/tag/v1.1.0)

| System | Install | Portable |
| --- | --- | --- |
| Windows x64 | [Setup](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-x86_64-pc-windows-msvc-setup.exe) | [ZIP](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-x86_64-pc-windows-msvc.zip) |
| Ubuntu 24.04 x64 | [Debian package](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-x86_64-unknown-linux-gnu.deb) | [tar.gz](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-x86_64-unknown-linux-gnu.tar.gz) |
| Mac with Apple silicon | [Disk image](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-aarch64-apple-darwin.dmg) | [tar.gz](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-aarch64-apple-darwin.tar.gz) |
| Intel Mac | [Disk image](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-x86_64-apple-darwin.dmg) | [tar.gz](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/hopterm-v1.1.0-x86_64-apple-darwin.tar.gz) |

**Unsigned downloads.** The packages have no publisher signature. The Mac app has an ad hoc signature and lacks notarization. Your system may block it. [Check the SHA-256 hashes](https://github.com/mclol0/Hopterm/releases/download/v1.1.0/SHA256SUMS) and read [installation, upgrades and known limits](docs/compatibility.md). A checksum alone cannot prove who published a file.

The [security model](docs/security.md) still needs independent review. Test recovery with disposable accounts and keep a separate encrypted backup before relying on sync.

## Run the desktop app

Install [stable Rust](https://rustup.rs/) and the [native build dependencies](docs/releases.md#build-the-desktop). Clone the repository or extract the [source ZIP](https://github.com/mclol0/Hopterm/archive/refs/tags/v1.1.0.zip). From the project root, run

```sh
cargo run --locked -p hopterm
```

Prefer a prebuilt copy? Choose a successful [CI run](https://github.com/mclol0/Hopterm/actions/workflows/ci.yml) for a commit you trust and download the `native-…` artifact matching your system. Extract the archive inside it. [Builds and releases](docs/releases.md) covers Windows x64, Linux x64, Apple Silicon and Intel Mac builds.

## Try it

**Open a folder.** Right-click the desktop, a folder, empty space inside a folder or a drive in Windows and choose **Open in HopTerm**. Setup adds the shortcut automatically. Portable users can enable it in **Settings → File Explorer**. On any platform, **Session → Open local folder…** opens a local shell in a new tab. [Shortcuts and setup](docs/compatibility.md#open-in-hopterm)

**Connect.** Choose **Session → New SSH connection**. Use a password, a key file, an identity from your OpenSSH agent or interactive SSH prompts. Select an open, verified session as a jump host when needed. Verify the fingerprint with a trusted source before accepting it. Press **Ctrl+K** to search commands, saved hosts and open tabs. On macOS, use ⌘ in place of Ctrl for these shortcuts.

**Reconnect.** Double-click a saved host or select it and press Enter. Right-click for editing, duplication, address copying and **Open SFTP only**. If you used 1.0.0 and saw “SSH channel request refused”, try the updated build. If the login was never saved, choose **Password → Vault → Connect & save** once. After that, unlock with your [master passphrase](docs/security.md) when prompted.

**Arrange terminals.** Open **View** for side-by-side, stacked and four-pane views or detach a terminal to a second display. **Session → Saved workspaces** saves a set of folders, tabs and panes. For highlighting, transcripts and reviewed input across tabs, see [terminal tools](docs/terminal.md).

**Use a service over SSH.** Open **Tools → SSH tunnels**, choose a session, set a destination and select **Start tunnel**. Leave the local port blank to pick a free port. **Copy address** gives you the address for your application. [Local and reverse tunnels](docs/tunnels.md) · [Screenshot](design/tunnels.png)

**Bring existing hosts.** Choose **Session → Import SSH hosts…** to preview a [CSV file or Windows PuTTY sessions](docs/compatibility.md#import-ssh-hosts). HopTerm skips duplicate names and endpoints. Keep passwords and keys out of the file.

**Compare two servers.** Open another tab and press **Ctrl+Shift+D** to split the view. Click either pane to switch the [live resources](docs/resources.md) and file list. On Linux hosts you can see CPU, memory, root filesystem usage and network rates. To find a line in terminal history, press **Ctrl+Shift+F**. Enter moves to an older match, Shift+Enter to a newer one.

**Fetch or upload a file.** With Bash integration enabled, try `cd` in the shell. The [remote explorer](docs/transfers.md) follows that tab. Browse manually to pin a folder and recheck **Follow terminal** to catch up. Drag in local files or folders, or click the list and paste copied files with Ctrl+V. Review the destination before uploading. Use **Download** everywhere or drag out a staged copy on Windows, macOS and supported Wayland desktops.

**Edit on the server.** Select a small UTF-8 file and press F4, then Ctrl+S to save. Use Alt+Enter for permissions. Choose **Compare** to review folder differences between SSH sessions. [File operations and safety limits](docs/transfers.md)

**Copy between SSH tabs.** Select files in the server explorer and right-click **Copy to server…**. Check the other tab and destination folder, then copy. HopTerm streams the files through memory and refreshes the destination. [See the confirmation](design/copy-to-server.png)

**Keep remote work alive.** If a server has tmux, select **Keep shell running on server** when connecting. Quit with the tab open. On your next launch, choose **Resume workspace** to reattach that shell and restore your panes. [Requirements and recovery](docs/workspace.md)

**Pick up an interrupted upload.** Leave recovery checked when you approve an upload. Reopen HopTerm, reconnect to the same server and choose **Resume**. HopTerm compares the partial file against the local source before sending the remaining bytes. **Later** keeps the item in **Tools → Transfers**. [See recovery limits](docs/transfers.md#resume-an-upload).

**Stay on the keyboard.** F6 switches between Files and the SSH shell. Use the arrows to select an item, Enter to open it, Ctrl+L to edit the path, Ctrl+F to filter and F5 to refresh. Ctrl+Shift+Tab selects the previous tab.

## Save and restore

Passwords are optional. We recommend the [master-password vault](crates/hopterm-vault) if you save them. You can also explicitly choose the OS keychain or enter a password each time.

**Sync and recover.** In **Tools → Sync & backups**, choose PostgreSQL, MySQL or MongoDB. Enter a database server, username and password. HopTerm finds or creates `hopterm_sync`. Choose whether to include saved SSH passwords, then select **Start sync**. Changes to appearance and saved hosts sync automatically. After reinstalling, enter the same login, review the profiles and choose **Restore & sync**. [Setup, permissions and recovery](docs/backup.md#database-sync) · [Desktop screenshot](design/sync.png)

You can also keep a separate [encrypted file](docs/backup.md#make-a-local-backup-first) or use the optional SSH backup service through **Manual backup…**.

## Connect an agent

Build `cargo build --release --locked -p hopterm-mcp` or use the separate binary in a portable archive. The [MCP setup guide](docs/mcp.md) explains how to approve host aliases, Linux health checks and individual systemd services. The default list is empty. The agent has no vault access or general-purpose shell tool. An operator can opt in to restarts of specific per-user services. Each restart needs a separate confirmation on the operator’s desktop.

## Explore the design study

The separate [browser prototype](design/index.html) runs offline from an extracted checkout. Try `cd logs` at its simulated prompt. It never executes commands or sends files to a server. Browser downloads can create local copies. See the original [dark](design/terminal.png) and [light](design/explorer.png) studies.

## Contributing

Start with the [build and test guide](docs/releases.md). The [architecture](docs/architecture.md) maps the native app to its Rust crates. The [feature inventory](docs/mobaxterm.md) compares 57 MobaXterm workflows and the [roadmap](docs/roadmap.md) lists the next release checks.

```sh
cargo test --locked --workspace
cargo run --release --locked -p hopterm-resources --example measure
```

The benchmark measures parsing and calculations in [hopterm-resources](crates/hopterm-resources). [hopterm-transfers](crates/hopterm-transfers) checks the active session and folder before upload. The [SSH client](crates/hopterm-ssh) and [backup service](crates/hopterm-backup) have separate integration tests.

[Open an issue](https://github.com/mclol0/Hopterm/issues/new) with your OS, steps to reproduce, expected result and actual result. Use sample hostnames and files. Remove credentials, private keys, terminal history and identifying server details before posting.

## License

Use HopTerm under either the [MIT License](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
