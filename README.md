<p align="center">
  <img src="design/hopterm.png" alt="HopTerm frog with a terminal prompt" width="88" height="88">
</p>

<h1 align="center">HopTerm</h1>
<p align="center"><strong>Many hosts. One terminal.</strong><br>Windows · macOS · Linux</p>
<p align="center">
  <a href="https://github.com/mclol0/Hopterm/actions/workflows/ci.yml"><img src="https://github.com/mclol0/Hopterm/actions/workflows/ci.yml/badge.svg" alt="Build and test status"></a>
  &nbsp; <a href="docs/roadmap.md">Roadmap</a> · <a href="docs/mobaxterm.md">Feature research</a> · <a href="docs/architecture.md">Rust architecture</a>
</p>

HopTerm is an open-source Rust terminal for working with several servers at once. Open a local shell or a pair of SSH sessions, check which host is busy and pull a log from the current directory without leaving the terminal.

**Desktop alpha** · Try it with disposable accounts and files. The [security model](docs/security.md) and recovery flow still need independent review. CI produces development snapshots. There is no signed installer or stable release yet.

![Two live SSH panes with a single server folder and CPU, memory, disk and network graphs](design/desktop.png)

*Windows desktop smoke test using two connections to a disposable SSH server. The active pane controls the explorer and graphs. The test server supplies sample metrics.*

## Run the desktop app

Install [stable Rust](https://rustup.rs/) and the [native build dependencies](docs/releases.md#build-the-desktop). Clone the repository or extract the [source ZIP](https://github.com/mclol0/Hopterm/archive/refs/heads/main.zip). From the project root, run

```sh
cargo run --locked -p hopterm
```

Prefer a prebuilt copy? Choose a successful [CI run](https://github.com/mclol0/Hopterm/actions/workflows/ci.yml) for a commit you trust and download the `native-…` artifact matching your system. Extract the archive inside it. [Builds and releases](docs/releases.md) covers Windows x64, Linux x64, Apple Silicon and Intel Mac builds.

## Try two sessions

1. **Open a shell.** Work locally without a network or add an SSH profile. Connect with a password, key file or the first identity in your OpenSSH agent. Compare the SSH fingerprint with a trusted source before accepting it. Open another tab or split the view.
2. **Watch the host.** On a Linux server, [live resources](docs/resources.md) reads CPU, memory, root filesystem usage and network rates over the existing SSH connection. The readings belong to the SSH tab even if you run another `ssh` inside that shell.
3. **Follow the shell.** With Bash integration enabled, change directories in the terminal. The single [remote file explorer](docs/transfers.md) follows each tab independently. Open a folder manually to pin it. Check **Follow terminal** to catch up.
4. **Move a file.** Drop local files or folders into Files, or focus the list and paste copied files with Ctrl+V or ⌘V. Check the destination before uploading. Use **Download** to save locally or **Copy file** to stage a copy for the OS file manager. Outgoing drag uses staged copies on Windows, macOS and supported Wayland desktops. On X11, use Copy file or Download. Native file dialogs are the fallback when a gesture is unavailable.
5. **Choose what to save.** Enter passwords each time, explicitly use the OS credential store or set up the [optional master-password vault](crates/hopterm-vault). We strongly recommend a master password for saved credentials. The [backup guide](docs/backup.md) covers encrypted files and a self-hosted SQLite service reached through an SSH tunnel. Passwords are opt-in per profile.

## Connect an agent

Build `cargo build --release --locked -p hopterm-mcp` or use the separate binary in a CI archive. The [MCP setup guide](docs/mcp.md) explains how to approve host aliases, Linux health checks and individual systemd services. The default list is empty. The agent has no vault access or general-purpose shell tool.

## Explore the design study

These images show the separate **browser prototype**. Open [design/index.html](design/index.html) from an extracted checkout to explore the layout offline.

![Dark design study with one remote file explorer beside the terminal and live resource graphs](design/terminal.png)

In the simulated prompt, try `cd logs` and `cd ..`. Pin a folder, switch hosts or try the light theme. The preview keeps selected file references in the browser and can create local downloads. It never executes shell commands, requests credentials or sends files to a server.

![Pinned remote path in the light design study while the shell changes directory](design/explorer.png)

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
