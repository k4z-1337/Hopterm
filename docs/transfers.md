# Files and SFTP transfers

**One remote explorer per SSH tab.** Open **Files** to browse the connected server. Use Windows Explorer, Finder or the Linux file manager for local files. The [browser preview](../design/index.html) is a design study. The native desktop gestures, clipboard integration and SFTP engine below are planned work.

## Make the destination obvious

```text
Files   mira@atlas-01  ·  SFTP                    [Terminal]
[Up]  /srv/app   [✓ Follow terminal]   [Upload…]  [Download to…]
──────────────────────────────────────────────────────────────
Name                                 Size       Modified
  backups/                                      Dec 12
  logs/                                         Dec 12
  public/                                       Dec 11
  server.log                         386 KB     Dec 12
──────────────────────────────────────────────────────────────
↑ release.zip → mira@atlas-01 /srv/app   42%   8 MiB/s   Pause
```

- **Browse.** Start in the terminal’s latest validated working directory, falling back to the SFTP account’s home. Keep the account, host and editable absolute path visible. Offer Up, Refresh, sorting, name filtering and keyboard selection. Enter opens the selected directory. Escape cancels a drag.
- **Upload.** Drag files or folders from the desktop into Files. Highlight the hovered folder and show **Upload 3 items to mira@atlas-01 /srv/app/public** before release. Dropping on blank space targets the displayed path. If the OS supplies no reliable drop location, require confirmation of the named folder.
- **Paste files.** Copy in the local file manager. With the remote list focused, press **Ctrl+V** on Windows or Linux, **⌘V** on macOS, or choose **Paste files here**. Read the clipboard only on that gesture. Preview the count and current remote path before upload. A text field keeps ordinary paste. A focused shell keeps its own key bindings. Plain text, links and copied path strings cannot initiate transfers.
- **Download.** Drag remote selections directly to a local desktop folder or file manager window. Offer **Download to…** for a chosen local directory and **Show in folder** after a successful local save. Keep keyboard-accessible **Upload files…**, **Upload folder…** and **Download to…** available through [native dialogs](https://docs.rs/rfd/latest/rfd/struct.AsyncFileDialog.html) on every platform.
- **Copy only.** Preserve the source in both directions. Decline move-only drops. For a cut clipboard offer, request a new copy. Never send a dropped path or clipboard file list to the terminal. A compact queue shows progress, speed, pause, cancel and retry. Report skipped items and failed items separately.

## Follow terminal

**Follow terminal** starts on and stays visible beside the remote path. Keep the setting and latest valid directory per SSH session. Opening a folder manually, going up or editing the path pins that folder and turns the toggle off. Show **Resume following** beside the pinned path. One click jumps to the latest validated directory and turns following back on. Browsing Files never changes the shell’s working directory.

- Accept working-directory updates only from the matching terminal pane, authenticated connection and current generation. Require a trusted, session-bound shell integration for automatic navigation. [OSC 7](https://wezterm.org/shell-integration.html#osc-7-escape-sequence-to-set-the-working-directory) carries a host and path, but any terminal program can print an escape sequence. Treat an uncorroborated report as a hint requiring confirmation. Reject unknown hosts, nested SSH sessions, stale updates and malformed paths.
- Decode the absolute path once and confirm it resolves to an accessible directory through the same SFTP session. Reject control characters and ambiguous shell-to-SFTP path mappings. Discard late replies after navigation. On missing integration or access denial, keep the last valid folder and show **Waiting for terminal** or **Folder unavailable**. Never scrape prompts, inject `pwd` or `cd`, or turn reported paths into shell commands.
- Give each displayed folder a revision. A change during a drag, native chooser or paste review invalidates the pending destination, even if the user returns to the same folder. Show the new path and ask them to start again. A queued transfer always finishes against its captured path or stops with an error.

## Prove native drag and drop early

Run this trial before deciding on the [Rust window toolkit](architecture.md). [Iced 0.14 file events](https://docs.rs/iced/0.14.0/iced/window/enum.Event.html#variant.FileDropped) deliver individual paths without coordinates and document missing Wayland support. Its [clipboard reader](https://docs.rs/iced/0.14.0/iced/clipboard/fn.read.html) returns text. Prototype native adapters for file offers, drop coordinates, action negotiation and background delivery. One gesture should enqueue one batch, even when several representations of the same files are offered.

| Desktop to test | Drag in and paste into Files | Drag out to a local folder |
| --- | --- | --- |
| Windows Explorer | Accept [Shell file lists](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cf_hdrop) via `CF_HDROP`. Check the preferred drop effect. Distinguish existing paths from virtual document streams. | Offer [virtual files](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cfstr_filecontents) with descriptors and indexed `IStream` contents. Test [asynchronous extraction](https://learn.microsoft.com/en-us/windows/win32/shell/datascenarios) and cancellation. Test nested folders separately. |
| macOS Finder | Read [file URLs only](https://developer.apple.com/documentation/appkit/nspasteboard/readingoptionkey/urlreadingfileurlsonly) from the relevant pasteboard. Handle incoming file promises separately from already accessible paths. | Use [AppKit file promises](https://developer.apple.com/documentation/appkit/supporting-drag-and-drop-through-file-promises) on a background queue. Fulfill only after drop and report the write result to Finder. |
| Linux X11 · GNOME Files and Dolphin | Test [Xdnd file URIs](https://wiki.freedesktop.org/Specifications/XDND/) and the clipboard formats below. | Test copy negotiation with both file managers. When a target needs an existing local file, offer **Download to…**. Never publish a nonexistent path. |
| Linux Wayland · GNOME Files and Dolphin | Negotiate [Wayland data offers](https://wayland.freedesktop.org/docs/book/Protocol.html) for both clipboard and drops. Exercise sandbox grants separately. | Test file-manager acceptance and the [file transfer portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.FileTransfer.html) for accessible local files. Require an explicit destination chooser when deferred delivery is unavailable. |

On Linux, test `text/uri-list`, [GNOME’s `x-special/gnome-copied-files`](https://github.com/GNOME/nautilus/blob/main/src/nautilus-clipboard.c) and [KDE’s `application/x-kde-cutselection` marker](https://github.com/KDE/kio/blob/master/src/widgets/paste.cpp). Accept local file URIs and explicit portal grants only. Reject remote authorities and unsupported schemes. If access expires, request selection again.

Record results separately for inbound drag, outbound drag and clipboard paste, each with single files, multiple files and directories. For each combination record **Passed**, **Chooser only** or **Failed**. A successful chooser test cannot qualify a native gesture. When the desktop owns the final write, show **Handed off** until completion can be confirmed.

## Transfer engine

1. **Bind the destination.** Request the [SFTP subsystem](https://docs.rs/russh/latest/russh/struct.Channel.html#method.request_subsystem) on its own authenticated SSH channel. Release [monitoring](resources.md) first if channels are limited. Preserve the interactive shell on refusal. Capture endpoint, account, verified host key, connection generation and remote path at gesture start. Cancel pending gestures on tab, path or connection change. Queued jobs keep their original endpoints. A nested shell login cannot redirect Files.
2. **Walk folders safely.** Enumerate incrementally off the UI thread. Preserve empty directories. Use [local link metadata](https://doc.rust-lang.org/std/fs/fn.symlink_metadata.html) and [SFTP directory reads and LSTAT](https://www.ietf.org/archive/id/draft-ietf-secsh-filexfer-02.txt). Skip symbolic links, [Windows junctions and other reparse points](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-points-and-file-operations), devices and unsupported items. Bound depth and item count. Reject traversal, embedded separators and invalid target names. Detect case and Unicode collisions. Open local destinations relative to the approved directory without following links, including during retries.
3. **Stream and publish.** Use [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html) with bounded Tokio buffers. Stage each file under a unique, exclusively created sibling name with restrictive permissions. Await all writes and [explicit close](https://docs.rs/russh-sftp/latest/russh_sftp/client/fs/struct.File.html#method.close). Recheck source size and modification time and destination length. Offer SHA-256 readback verification, explaining the extra traffic. Reserve **Verified** for matching hashes.
4. **Protect existing files.** Publish without clobbering by default. On conflict offer **Keep both**, **Skip** and explicit **Replace** where the destination supports safe replacement. Recheck changed targets and negotiate [OpenSSH rename extensions](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL). Never delete an existing file to force a rename. If the OS owns the destination, respect its conflict prompts.
5. **Recover.** Closing Files leaves queued work running. On disconnect stop I/O and preserve the confirmed contiguous offset locally, excluded from [backups](backup.md). After reauthentication, verify endpoint, paths, access, source metadata and both prefix hashes before resuming. Require full verification on completion. Restart unsupported streams from scratch with user consent. Cancel removes only known job partials. Report any cleanup failure.

## Smoke tests and release criteria

The [preview tests](releases.md) can check interactions in a browser. Native acceptance requires packaged builds, real desktop file managers and two disposable OpenSSH hosts with distinct keys. Record OS, display server, file manager, sandbox mode and build. Use synthetic fixtures and independent SHA-256 manifests.

| Exercise | Pass condition |
| --- | --- |
| Drag in, paste in, drag back out and repeat with choosers on every matrix row | Zero-byte file, 8 MiB binary, spaces, Unicode, a nested file and empty subfolder retain their relative paths and hashes. One copy per item, original unchanged. Report unsupported combinations separately. |
| Drop on blank space, drop on a folder, paste with list, path field and terminal focused | Only the intended directory receives files. Text, cut-only offers, expired grants and cancelled gestures enqueue zero transfers. No file paths enter the shell. |
| Switch from host A to B mid-drag, then during an active upload | Pending drop cancels. Active upload finishes only on A. No writes on B. Files and resource labels follow the focused host. |
| Change the shell directory twice, browse manually, change it again, then resume | Files tracks both initial changes, stays pinned during manual browsing and jumps to the latest valid directory on resume. A late reply, forged OSC 7 or nested SSH login never changes the destination. |
| Change the followed directory during a drag, chooser, paste review and queued upload | Each pending operation cancels without writing. The queued copy finishes only at its original path. No injected command appears in shell history. |
| Interrupt a 128 MiB upload and download at 50% | Existing destination stays intact. Valid resume matches the manifest. A changed host key, altered source or edited partial blocks automatic continuation. |
| Trigger access denial, disk full, failed close, link cycle, duplicate names and absent SFTP | No false success, source deletion, silent overwrite or write outside the chosen folder. Every failed or skipped item is visible. Other sessions stay usable. |
| Transfer 1 GiB with live resources active | Buffer use stays bounded. Pause feedback appears within one second on the test LAN. Measure input latency against the [desktop baseline](architecture.md). |
