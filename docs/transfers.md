# Files and SFTP transfers

Each SSH tab has **one remote explorer**. Use Explorer, Finder or your Linux file manager for local files. Files shows the connected account and remote path beside the terminal. A local shell has no SFTP connection. The [browser preview](../design/index.html) simulates transfers independently of the [desktop app](architecture.md).

## Move files

| Action | How it works in the desktop alpha |
| --- | --- |
| Browse | Double-click a directory, move up, or enter an absolute path. The arrow beside an unchanged path refreshes it. Click the account or the **Name / Size** header for filters, hidden files, new folders and same-directory renames. Hover over the account to see the port. |
| Upload | Drop local files or folders into Files. A detected folder under the pointer becomes the target. Otherwise check the displayed path in the upload review. **Upload → Choose files** or **Choose folder** uses [native pickers](https://docs.rs/rfd/latest/rfd/struct.FileDialog.html). |
| Paste files | Copy files in the OS file manager, click the remote list and press Ctrl+V (⌘V on macOS). Alternatively, click **Drop here or paste files** or choose **Upload → Paste files**. HopTerm asks for a native file list. Plain text and terminal paste cannot trigger an upload. Review the account, folder and file list before confirming. |
| Select | Ctrl-click (⌘-click on macOS) toggles an item. Shift-click extends a range. Ctrl+A (⌘A) selects every visible file and folder while the list has focus. Links are excluded. Filtering removes hidden items from the selection. |
| Download | Select one or more remote items, choose **Download**, then pick one local parent folder for the whole selection. Double-clicking a file opens the same picker for that file. Each item is a separate job. Existing names cause errors, so choose an empty destination when possible. |
| Copy file | Right-click a single item and choose **Copy file**, or select it and press Ctrl+C (⌘C). HopTerm downloads a temporary copy. Paste it in your OS file manager. **Tools → Transfers → Copy file** copies a completed download to the clipboard again. |
| Drag out | Drag a single file or folder on Windows, macOS or a supported Wayland desktop. Hold the button until staging finishes. If you release early, drag the same item again promptly once it is ready. X11 falls back to copying the staged path to the clipboard. Paste in the destination file manager, or choose **Download**. |

Staging requires free disk space and writes a temporary plaintext copy on your computer. Keep the tab open until the file manager finishes copying. A completed staging operation confirms the download to temporary storage only. For changing files, use **Download** to obtain a fresh copy.

## Recover a failed transfer

Open **Tools → Transfers** or click the status line below the file list to inspect progress, cancel a job or review an error. If the connection closed, choose **Session → Reconnect**. Reconnecting alone never starts another copy.

For a failed upload or download, choose **Retry**. HopTerm requires the original account, server, port and trusted SSH key fingerprint. Check both full paths in the confirmation, even if you have since browsed to a different folder. A confirmed retry reads the current source from the beginning. It cannot resume a partial file, merge directories or overwrite an existing name.

A failed folder copy can leave completed files and new directories behind. A lost connection may leave a remote `.hopterm-….part` file. Inspect the destination first. If the destination name already exists, start a new transfer into a different folder. Repeat the original gesture for a failed temporary copy.

## Follow terminal

**Follow terminal** starts enabled per SSH session. [Bash integration](architecture.md#follow-the-terminal-directory) reports the working directory at the prompt. Files starts from the SFTP home and checks new paths on the same connection. Manually opening a directory, submitting a path or going up pins the view. Recheck **Follow terminal** to return to the latest reported directory. Browsing never changes the shell directory.

A matching or hostless [OSC 7 report](https://wezterm.org/shell-integration.html#osc-7-escape-sequence-to-set-the-working-directory) is a hint. Any program printing to that terminal can send one, including nested sessions. It can change the view within the original SFTP account. If the remote shell and SFTP namespaces differ, use manual navigation. Check the destination every time. HopTerm never sends a reported path to the shell as a command.

## Transfer engine

- The [upload planner](../crates/hopterm-transfers) checks the tab, authenticated endpoint and folder revision at approval. Changes after a target is captured invalidate the pending upload. Native drag targets may only become available at drop, which makes the review important. Accepted jobs keep their original paths.
- One [SFTP subsystem](https://docs.rs/russh/latest/russh/struct.Channel.html#method.request_subsystem) supports browsing and two active transfers per session. [Monitoring](resources.md) uses its own channel. The queue accepts up to 64 unfinished top-level items per tab. An individual tree has limits of 50,000 entries and 64 nested levels.
- The [copy worker](../crates/hopterm-ssh/src/files/copy.rs) checks [local metadata](https://doc.rust-lang.org/std/fs/fn.symlink_metadata.html) and [remote LSTAT results](https://www.ietf.org/archive/id/draft-ietf-secsh-filexfer-02.txt). It requires supported UTF-8 names and rejects links, special files and [Windows reparse points](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-points-and-file-operations). Use trusted, stable local directories. Path checks cannot rule out concurrent filesystem changes.
- [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html) streams data in 32 KiB chunks. Regular files are staged beside their destinations. The worker checks length and source metadata, closes handles and refuses occupied names. Uploads use SFTP v3 rename, avoiding the [OpenSSH overwrite extension](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL). Downloads use a no-clobber local persist.
- These checks do not verify end-to-end hashes. Transfer state is excluded from [backups](backup.md).

## Native compatibility checks

Windows and macOS use [drag](https://docs.rs/drag/2.1.1/drag/) to offer existing staged files. Linux uses a separate [Wayland adapter](../crates/hopterm/src/linux_drag.rs) built on [guth-wayland-dnd](https://docs.rs/guth-wayland-dnd/0.3.1/guth_wayland_dnd/). Incoming Wayland drops pass through the same upload review. The adapter accepts copy operations only. On X11, HopTerm keeps an [arboard clipboard handle](https://docs.rs/arboard/3.7.0/arboard/struct.Clipboard.html) alive for the window's lifetime. Staged paths still depend on the SSH tab remaining open.

The following matrix describes tests and possible future adapters. Virtual-file streaming, file promises and portal-based drag-out remain future work.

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
| Select disjoint rows, a range and all visible rows, then filter or refresh | One folder picker handles the selection. Only visible non-link items enter the queue. A collision preserves the original and does not redirect any other job. |
| Interrupt a 128 MiB upload and download at 50% | Reconnecting does not resume copying. Retry requires the same trusted identity and a fresh confirmation of both original paths. Check that an occupied name stays intact. Verify a clean retry against the independent manifest. |
| Trigger access denial, disk full, failed close, link cycle, duplicate names and absent SFTP | No false success, source deletion, silent overwrite or write outside the chosen folder. Every failed or skipped item is visible. Other sessions stay usable. |
| Transfer 1 GiB with live resources active | Buffer use stays bounded. Cancellation feedback appears within one second on the test LAN. Measure input latency against the [desktop baseline](architecture.md). |
