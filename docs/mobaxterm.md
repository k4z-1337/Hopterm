# MobaXterm feature inventory and HopTerm priorities

**Research snapshot · 12 December 2026 · MobaXterm 26.7**

Mobatek lists 26.7, released 11 December, as the current Home build. This review combines the [feature index](https://mobaxterm.mobatek.net/features.html), [manual](https://mobaxterm.mobatek.net/documentation.html), [edition comparison](https://mobaxterm.mobatek.net/download.html) and [release history](https://mobaxterm.mobatek.net/download-home-edition.html). It covers documented workflows and feature families. Individual settings and older changelog entries have not been tested against the installed product.

**The experience to preserve** is opening a saved host once, working in its shell, moving a file and checking the machine's health without signing in again. Give the shell most of the window. Keep the current host unmistakable and reveal tools as the user needs them.

The left column below describes MobaXterm. The stage and design columns are HopTerm proposals. **Now** means the first usable workspace, **Next** means follow-up work, **Later** requires a separate design or compatibility study and **Defer** keeps the feature outside the planned desktop core. No stage indicates a shipped feature.

## Live resources

Mobatek [introduced monitoring in 10.6](https://blog.mobatek.net/post/mobaxterm-new-release-10.6/) and shows it in its [product gallery](https://mobaxterm.mobatek.net/). The [release history](https://mobaxterm.mobatek.net/download-home-edition.html) records the later controls, compatibility issues and fixes. The Windows desktop running the client and the machine being measured are distinct.

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| Live SSH footer for CPU, RAM, network and disk | Now | One compact strip for the focused session. Show CPU use, used/total RAM, receive/send rates and space used on a named filesystem. |
| Threshold colors, hover details and network interfaces | Now | Pair color with labels and values. Show sample age and interface choice. Distinguish waiting, stale and unavailable from zero. |
| Selectable metrics, partition list and optional NFS mounts | Next | Let users choose a mount and individual readings. Keep network mounts out of the default sample. |
| File descriptors, connection details and text export | Later | Offer diagnostics on request. Keep addresses and process details out of the default view and backups. |
| WSL2 monitoring and shell compatibility adjustments | Later | Start with Linux SSH targets on all three desktop systems. Test WSL and other remote operating systems separately. |

**Acceptance test.** Open two different hosts in a split, switch focus during a transfer and disconnect one host. The footer must follow focus, discard late samples and leave the other shell usable. With monitoring disabled, no monitoring commands should run. With a restricted shell, unsupported device or denied execution channel, the SSH terminal must still work. Test this on Windows, macOS and Linux.

## Hosts, sessions and navigation

Sources include [manual sections 1, 2 and 5](https://mobaxterm.mobatek.net/documentation.html), [Mobatek's CSV guide](https://blog.mobatek.net/post/mobaxterm-import-csv/) and [26.0–26.1 changes](https://mobaxterm.mobatek.net/download-home-edition.html).

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| Quick connect, recent sessions, search, saved bookmarks and folders | Now | One search box accepts aliases and SSH destinations. Let a connection stay temporary until saved. |
| Session tree, active indicators, tab jump, comments and custom icons | Now | Show active state and focus an existing tab from the sidebar. Put optional details in the host editor. |
| Duplicate, move, rename and delete profiles | Now | Duplicate settings without silently copying credentials. |
| Group launch, startup sessions, desktop shortcuts and recovery of previous tabs | Next | Restore a layout with explicit reconnect. Keep remote startup commands paused until approved. |
| Presets, bulk changes and per-session overrides | Next | Start with global defaults plus profile overrides. Preview affected hosts before a bulk edit. |
| CSV, PuTTY-family, mRemoteNG, Exceed and RDM imports | Next | Start with OpenSSH profiles, CSV and MobaXterm host metadata. Show skipped fields and never run imported commands on import. |
| Command-line session creation and launch, scripted startup | Next | Make the launcher useful from a shell. Accept a saved name or destination and avoid password arguments. |

## Terminal and automation

See [terminal settings and shortcuts](https://mobaxterm.mobatek.net/documentation.html), [multi-execution, macros and highlighting](https://mobaxterm.mobatek.net/features.html) and [recent terminal changes](https://mobaxterm.mobatek.net/download-home-edition.html).

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| Local shells including cmd, PowerShell, WSL, Bash and Zsh | Now | Use the installed OS shell. Offer discovered profiles, including WSL on Windows. |
| Tabs, horizontal and vertical splits, four-pane layouts, activity and disconnect hints | Now | Resizable splits, keyboard focus, rename, close confirmation and reconnect. Mark activity without stealing focus. |
| Detached windows, reattachment, full screen, compact mode, global hotkey and popup terminal | Next | Begin with a hideable sidebar and full screen. Add detachable windows before global shortcuts. |
| Scrollback search, selection, URL and path links, keyboard and mouse input, IME, charsets | Now | Test Unicode width, composition, resize and full-screen text apps. Open links only on user action. |
| Fonts, colors, ligatures, themes, shortcuts, scaling and transparency | Now | Default to Dark. Switch to Light in one click, offer more themes in Settings and remember the selection. Test contrast, zoom and keyboard focus in each theme. |
| Multiline paste review, suspicious-character warnings and paste pacing | Now | Preview multiline input and expose hidden control characters. Let the user edit or cancel. |
| Custom keyword and regex coloring, read-only mode, theme exchange | Next | Scope highlighting to profiles and bound processing cost. Distinguish read-only panes visually. |
| Optional clipboard sequences (OSC 52) and Sixel images | Later | Require explicit clipboard permissions and limit image decoding resources. |
| Timestamped output logging, pause, export and printing | Next | Make capture opt-in with a visible indicator. Keep transcripts outside backups. |
| Broadcast typing, excluded panes and synchronized scrolling | Later | Show selected targets and a persistent broadcast indicator. Require a deliberate start and provide a single cancel action. |
| Terminal macros, hotkeys, startup playback and pattern waits | Later | Begin with user-authored snippets and a preview. Never record interactive authentication. |
| Graphical keyboard and mouse macros | Defer | Leave desktop-wide recording to dedicated tools. |

## SSH, authentication and routing

See [session and SSH settings](https://mobaxterm.mobatek.net/documentation.html), the [tunnels and gateway guide](https://blog.mobatek.net/post/ssh-tunnels-and-port-forwarding/) and [authentication updates](https://mobaxterm.mobatek.net/download-home-edition.html).

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| SSH host, user, port, IPv6, keepalives and reconnection | Now | Show the resolved destination, allow cancellation and distinguish connection, verification and authentication errors. |
| Host fingerprints, saved trust and changed-key alerts | Now | Confirm first use and block unexpected changes. Keep trust decisions separate from imported profiles. |
| Password, private key, agent and interactive authentication, including MFA prompts | Now | Try the selected identity. Keep interactive challenges live and exclude one-time responses from storage. |
| Reusable credentials, master password and Windows Hello confirmation | Now | Recommend an optional [master password](architecture.md#local-secrets-and-recovery) for saved credentials. Offer the OS store or a prompt on every login. Keep profile records separate from secret values. |
| SSH browser multiplexing and shared transport for gateways and tunnels | Now | Reuse an authenticated connection for terminal, SFTP and monitoring when supported. Handle individual channel refusal independently. |
| Startup command, terminal type, locales, environment and compression | Next | Place advanced overrides in the host editor. Show any command that will run on connection. |
| SSH gateways and chains, HTTP and SOCKS proxies | Next | Start with a single jump host and verify both hops. Add chains and proxy settings as separate work. |
| Local, remote and dynamic forwarding, named tunnels, grouping and reconnect | Next | Start with a visible local forward, explicit bind address and stop control. Add reverse and SOCKS modes after lifecycle tests. |
| Key generation, PuTTY keys, user certificates, forwarded agents, smart cards and GSSAPI/Kerberos | Later | Prefer platform agents. Test each additional method separately and keep agent forwarding off by default. |

## Files and remote editing

Sources include the [SSH file browser overview](https://mobaxterm.mobatek.net/features.html), [manual sections 1.6 and 4](https://mobaxterm.mobatek.net/documentation.html), [S3 introduction](https://blog.mobatek.net/post/mobaxterm-new-release-10.4/) and [file and transfer updates](https://mobaxterm.mobatek.net/download-home-edition.html).

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| SSH-linked SFTP panel, drag and drop, file lists and transfer progress | Now | Show one explorer beside the shell with the active server and its path. Leave local browsing to the OS. Support progress, cancellation and overwrite confirmation. |
| Follow the shell directory, path history, hidden files and movable browser | Now | Enable [Follow terminal](architecture.md#follow-the-terminal-directory) per session by default. Manual browsing pauses it. Re-enable to jump to the latest valid path. If no signal arrives, retain the last folder and show status. Never inject `pwd` or `cd`. |
| Standalone SFTP, permissions, timestamps, folder operations and text conversion | Next | Add metadata and folder controls to the same server explorer. Preserve bytes by default. Defer standalone sessions. |
| Remote edit with built-in or external editor and save back | Next | Start with a user-selected editor. Check for a changed remote file before uploading and offer conflict recovery. |
| Remote file comparison, recursive directory diff, merge, compressed text and search across files | Later | Integrate existing comparison tools before maintaining an editor suite. |
| SCP browser and elevated SCP editing | Defer | Keep the first client SFTP-only. Report unavailable subsystems and avoid automatic elevation. |
| FTP and FTPS modes, S3 bucket browser, ZMODEM and command-line transfer utilities | Defer | Keep separate storage protocols and legacy transfers outside the initial file browser. |

**HopTerm transfer test.** Drag files and folders from the OS into a server directory. Copy them in the file manager and paste into the focused server list with Ctrl+V or Cmd+V. Drag server items back out to the desktop. Verify each gesture on [supported desktop targets](transfers.md) and repeat the round trip with keyboard-accessible upload and download dialogs. A text paste belongs to the focused editor or terminal and must never trigger an upload.

## Other connection types

See [supported protocols](https://mobaxterm.mobatek.net/features.html), [session settings](https://mobaxterm.mobatek.net/documentation.html) and [RDP, VNC, serial and browser changes](https://mobaxterm.mobatek.net/download-home-edition.html).

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| Serial ports, configurable speeds and named pipes | Later | Reuse the terminal with a device transport and handle unplugging gracefully. |
| Mosh sessions | Later | Evaluate launching an installed client and make remote prerequisites clear. |
| RDP, gateways, multiple monitors, clipboard, drives, audio, printers, smart cards and WebAuthn | Later | Compare system-client handoff with embedding. Treat each redirection as a separate permission. |
| VNC, resize, clipboard, keyboard forwarding and SSH gateway support | Later | Evaluate a viewer independently of RDP and test clipboard isolation. |
| SSH X11 forwarding and remote graphical applications | Later | Explore an existing local display server before bundling anything. Keep forwarding opt-in. |
| Embedded X.Org, OpenGL, RandR, Composite, XDMCP and Unix desktops | Defer | Treat a full graphical desktop stack as a separate product decision. |
| Telnet, Rlogin and Rsh | Defer | Leave legacy protocols out of the default connection picker. |
| Embedded web browser and experimental file tabs | Defer | Hand off web links and local documents to the operating system. |

## Persistence, sharing and distribution

See [shared session configuration](https://blog.mobatek.net/post/configure-shared-sessions/), [configuration and export FAQ](https://mobaxterm.mobatek.net/documentation.html), [configuration history](https://mobaxterm.mobatek.net/download-home-edition.html) and [Professional customization](https://blog.mobatek.net/post/customize-mobaxterm-for-professional-use/).

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| INI settings, persistent home and root directories, configuration export, reset and local backup history | Now | Persist settings and host profiles locally. Support schema migration and recovery before destructive changes. |
| Session-folder export and import | Next | Offer a previewable, secret-free host export. Use a separate encrypted format for personal recovery. |
| Shared session collections on a network folder, HTTP(S), FTP(S) or SSH/SFTP, with refresh | Later | Design shared host catalogs separately. Do not distribute a person's credential vault to a group. |
| Portable Windows build, installer, file associations and Explorer context menus | Next | Package each desktop OS and test install, upgrade and uninstall. Evaluate portable mode separately from credential portability. |
| Professional branding, profile scripts, managed defaults, policy controls and deployment | Defer | Consider a documented settings policy only if teams need it. Skip a branded build generator. |

**HopTerm addition · Next.** A personal backup service should store versioned, client-encrypted snapshots of settings, host definitions and explicitly selected passwords. A restore on a fresh device must preview changes, confirm recovery and repopulate its local secret store. Test recovery while the original laptop is unavailable. Exclude SSH private keys, agent state, one-time codes and logs. A remote service outage must leave local work intact. Continuous synchronization and multi-user sharing are separate decisions.

## Bundled tools and services

See [utilities and services](https://mobaxterm.mobatek.net/documentation.html), the [plugin catalog](https://mobaxterm.mobatek.net/plugins.html) and [historical additions](https://mobaxterm.mobatek.net/download-home-edition.html). Older entries establish that a feature was introduced, without confirming how it ships in every current edition.

| MobaXterm capability | Stage | HopTerm design |
| --- | --- | --- |
| Cygwin utilities, MobApt, plugins, Unix paths, drive and registry mounts, Windows integration | Defer | Use installed shells and toolchains. Avoid maintaining a second OS package environment. |
| Built-in SSH/SFTP, FTP, TFTP, HTTP, Telnet, NFS and VNC services, plus cron | Defer | No general-purpose inbound services in the desktop application. Deploy personal backup independently. |
| Network scanner, port list, packet viewer, throughput and HTTP tools, Wake-on-LAN | Defer | Keep live host health focused on the connected session and leave network diagnostics to dedicated programs. |
| Image viewer, system information, duplicate finder, calculator, games and screensaver | Defer | Keep auxiliary utilities outside the app. |

## Edition limits and recent changes

The [vendor comparison](https://mobaxterm.mobatek.net/download.html) lists Home limits of **12 sessions, 2 SSH tunnels and 4 macros**, plus **360 seconds** for TFTP, NFS and cron. It does not identify the session limit as a simultaneous-tab limit. Professional lifts those caps and provides deployment and customization controls. HopTerm should impose no edition-based quotas. Apply resource limits to individual jobs, output and buffers where necessary.

Recent changes worth carrying into testing come from [Mobatek's 26.x release history](https://mobaxterm.mobatek.net/download-home-edition.html).

| Release | Product lesson |
| --- | --- |
| 26.0–26.1 | Test importing a host list, searching it and jumping to a session that is already open. |
| 26.2–26.3 | Exercise paste review in every window and split, including hidden characters and multiple destinations. |
| 26.4 | Test authentication reuse, file browser placement and explicit overwrite decisions. |
| 26.5–26.6 | Check input methods, keyboard layout changes, multi-step authentication and session-specific file paths. |
| 26.7 | Benchmark scrolling with highlighting enabled. Keep terminal-controlled clipboard access and inline graphics separate from user-initiated file paste. |
