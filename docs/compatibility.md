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

## Open in HopTerm

On Windows, right-click the desktop, a drive, a folder or the background inside a folder. Choose **Open in HopTerm**. On Windows 11, look under [Show more options](https://support.microsoft.com/en-us/windows/experience/fileexplorer/file-explorer-in-windows) if the shortcut is missing.

- **Setup** adds the shortcut for your Windows account. Removing HopTerm removes the entries that still point to that installation.
- **Portable ZIP** users can check **Settings → File Explorer → Open in HopTerm** to install it. Clear the checkbox before deleting the portable app. If you move the app, enable the shortcut from its new location. The last copy you enable handles the menu. Choose a local installation path without a percent sign.
- **Keyboard** users can press Ctrl+Shift+O (⌘+Shift+O on macOS) or choose **Session → Open local folder…** on any desktop platform. From the command line, use `hopterm --working-directory` followed by one quoted absolute folder path.

HopTerm starts a local shell in that folder. If your workspace is already open, the shell gets a new tab alongside your SSH sessions. Close any open dialog and try again if the window is busy. Right-click a local folder tab to **Copy starting folder** or duplicate it. A duplicate starts in the original folder even if you have since changed directories.

Use an existing local folder. Explorer launches reject UNC paths, device paths and symbolic links as the selected folder. HopTerm resolves the desktop through Windows, including a desktop moved to another local folder. The shortcut setting stays on this computer.

![File Explorer option in Windows Settings](../design/explorer-settings.png)

## Import SSH hosts

Choose **Session → Import SSH hosts… → Choose CSV…**. Preview the hosts and skipped count before importing. No connection is opened. The original profiles, credentials and trusted keys stay in place.

Use a UTF-8 CSV file with one header and one record per line. Only `host` and `user` are required. The name defaults to the hostname and the port defaults to 22.

```csv
name,host,user,port,group
Build,build.example.org,alex,22,Engineering
Logs,logs.example.org,alex,2222,Operations
```

The [Mobatek CSV example](https://blog.mobatek.net/post/mobaxterm-import-csv/) uses `Session type,Remote Host,Username,Port`. Only SSH rows are supported. Remove other session types, passwords, commands, key paths, fingerprint columns and unrelated fields before importing. Never put secrets into a CSV. HopTerm rejects the whole file if a record is invalid. A matching name or host and port skips that row, even with a different username. Use files up to 4 MiB and 10,000 data lines. The workspace holds up to 4,096 saved profiles.

## Known limits

- Upload recovery applies to regular files submitted individually or as a multiple-file selection. A folder tree, download or temporary clipboard copy has to start again. Verifying a large partial can take time because HopTerm reads back the saved bytes. A partial left after an interruption consumes space on the server. See [Resume an upload](transfers.md#resume-an-upload).
- Bash integration or a compatible OSC 7 prompt is needed for directory following. Linux hosts provide supported resource readings. The SSH agent option tries its first identity. Interactive multi-factor prompts remain unsupported.
- Native outgoing drag uses a staged copy on Windows, macOS and supported Wayland desktops. Use **Copy file** or **Download** on X11. The terminal relies on platform fonts. Text rendering, keyboard layouts and accessibility support need more hardware testing.
- The vault protects saved passwords. Profile metadata, upload paths, logs in scrollback and temporary downloaded files can remain readable to your OS account. Backups are manual. The agent policy is separate from the app.
- Before using production credentials, complete an independent security review, test sleep and screen lock on each target, and verify a backup restore on a clean computer. The [roadmap](roadmap.md) lists manual acceptance tests. Automated builds cannot establish every desktop gesture or signing requirement.
