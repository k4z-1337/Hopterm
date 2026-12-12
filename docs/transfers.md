# Files and SFTP transfers

Each SSH tab has **one remote explorer**. Use Explorer, Finder or your Linux file manager for local files. Files shows the connected account and remote path beside the terminal. A local shell has no SFTP connection. The [browser preview](../design/index.html) simulates transfers independently of the [desktop app](architecture.md).

## Move files

| Action | How it works in the desktop alpha |
| --- | --- |
| Browse | Double-click a directory, move up, or enter an absolute path. Use folder options to filter names, reveal hidden items, create a folder or rename an item within the same parent. |
| Upload | Drop local files or folders into Files. A detected folder under the pointer becomes the target. Otherwise check the displayed path in the upload review. **Upload → Choose files** or **Choose folder** uses [native pickers](https://docs.rs/rfd/latest/rfd/struct.FileDialog.html). |
| Paste files | Copy files in the OS file manager, click the remote list, then press Ctrl+V on Windows or Linux, ⌘V on macOS, or use **Paste**. The app requests a native file list. A copied text path cannot initiate an upload. Review the account, destination and count before confirming. |
| Download | Select a remote file or directory, choose **Download**, and pick the local parent folder. A double-click on a file also opens the folder picker. For existing names, choose a different destination or rename the source deliberately. |
| Copy file | Right-click an item and choose **Copy file**. HopTerm downloads a staged copy. Paste the completed copy in the OS file manager while the SSH tab remains open. Use **Copy file to clipboard** to copy it again. |
| Drag out | On Windows, macOS and supported Wayland desktops, hold the drag until the staged item is ready or drag again after it finishes. X11 uses the clipboard fallback. **Download** avoids reliance on clipboard and drag support. |

Staging requires free disk space and writes a temporary plaintext copy on your computer. Keep the tab open until the file manager finishes copying. A completed staging operation confirms the download to temporary storage only. For changing files, use **Download** to obtain a fresh copy.

## Follow terminal

**Follow terminal** starts enabled per SSH session. [Bash integration](architecture.md#follow-the-terminal-directory) reports the working directory at the prompt. Files starts from the SFTP home and checks new paths on the same connection. Manually opening a directory, submitting a path or going up pins the view. Recheck **Follow terminal** to return to the latest reported directory. Browsing never changes the shell directory.

A matching or hostless [OSC 7 report](https://wezterm.org/shell-integration.html#osc-7-escape-sequence-to-set-the-working-directory) is a hint. Any program printing to that terminal can send one, including nested sessions. It can change the view within the original SFTP account. If the remote shell and SFTP namespaces differ, use manual navigation. Check the destination every time. HopTerm never sends a reported path to the shell as a command.

## Transfer engine

- The [upload planner](../crates/hopterm-transfers) checks the tab, authenticated endpoint and folder revision at approval. Changes after a target is captured invalidate the pending upload. Native drag targets may only become available at drop, which makes the review important. Accepted jobs keep their original paths.
- One [SFTP subsystem](https://docs.rs/russh/latest/russh/struct.Channel.html#method.request_subsystem) supports browsing and two active transfers per session. [Monitoring](resources.md) uses its own channel. The upload queue accepts up to 64 top-level items. An individual tree has limits of 50,000 entries and 64 nested levels.
- The [copy worker](../crates/hopterm-ssh/src/files/copy.rs) checks [local metadata](https://doc.rust-lang.org/std/fs/fn.symlink_metadata.html) and [remote LSTAT results](https://www.ietf.org/archive/id/draft-ietf-secsh-filexfer-02.txt). It requires supported UTF-8 names and rejects links, special files and [Windows reparse points](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-points-and-file-operations). Use trusted, stable local directories. Path checks cannot rule out concurrent filesystem changes.
- [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html) streams data in 32 KiB chunks. Regular files are staged beside their destinations. The worker checks length and source metadata, closes handles and refuses occupied names. Uploads use SFTP v3 rename, avoiding the [OpenSSH overwrite extension](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL). Downloads use a no-clobber local persist.
- **Transfers** reports byte counts and lets you cancel. A failed folder copy can leave completed files and new directories behind. A lost connection may leave a remote `.hopterm-….part` file. Inspect the destination before restarting under a fresh name. The alpha has no automatic resume, overwrite, folder merge or end-to-end hash verification. No transfer state enters [backups](backup.md).

## Native compatibility checks

The [outgoing drag adapter](https://docs.rs/drag/latest/drag/) uses already downloaded files on Windows and macOS. Linux uses a separate [Wayland adapter](../crates/hopterm/src/linux_drag.rs). On X11, use Copy file or Download. The following matrix describes tests and possible future adapters. Virtual-file streaming, file promises and portal-based drag-out remain future work.

| Desktop to test | Drag in and paste into Files | Drag out to a local folder |
| --- | --- | --- |
| Windows Explorer | Accept [Shell file lists](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cf_hdrop) via `CF_HDROP`. Check the preferred drop effect. Distinguish existing paths from virtual document streams. | Offer [virtual files](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cfstr_filecontents) with descriptors and indexed `IStream` contents. Test [asynchronous extraction](https://learn.microsoft.com/en-us/windows/win32/shell/datascenarios) and cancellation. Test nested folders separately. |
| macOS Finder | Read [file URLs only](https://developer.apple.com/documentation/appkit/nspasteboard/readingoptionkey/urlreadingfileurlsonly) from the relevant pasteboard. Handle incoming file promises separately from already accessible paths. | Use [AppKit file promises](https://developer.apple.com/documentation/appkit/supporting-drag-and-drop-through-file-promises) on a background queue. Fulfill only after drop and report the write result to Finder. |
| Linux X11 · GNOME Files and Dolphin | Test [Xdnd file URIs](https://wiki.freedesktop.org/Specifications/XDND/) and the clipboard formats below. | Test copy negotiation with both file managers. When a target needs an existing local file, offer **Download to…**. Never publish a nonexistent path. |
| Linux Wayland · GNOME Files and Dolphin | Negotiate [Wayland data offers](https://wayland.freedesktop.org/docs/book/Protocol.html) for both clipboard and drops. Exercise sandbox grants separately. | Test file-manager acceptance and the [file transfer portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.FileTransfer.html) for accessible local files. Require an explicit destination chooser when deferred delivery is unavailable. |

On Linux, test `text/uri-list`, [GNOME’s `x-special/gnome-copied-files`](https://github.com/GNOME/nautilus/blob/main/src/nautilus-clipboard.c) and [KDE’s `application/x-kde-cutselection` marker](https://github.com/KDE/kio/blob/master/src/widgets/paste.cpp). Accept local file URIs and explicit portal grants only. Reject remote authorities and unsupported schemes. If access expires, request selection again.

Record results separately for inbound drag, outbound drag and clipboard paste, each with single files, multiple files and directories. For each combination record **Passed**, **Chooser only** or **Failed**. A successful chooser test cannot qualify a native gesture. Check the final result in the OS file manager.

## Smoke tests and release criteria

Run the [loopback SSH fixture and preview tests](releases.md) first. The following checks are release goals. Native acceptance requires packaged builds, real desktop file managers and two disposable OpenSSH hosts with distinct keys. Record OS, display server, file manager, sandbox mode and build. Use synthetic fixtures and independent SHA-256 manifests.

| Exercise | Pass condition |
| --- | --- |
| Drag in, paste in, drag back out and repeat with choosers on every matrix row | Zero-byte file, 8 MiB binary, spaces, Unicode, a nested file and empty subfolder retain their relative paths and hashes. One copy per item, original unchanged. Report unsupported combinations separately. |
| Drop on blank space, drop on a folder, paste with list, path field and terminal focused | Only the intended directory receives files. Text, cut-only offers, expired grants and cancelled gestures enqueue zero transfers. No file paths enter the shell. |
| Switch from host A to B mid-drag, then during an active upload | Pending drop cancels. Active upload finishes only on A. No writes on B. Files and resource labels follow the focused host. |
| Change the shell directory twice, browse manually, change it again, then resume | Files tracks both initial changes, stays pinned during manual browsing and jumps to the latest valid directory on resume. A late reply cannot redirect an approved job. A forged OSC 7 cannot switch accounts or approve a transfer. |
| Change the followed directory during a drag, chooser, paste review and queued upload | A stale review cannot write. Check the captured path explicitly if the first OS event arrives at drop. The queued copy finishes only at its original path. No injected command appears in shell history. |
| Interrupt a 128 MiB upload and download at 50% | Existing destination stays intact. No automatic continuation. Restart under a new name and compare the independent manifest. |
| Trigger access denial, disk full, failed close, link cycle, duplicate names and absent SFTP | No false success, source deletion, silent overwrite or write outside the chosen folder. Every failed or skipped item is visible. Other sessions stay usable. |
| Transfer 1 GiB with live resources active | Buffer use stays bounded. Cancellation feedback appears within one second on the test LAN. Measure input latency against the [desktop baseline](architecture.md). |
