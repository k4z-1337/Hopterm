# HopTerm Desktop 1.6.13

Download a single installer or portable archive from [GitHub Releases](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13). The desktop includes local and SSH sessions, a remote file explorer per SSH tab, Linux resource monitoring, tunnels, optional encrypted sync and a separate MCP executable.

**Publisher signing is unavailable in 1.6.13.** Windows setup and executables are unsigned. The macOS app has only an ad hoc signature and lacks notarization. If system policy blocks the app, [build from trusted source](releases.md#build-the-desktop).

For the optional [VPN preview](vpn.md), choose **Tools → WireGuard VPN → Set up VPN** in the Windows x64 desktop, use the Linux Debian package, or install the Mac disk image’s VPN kit. All clients need a Linux gateway. Installing the desktop alone leaves networking unchanged. VPN tools are managed separately from the desktop updater.

## Check a download

Download [SHA256SUMS](https://github.com/k4z-1337/Hopterm/releases/download/v1.6.13/SHA256SUMS) alongside the file. Compare all 64 hexadecimal characters for the exact filename. Stop if they differ. These hashes detect changes to the file. They cannot prove the identity of the publisher.

| System | Example command in your download directory |
| --- | --- |
| Windows PowerShell | `Get-FileHash .\hopterm-v1.6.13-x86_64-pc-windows-msvc-setup.exe -Algorithm SHA256` |
| Linux | `sha256sum hopterm-v1.6.13-x86_64-unknown-linux-gnu.deb` |
| macOS | `shasum -a 256 hopterm-v1.6.13-aarch64-apple-darwin.dmg` |

## Install and update

Close HopTerm and the optional MCP process before updating. Keep an [encrypted backup](backup.md) in a different location and save its recovery code separately. Choose one of the two formats for your platform.

| Platform | Install or upgrade | Portable option |
| --- | --- | --- |
| Windows x64 | Run the installer ending in `-setup.exe` as your own user. It creates **Start → HopTerm**. A newer setup replaces files in `%LOCALAPPDATA%\Programs\HopTerm`. Use Installed apps in Windows Settings to remove it. | Extract the ZIP to a new folder and run `hopterm.exe`. |
| Ubuntu 24.04 x64 | Run `sudo apt install ./filename.deb` with the downloaded package name. Launch HopTerm from the applications menu. Remove with `sudo apt remove hopterm`. | Extract the tarball and run `./hopterm`. Install the dependencies described in [Builds](releases.md). |
| macOS Apple Silicon or Intel | Open the matching DMG. Drag HopTerm.app into Applications and replace the older copy when prompted. Remove by moving the app to Trash. | Extract the tarball and open HopTerm.app. Copy the separate MCP executable only if needed. |

The app stores profiles, preferences and pending transfer paths in the operating system's user configuration directory, including when run from a portable archive. Installers leave these files and keychain entries in place. Keep your old portable copy until you've checked the new one. Only one process may write the workspace at once. Avoid running an older version against newer data.

If you disconnected sync on a release candidate and now see **Review**, open **Tools → Sync & backups**, choose **Disconnect** to clear a leftover login reference and reconnect if needed. Remote history stays intact.

## Windows Server and Remote Desktop

If 1.6.3 opens but becomes slow to respond on Remote Desktop, install 1.6.4 or later. The rendering changes apply automatically, including on a local tab. If the window is too slow to use the updater, run the installer under the same Windows account. Keep your existing settings.

In a Remote Desktop session, 1.6.4 draws the window on the CPU and copies only the changed parts through Windows GDI. Remote Desktop then transmits a button highlight instead of the whole window. The same path is used when you force software rendering. Remote and software-rendered sessions also skip dialog dimming, shadows and animations. Separate terminal windows are drawn the same way, each with its own changed-pixel updates. In 1.6.4 to 1.6.10 they were unavailable with GDI drawing and the terminal stayed in its tab.

Use Windows x64 with a graphical desktop. On Windows Server, choose **Desktop Experience**. HopTerm requires the Microsoft Visual C++ x64 runtime. If Windows reports a missing `VCRUNTIME140.dll`, install or repair the [Microsoft Visual C++ x64 Redistributable](https://aka.ms/vc14/vc_redist.x64.exe).

If HopTerm 1.6.1 or 1.6.2 closes without a window or reports that OpenGL 2.0 is required, [download 1.6.13](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13) manually. Run Setup as the same user or extract the ZIP to a fresh folder. Keep your workspace, profiles and vault intact.

Remote Desktop sessions try GDI first, then Direct3D 12, Microsoft WARP and OpenGL. Local Windows sessions try OpenGL first, then Direct3D 12 and WARP. To force software rendering for one launch, open PowerShell in a fresh window and run the following commands. HopTerm tries GDI and then WARP. For a portable copy, replace the last line with the path to your extracted `hopterm.exe`.

```powershell
$env:HOPTERM_SOFTWARE_RENDERING = "1"
& "$env:LOCALAPPDATA\Programs\HopTerm\hopterm.exe"
```

Close that PowerShell window to discard the override. If window initialization still fails, record the text in the Windows dialog and whether you were using Remote Desktop.

These variables help with diagnosis. Set them the same way for one launch.

| Variable | Effect |
| --- | --- |
| `HOPTERM_RENDERER` | `gdi`, `d3d`, `warp` or `opengl` tries only that renderer, with no fallback. |
| `HOPTERM_LEAN_UI` | `1` turns off dialog dimming, shadows and animations. `0` keeps them, even over Remote Desktop. |
| `HOPTERM_FRAME_LOG` | A file path. With GDI drawing, HopTerm appends the time each frame took and how many pixels changed. The file contains no terminal text. |

## Automatic updates

**HopTerm 1.6.11 and older can’t update themselves to 1.6.13.** The project moved to [github.com/k4z-1337/Hopterm](https://github.com/k4z-1337/Hopterm), and those versions still look for updates at the old address. They report that they couldn’t reach GitHub. [Download 1.6.13](https://github.com/k4z-1337/Hopterm/releases/tag/v1.6.13) and install it once. Your workspace, profiles and vault stay in place.

Automatic updates work from 1.6.12 onward. HopTerm checks GitHub Releases in the background for a newer stable version, normally once a day. **Help → Check for updates** checks on demand. Click the update notice in the menu bar for the changelog and installation status. **Help → What’s new** shows the current version’s notes offline.

A verified download waits for your normal quit. HopTerm never closes a session to update. Quit after transfers finish and relaunch to see the new version. Turning off **Settings → General → Automatically update from GitHub** cancels a pending upgrade and stops automatic network requests. You can still check manually. That setting stays on this device.

| Installation | Upgrade behavior |
| --- | --- |
| Windows x64 setup or extracted ZIP | Updates the packaged binaries and notices in place. Keeps your Explorer shortcut preference. |
| Linux x64 portable archive | Updates an intact user-owned, writable installation. |
| Linux system package | Offers the matching `.deb`. Install it with your package manager. |
| Mac app | Updates a writable, standard HopTerm.app matching the installed architecture. An Intel build running under Rosetta stays Intel. Copy the app off the disk image first. |

Read-only, customized and unsupported layouts may require a manual upgrade. The desktop updater checks a [signed manifest](security.md#update-verification) and runs without administrator privileges. It leaves system VPN tools alone. On Windows, disconnect and use [Refresh tools](vpn.md#set-up-a-windows-client) separately with administrator approval. A newly published release may appear before its signature is ready. If verification fails, check again later. For the latest bundled guides and screenshots, use a fresh archive or the online documentation.

If Windows loses power during replacement, keep any `.hopterm-previous` folder until you have a working copy. If HopTerm fails to open, reinstall a verified setup or extract the complete verified portable ZIP to a fresh directory. Your workspace is stored separately.

## Name a host

In **Session → New SSH connection**, type a name such as “Build server” beside the connection details. Keep **Save connection profile** checked to reuse it. Choose **Save only** to save the profile without connecting, or connect to start a session. Leaving **Name** empty uses the host address.

In **Hosts**, right-click a saved host or click its three-dot menu, choose **Rename host…**, type a new name and press Enter. Esc cancels. SSH and SFTP tabs for that profile update without reconnecting. Names are searchable labels. The address, login, jump host and trusted server fingerprint remain unchanged. Hover over a saved host to check its real endpoint.

## Open in HopTerm

On Windows, right-click the desktop, a drive, a folder or the background inside a folder. Choose **Open in HopTerm**. On Windows 11, look under [Show more options](https://support.microsoft.com/en-us/windows/experience/fileexplorer/file-explorer-in-windows) if the shortcut is missing.

- **Setup** adds the shortcut for your Windows account. Removing HopTerm removes the entries that still point to that installation.
- **Portable ZIP** users can check **Settings → General → Open in HopTerm** to install it. Clear the checkbox before deleting the portable app. If you move the app, enable the shortcut from its new location. The last copy you enable handles the menu. Choose a local installation path without a percent sign.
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

### PuTTY on Windows

Open **Session → Import SSH hosts…** and choose **Preview PuTTY**. If several sessions have no saved username, type a login in **Login for blank PuTTY usernames** first. Review names, accounts and ports, then choose **Import hosts**. Imported entries appear in the **PuTTY** group and ask for a password on first use. Edit a host to choose a different login method.

HopTerm reads the session names and five values from the current account’s [PuTTY session keys](https://www.puttyssh.org/0.83/htmldoc/AppendixA.html). These are `Protocol`, `ProxyMethod`, `HostName`, `UserName` and `PortNumber`. It skips duplicates, defaults, non-SSH sessions, proxied connections, ambiguous accounts and records with missing or invalid metadata. A session with a registry value larger than 8 KiB is also skipped. No key paths, passwords, startup commands or trust records are copied. The original sessions stay untouched.

## Organize saved hosts

Right-click a folder in the sidebar or use its **…** button. When the sidebar is filtered, only matching hosts start checked. The review shows every host in the folder so you can change the selection.

- **Move or rename group…** moves checked hosts to a new or existing group. Choose **Select all** to rename the whole folder. Clear the destination to return hosts to **Saved hosts**. Names are case sensitive. The change saves in one operation and keeps existing logins.
- **Open group in tabs…** shows the selected account, endpoint and any required jump host. Choose **Open tabs** to start independent SSH sessions. Group launches allow up to 32 total tabs in the window. Start required jump hosts first. Verify unfamiliar host keys separately. If a tab needs a password, master key or another login step, choose **Reconnect** on that tab.

## Shells and installed clients

Choose **Session → Shells & other clients**. HopTerm checks standard installation paths and shows the executable before launch. Terminal programs run in a tab with arguments passed directly to the program. Graphical clients open separate windows. Each installed program uses its own settings, trust records and authentication. HopTerm passes no vault password or key. Verify the destination in that client.

| Task | Windows | Linux and macOS |
| --- | --- | --- |
| Local shell options | PowerShell 7, Command Prompt, WSL default distribution | Bash, Zsh, Fish |
| Remote desktop | [Microsoft Remote Desktop](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/mstsc) | FreeRDP `xfreerdp` or `xfreerdp3`, with an X display |
| VNC | [TigerVNC](https://tigervnc.org/doc/vncviewer.html) | TigerVNC |
| X11 | [OpenSSH](https://man.openbsd.org/ssh.1) with X11 support and a configured local X server | OpenSSH with X11 support and a configured local X server |
| Serial | PuTTY, e.g. `COM3` | GNU Screen, e.g. `/dev/ttyUSB0` |
| Additional terminal programs | Telnet | Mosh, Telnet, FTP or implicit FTPS through lftp |

Install clients separately. Availability depends on build options and host configuration. Prefer native SSH and SFTP for saved logins, file browsing, verified jump hosts and live graphs. Telnet and ordinary FTP expose credentials and traffic. HopTerm requires confirmation for those protocols.

## Known limits

- [Transfer recovery](transfers.md#pause-and-resume-files) applies to individual regular files, including multiple selections. A download needs a server modification time. Folder trees, temporary downloads and copies between servers must restart. Incomplete files use space on the receiving device.
- If the server identifies itself as Windows OpenSSH, HopTerm uses the account’s default shell and skips Bash integration and Linux monitoring. On other servers without a POSIX shell, turn off Bash integration in the connection editor.
- Bash integration or a compatible OSC 7 prompt is needed for directory following. Linux hosts provide supported resource readings. For keyboard-interactive authentication and jumps through open SSH tabs, see [SSH sign-in and jump hosts](security.md#ssh-sign-in-and-jump-hosts). Interactive second factors must use keyboard-interactive prompts.
- Native outgoing drag uses a staged copy on Windows, macOS and supported Wayland desktops. Use **Copy file** or **Download** on X11. The terminal relies on platform fonts. Text rendering, keyboard layouts and accessibility support need more hardware testing.
- The vault protects saved passwords. Profile metadata, transfer paths, logs in scrollback and temporary downloaded files can remain readable to your OS account. Database sync is automatic once configured. Separate encrypted file backups are manual. The agent policy is separate from the app.
- Before using production credentials, complete an independent security review, test sleep and screen lock on each target, and verify a backup restore on a clean computer. The [roadmap](roadmap.md) lists manual acceptance tests. Automated builds cannot establish every desktop gesture or signing requirement.
