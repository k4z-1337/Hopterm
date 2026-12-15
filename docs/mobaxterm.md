# HopTerm 1.6.12 and MobaXterm

**15 December 2026** · Compared the 1.6.12 desktop source with Mobatek’s [feature list](https://mobaxterm.mobatek.net/features.html), [manual](https://mobaxterm.mobatek.net/documentation.html) and [MobaXterm 26.7 release notes](https://mobaxterm.mobatek.net/download-home-edition.html). This comparison covers built-in workflows. Programs you run yourself inside a shell are separate. See [planned improvements](roadmap.md#planned-improvements) and [open compatibility checks](roadmap.md#compatibility-and-release-checks).

HopTerm includes SSH, SFTP, local shells, an editor, pane layouts and live Linux graphs. Additional programs open through an installed client picker.

## Available in 1.6.12

HopTerm also checks for [stable GitHub updates](compatibility.md#automatic-updates) and shows release notes in the app.

| Task | How it works in HopTerm |
| --- | --- |
| Connect and organize | Double-click to connect. Right-click to rename, edit, duplicate, copy an address, remove a host or open SFTP alone. [Import SSH metadata](compatibility.md#import-ssh-hosts) from CSV or PuTTY on Windows. Move and launch groups. |
| Sign in | Use a password, a private key, a selected agent identity or keyboard-interactive login. Generate Ed25519 keys. Choose the [optional master password or system keychain](security.md) for saved passwords. |
| Use a jump host | Route through an open, verified SSH tab. Chain tabs across gateways and confirm each host key. |
| Arrange tabs | Split horizontally or vertically, view four panes or detach a terminal. Save named collections. [Workspace recovery](workspace.md) supports opt-in tmux reattachment. |
| Work locally | Open folders through a menu or command line. On Windows, enable [Open in HopTerm](compatibility.md#open-in-hopterm) for Explorer and the desktop. |
| Use the terminal | Copy, paste, select or find text from the right-click menu. Choose a theme, search scrollback, review multiline pastes, link scrolling, highlight regex matches and save transcripts. [Terminal tools](terminal.md) include reviewed macros, input to selected tabs and opt-in OSC 52 writes. |
| Manage files | Use one remote browser per SSH tab or connect over SFTP alone. Edit small UTF-8, UTF-16 or ISO-8859-1 files. Create, rename, delete, adjust permissions and compare two directories. [File actions](transfers.md) |
| Move data | Drop files from the OS, paste copied files, review transfers, retry or cancel, pause and resume individual uploads and downloads and [copy between SSH tabs](transfers.md#copy-directly-to-another-ssh-tab). |
| Monitor servers | Select filesystems and interfaces, inspect system file handles, opt into network volume queries and export sample history from [live resources](resources.md). |
| Forward a service | Start and stop [local, reverse and SOCKS5 tunnels](tunnels.md) with loopback listener addresses. Save local forwards for manual reuse. |
| Route this computer through a gateway | The [VPN preview](vpn.md) pairs Windows x64, Mac and Linux clients with a Linux gateway over SSH. On supported Ubuntu and Debian servers, HopTerm can install the gateway tools through the connected SSH tab. WireGuard and Rosenpass use UDP. Choose selected networks or full IPv4 routing with a session kill switch. [Test coverage and limits](roadmap.md#vpn-preview) |

## Coverage limits

This table describes gaps in the released app. The [roadmap](roadmap.md) identifies which improvements are planned.

| Workflow | Limit in HopTerm 1.6.12 |
| --- | --- |
| Connections | No agent forwarding, GSSAPI/Kerberos, Windows Hello prompt or general outbound SSH proxy settings. Connect each jump host first. |
| Shells and graphics | The [installed client picker](compatibility.md#shells-and-installed-clients) offers additional shells, OpenSSH X11, RDP, VNC and serial clients. Requires compatible external programs. No embedded X.Org, XDMCP, native RDP/VNC viewer or device redirection controls. |
| Other sessions | Mosh, FTP and implicit FTPS use installed Unix clients. Telnet requires a client and confirmation. No built-in S3 browser, named pipe sessions, Rlogin, Rsh, SCP browser or ZMODEM. |
| Monitoring | Linux over SSH only. No local WSL monitor. [Mobatek monitor history](https://blog.mobatek.net/post/mobaxterm-new-release-10.6/) |
| Directory following | Requires Bash integration or compatible OSC 7 reports. Manual browsing pins a folder until tracking resumes. |
| Remote files | Editing is limited to 256 KiB of encoded text. Comparison covers one directory level. Only empty folders can be removed. No merge or search across file contents. |
| Transfers | Folder trees and temporary downloads restart from the beginning. Dragging out stages one item locally. On X11 use copy or download. |
| Session management | No [shared session catalogs](https://blog.mobatek.net/post/configure-shared-sessions/), automatic startup commands or global popup terminal. Bulk edits cover group membership. |
| Automation and output | Broadcast sends require review. No continuous typing across all tabs, direct printing or [Sixel images](https://mobaxterm.mobatek.net/download-home-edition.html). |
| Bundled tools | No Cygwin distribution, MobApt, [plugins](https://mobaxterm.mobatek.net/plugins.html), embedded SSH, FTP, TFTP, HTTP, Telnet, NFS or VNC servers, cron manager or full network utility suite. |
| Managed deployments | No [Professional Customizer](https://blog.mobatek.net/post/customize-mobaxterm-for-professional-use/), branded builds or centrally enforced settings. |

## Other differences

HopTerm supports [encrypted personal sync](backup.md) to PostgreSQL, MySQL or MongoDB for profiles, appearance and optionally saved SSH passwords. Manual encrypted backups work independently. A separate [MCP server](mcp.md) offers restricted host checks and an optional operator-approved restart of a listed user service.

Mobatek’s [edition comparison](https://mobaxterm.mobatek.net/download.html) lists Home limits of 12 sessions, 2 SSH tunnels, 4 macros and 360 seconds for TFTP, NFS and cron. It does not specify a simultaneous-tab limit. HopTerm has no paid edition or license-based quotas.
