<p align="center">
  <img src="design/hopterm.png" alt="HopTerm frog with a terminal prompt" width="88" height="88">
</p>

<h1 align="center">HopTerm</h1>
<p align="center"><strong>Many hosts. One terminal.</strong><br>Windows · macOS · Linux</p>
<p align="center">
  <a href="https://github.com/mclol0/Hopterm/actions/workflows/ci.yml"><img src="https://github.com/mclol0/Hopterm/actions/workflows/ci.yml/badge.svg" alt="Build and test status"></a>
  &nbsp; <a href="docs/roadmap.md">Roadmap</a> · <a href="docs/mobaxterm.md">Feature research</a> · <a href="docs/architecture.md">Rust architecture</a>
</p>

HopTerm is an open-source desktop terminal project for people who work across several servers. Open a host, inspect its load and copy a file without losing your place in the shell.

**Early development.** Try the offline workspace below or build the [read-only MCP server](docs/mcp.md). The Rust libraries already cover resource calculations, transfer destinations and an optional master-password vault. The native terminal, SFTP transport and backup service are still planned. There is no desktop download yet.

![Dark workspace with one remote file explorer beside the terminal and live resource graphs](design/terminal.png)

## Try the workspace

Download the [source ZIP](https://github.com/mclol0/Hopterm/archive/refs/heads/main.zip) and extract it, or clone the repository. Open [design/index.html](design/index.html) from the extracted folder in a browser. No server or dependencies are required.

- **Follow the terminal.** Type `cd logs` in the sample prompt, then `cd ..`. The server folder follows each session by default. Uncheck **Follow terminal** or open a folder manually to pin it. Recheck it to catch up. The prompt simulates navigation and never executes system commands.
- **Try a file.** Drop a test file or folder from your desktop onto the file list. Or focus the list and paste copied files with Ctrl+V or ⌘V. Select a file to drag it out or choose **Download**. Browser and OS support varies. **Upload** and **Download** work without drag or clipboard support.
- **Switch machines.** Choose **Hosts** or press `/` outside the prompt. Split the terminal and click either side. The file path and resource strip follow the focused server.
- **Change the look.** Dark is the default. Click **Light** in the menu bar or pick **Classic** in Settings. The browser remembers your theme if local storage is available.
- **Review password choices.** Open **Settings → Saved passwords**. A master password is recommended for saving passwords and entirely optional. The preview never requests credentials.

The preview holds selected file references in the browser and simulates upload progress. Nothing goes to a server. Reload to clear the session. Downloads create local copies through your browser.

![Pinned remote path in the light theme while the shell changes directory](design/explorer.png)

## Connect an agent

Build `cargo build --release --locked -p hopterm-mcp` and follow the [MCP setup guide](docs/mcp.md). The local server starts with no approved hosts. An operator can allow Linux health checks and selected systemd service lookups over SSH. Tools accept aliases and return a small set of fields. They have no vault or arbitrary shell access.

## Run the Rust code

Install [stable Rust](https://rustup.rs/) and run these commands from the checkout.

```sh
cargo test --locked --workspace
cargo run --release --locked -p hopterm-resources --example measure
```

[hopterm-resources](crates/hopterm-resources) has no external dependencies. It calculates CPU, RAM, disk usage and network rates from Linux samples. Tests exercise counter resets, invalid input, missing values and interface changes. Linux also reads its own kernel counters. The example measures parsing and calculation in memory.

[hopterm-transfers](crates/hopterm-transfers) binds a pending drop, paste or file picker to the verified session and folder. [hopterm-vault](crates/hopterm-vault) encrypts password records and checks their account and server binding. The vault still needs independent review and desktop integration. Use synthetic credentials only. See [security and stability](docs/security.md).

## What comes next

| Work | What we want people to be able to do |
| --- | --- |
| [Native terminal](docs/architecture.md) | Open a local shell offline. Connect over SSH, verify the host and switch tabs without dropping input. |
| [Live resources](docs/resources.md) | Read CPU, RAM, root disk and network rates for the focused SSH host. Pause collection when hidden. |
| [File explorer](docs/transfers.md) | Transfer files and folders both ways, see the destination before dropping and recover safely from interruptions. |
| [Optional backups](docs/backup.md) | Run a small service on a private server. Restore encrypted settings, host profiles and selected passwords on a new computer. |

The [feature inventory](docs/mobaxterm.md) maps 57 MobaXterm workflows to HopTerm priorities. The [roadmap](docs/roadmap.md) sets out what must work before each release. The desktop will be written in Rust. The browser study stays separate from the application.

## Contributing

Start with the [build and test guide](docs/releases.md). CI targets Windows x64, Linux x64 and both Apple Silicon and Intel Macs. Future prereleases go through a manual draft and a clean-machine review.

[Open an issue](https://github.com/mclol0/Hopterm/issues/new) with your OS, steps to reproduce, expected result and actual result. Use sample hostnames and files. Remove credentials, private keys, terminal history and identifying server details before posting.

## License

Use HopTerm under either the [MIT License](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
