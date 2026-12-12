# HopTerm Desktop 1.0 release candidate

The candidate includes SSH, local shells, one SFTP browser per SSH tab, Linux resources, an optional vault, encrypted backups and a separate MCP executable. Check the exact commit on [Actions](https://github.com/mclol0/Hopterm/actions/workflows/ci.yml) before downloading. The [release checklist](releases.md) tracks the remaining steps for general availability.

## Install and update

Close HopTerm and the optional MCP process before updating. Keep an [encrypted backup](backup.md) in a different location and save its recovery code separately. Extract the GitHub download first. Choose one of the two formats for your platform.

| Platform | Install or upgrade | Portable option |
| --- | --- | --- |
| Windows x64 | Run the installer ending in `-setup.exe` as your own user. It creates **Start → HopTerm**. A newer setup replaces files in `%LOCALAPPDATA%\Programs\HopTerm`. Use Installed apps in Windows Settings to remove it. | Extract the inner ZIP to a new folder and run `hopterm.exe`. |
| Ubuntu 24.04 x64 | Run `sudo apt install ./filename.deb` with the downloaded package name. Launch HopTerm from the applications menu. Remove with `sudo apt remove hopterm`. | Extract the tarball and run `./hopterm`. Install the dependencies described in [Builds](releases.md). |
| macOS Apple Silicon or Intel | Open the matching DMG. Drag HopTerm.app into Applications and replace the older copy when prompted. Remove by moving the app to Trash. | Extract the tarball and open HopTerm.app. Copy the separate MCP executable only if needed. |

These builds have no publisher signature or notarization. If your platform blocks one, use a trusted checkout and [build locally](releases.md). Compare the SHA-256 of the inner archive or installer with its entry in the accompanying `.sha256` file. These checksums detect accidental damage. They cannot prove who published the package.

The app stores profiles, preferences and pending upload paths in the operating system's user configuration directory, including when run from a portable archive. Installers leave these files and keychain entries in place. Keep your old portable copy until you've checked the new one. Only one process may write the workspace at once. Avoid running an older version against newer data.

## Known limits

- Upload recovery applies to regular files submitted individually or as a multiple-file selection. A folder tree, download or temporary clipboard copy has to start again. Verifying a large partial can take time because HopTerm reads back the saved bytes. A partial left after an interruption consumes space on the server. See [Resume an upload](transfers.md#resume-an-upload).
- Bash integration or a compatible OSC 7 prompt is needed for directory following. Linux hosts provide supported resource readings. The SSH agent option tries its first identity. Interactive multi-factor prompts remain unsupported.
- Native outgoing drag uses a staged copy on Windows, macOS and supported Wayland desktops. Use **Copy file** or **Download** on X11. The terminal relies on platform fonts. Text rendering, keyboard layouts and accessibility support need more hardware testing.
- The vault protects saved passwords. Profile metadata, upload paths, logs in scrollback and temporary downloaded files can remain readable to your OS account. Backups are manual. The agent policy is separate from the app.
- Before using production credentials, complete an independent security review, test sleep and screen lock on each target, and verify a backup restore on a clean computer. The [roadmap](roadmap.md) lists manual acceptance tests. Automated builds cannot establish every desktop gesture or signing requirement.
