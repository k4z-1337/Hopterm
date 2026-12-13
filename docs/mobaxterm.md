# HopTerm 1.0.0 and MobaXterm

**12 December 2026** · Compared the 1.0.0 desktop source with Mobatek’s [feature list](https://mobaxterm.mobatek.net/features.html), [manual](https://mobaxterm.mobatek.net/documentation.html) and [MobaXterm 26.7 release notes](https://mobaxterm.mobatek.net/download-home-edition.html). This comparison covers built-in workflows. Programs you run yourself inside a shell are separate. See [release checks](releases.md) for outstanding desktop tests.

**If you mainly use SSH, SFTP and live server graphs**, you can do that work in one HopTerm tab. If you depend on a jump host, interactive MFA, remote desktop, X11 or a remote editor, check the gaps below before switching.

## Available in 1.0.0

| Task | How it works in HopTerm |
| --- | --- |
| Connect to an SSH host | Connect once or save a profile. Group, search, edit and remove saved hosts. Check the host fingerprint before trusting it. Changed keys block login. |
| Save passwords | Choose a [master password](security.md), use the OS credential store or enter the password each time. The master password is optional. |
| Import SSH hosts | Preview a [CSV file](compatibility.md#import-ssh-hosts) and skip duplicate names and endpoints. Import SSH metadata only. |
| Work across sessions | Open, duplicate, switch and reconnect tabs. Search tabs and hosts in the command palette. The file browser and graphs follow the focused SSH tab. |
| Resume work | [Workspace recovery](workspace.md) can reopen saved sessions and split panes. Opt-in tmux tabs can reattach an existing server process. |
| Copy between servers | [Copy to server](transfers.md#copy-directly-to-another-ssh-tab) streams regular files across two authenticated SSH tabs, without a local staging file. |
| Work in a terminal | Use UTF-8, ANSI colors, mouse input, selection, copy and scrollback search. Review multiline pastes. Switch between Dark, Light and Classic blue and adjust the font size. |
| Open a local folder | Use **Session → Open local folder…** or `hopterm --working-directory`. On Windows, [Open in HopTerm](compatibility.md#open-in-hopterm) works from the desktop, drives, folders and folder backgrounds. An existing workspace receives a new tab. |
| Install or run from an archive | Choose Windows setup, a macOS disk image, an Ubuntu package or a [portable archive](compatibility.md). Portable builds still store settings in the user’s configuration directory. |

## Partial support

| Workflow | Available | Missing or limited |
| --- | --- | --- |
| SSH authentication | Password, private key with optional passphrase, or OpenSSH agent | Only the first agent identity is tried. No keyboard-interactive MFA, agent forwarding, built-in key generator, GSSAPI/Kerberos or Windows Hello prompt. |
| Local shells and layout | Windows PowerShell or the Unix login shell. Two tabs side by side. | No shell profile picker for WSL or cmd, stacked or four-pane layouts, detachable tabs or global popup terminal. |
| [Live resources](resources.md) | Linux over SSH. CPU, RAM, disk usage on `/` and traffic on one automatically selected interface. Pause collection or collapse the charts. | No mount or interface picker, NFS list, file descriptor counts, local WSL monitoring or report export. Compare [Mobatek’s monitor](https://blog.mobatek.net/post/mobaxterm-new-release-10.6/) and [later additions](https://mobaxterm.mobatek.net/download-home-edition.html). |
| [Follow terminal](transfers.md) | Each SSH tab has one server browser. Bash integration or a compatible OSC 7 report supplies the directory. Browsing manually pauses tracking. Re-enable it to catch up. | Without a usable report, the browser keeps its current path. No separate SFTP session or SCP browser. |
| File management | Filter, show hidden files, create folders and rename within a folder. Upload and download files or directories. | No remote delete, permissions editor, text conversion or overwrite option. Existing destinations stop the copy. |
| [Transfers](transfers.md) | Drop or paste OS files, track progress, cancel, retry and [resume interrupted uploads](transfers.md#resume-an-upload) after reopening. | Resume covers individual regular files, including multiple selections. Folders and downloads restart. Dragging out stages one item locally. On X11 use copy or download. |

**[SSH tunnels](tunnels.md).** A verified SSH tab supports local and reverse TCP forwarding, automatic local port selection, service presets, a copyable listener address and individual stop controls. HopTerm binds locally to loopback and requests a loopback bind on the SSH server. Reverse tunnels can reach only this computer’s loopback services. MobaXterm also supports [dynamic SOCKS forwarding and jump hosts](https://blog.mobatek.net/post/ssh-tunnels-and-port-forwarding/).

## Missing from 1.0.0

| MobaXterm feature family | What you would need another tool for |
| --- | --- |
| SSH routing | Jump hosts and gateway chains, proxy settings, dynamic SOCKS forwarding, saved tunnel groups and automatic tunnel restart. |
| Graphical applications | X11 forwarding, embedded X.Org and XDMCP, RDP and VNC, including desktop and device redirection. |
| Other sessions and storage | Serial and named pipes, Mosh, Telnet, Rlogin, Rsh, FTP/FTPS, S3 browsing and ZMODEM. |
| Remote editing | Open a remote file in an editor and save it back, compare or merge directories, or search inside files. |
| Session management | PuTTY imports, [shared session catalogs](https://blog.mobatek.net/post/configure-shared-sessions/), bulk edits, group launch, startup commands and named workspace collections. |
| Automation and output | Broadcast typing, synchronized scrolling, macros, keyword or regex highlighting, transcript logging and printing. [Version 26.7](https://mobaxterm.mobatek.net/download-home-edition.html) also offers optional OSC 52 clipboard access and Sixel images. |
| Bundled tools | Cygwin Unix tools, MobApt, [plugins](https://mobaxterm.mobatek.net/plugins.html), network utilities, embedded SSH, FTP, TFTP, HTTP, Telnet, NFS and VNC servers, and cron. |
| Managed deployments | [Professional Customizer](https://blog.mobatek.net/post/customize-mobaxterm-for-professional-use/), branded builds and centrally enforced settings. |

## Other differences

HopTerm supports [encrypted personal sync](backup.md) to PostgreSQL, MySQL or MongoDB for profiles, appearance and optionally saved SSH passwords. Manual encrypted backups work independently. A separate [MCP server](mcp.md) offers restricted host checks and an optional operator-approved restart of a listed user service.

Mobatek’s [edition comparison](https://mobaxterm.mobatek.net/download.html) lists Home limits of 12 sessions, 2 SSH tunnels, 4 macros and 360 seconds for TFTP, NFS and cron. It does not specify a simultaneous-tab limit. HopTerm has no paid edition or license-based quotas.
