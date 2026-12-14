# Files and SFTP transfers

Each SSH tab has **one remote explorer**. An SFTP-only tab uses that same explorer without a shell. Browse manually and use **New file…** or **Compare…** in place of directory following. Use Explorer, Finder or your Linux file manager for local files. Files shows the connected account and remote path beside the terminal. A local shell has no SFTP connection. The [browser preview](../design/index.html) simulates transfers independently of the [desktop app](architecture.md).

## Move files

| Action | How it works in the desktop app |
| --- | --- |
| Browse | Double-click a directory, move up, or enter an absolute path. The arrow beside an unchanged path refreshes it. Click the account or the **Name / Size** header for filters, hidden files, new folders and same-directory renames. Hover over the account to see the port. |
| Upload | Drop local files or folders into Files. A detected folder under the pointer becomes the target, otherwise the folder shown in Files. Uploads start at once. If a file with the same name exists, HopTerm asks **Replace** or **Skip** (see [Existing files](#existing-files)). **Upload → Choose files** or **Choose folder** uses [native pickers](https://docs.rs/rfd/latest/rfd/struct.FileDialog.html). |
| Paste files | Copy files in the OS file manager, click the remote list and press Ctrl+V (⌘V on macOS). Alternatively, click **Drop here or paste files** or choose **Upload → Paste files**. HopTerm asks for a native file list. Plain text and terminal paste cannot trigger an upload. |
| Select | Ctrl-click (⌘-click on macOS) toggles an item. Shift-click extends a range. Ctrl+A (⌘A) selects every visible file and folder while the list has focus. Links are excluded. Filtering removes hidden items from the selection. |
| Download | Select one or more remote items, choose **Download**, then pick one local parent folder for the whole selection. Double-clicking a file opens the same picker for that file. Each item is a separate job. Existing names cause errors, so choose an empty destination when possible. |
| Copy file | Right-click a single item and choose **Copy file**, or select it and press Ctrl+C (⌘C). HopTerm downloads a temporary copy. Paste it in your OS file manager. **Tools → Transfers → Copy file** copies a completed download to the clipboard again. |
| Drag out | Drag a single file or folder on Windows, macOS or a supported Wayland desktop. Hold the button until staging finishes. If you release early, drag the same item again promptly once it is ready. X11 falls back to copying the staged path to the clipboard. Paste in the destination file manager, or choose **Download**. |

Staging requires free disk space and writes a temporary plaintext copy on your computer. Keep the tab open until the file manager finishes copying. A completed staging operation confirms the download to temporary storage only. For changing files, use **Download** to obtain a fresh copy.

## Edit remote text

Select one text file up to 256 KiB and press **F4**, or right-click **Edit text…**. **Shift+F4** creates a new file in the current server folder. The editor keeps the draft in memory. It shows the SSH account, tab and full path. Use Ctrl on Windows and Linux, or ⌘ on macOS.

- **Ctrl+F** opens case-sensitive find and replace. Press Enter or **F3** to find the next occurrence. **Replace all** edits the draft. The server sees changes only after you save.
- **Encoding** is detected for UTF-8 with or without a byte order mark and UTF-16 LE or BE with a byte order mark. For eligible legacy text, explicitly choose ISO-8859-1. Saving in place preserves the encoding and byte order mark. Choose another encoding for a new file or a copy. If a character cannot be represented, the editor blocks the write. The 256 KiB limit applies to encoded bytes.
- **LF**, **CRLF** and **CR** select line endings. The editor detects the original convention. If the file mixes endings, choose one explicitly. Save size includes the resulting line endings.
- **Ctrl+S** saves in place. **Save a copy…** creates a sibling under a different name. **Close** asks before discarding unsaved edits. Copy the text elsewhere before closing if the session disconnects.
- Right-click **Copy path** to copy the absolute server path as text. **Copy file** still stages a local copy for a file manager.

The [save worker](../crates/hopterm-ssh/src/files/editor.rs) writes a draft in a private directory, reads the bytes back and checks the original contents, size, modification time, owner, group and mode before replacement. Saving in place needs the [OpenSSH POSIX rename extension](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL). It never deletes the original to emulate replacement. If the original changes or atomic replacement is unavailable, keep your edits with **Save a copy…**. New files use mode `0600` and a no-overwrite rename. Uploads ask before [replacing an existing file](#existing-files).

On Windows OpenSSH, an open file can report different permission bits from its directory entry. When only the recognized Windows permission discrepancy is present and the file’s other identity checks pass, HopTerm offers **Read only** with search and copy. It refuses an editor save, new file or permission change when it cannot verify the relevant access mode. This depends on the server, regardless of your desktop OS.

Use trusted folders. SFTP v3 cannot prevent another process replacing a file between the final check and a rename or removal. Replacing a file changes its inode. Other hard links, ACLs and extended attributes may no longer match. Use a new name if you need to preserve those properties. A connection failure can leave a hidden `.hopterm-….part` working directory on the server. Check the destination before retrying.

## Change permissions or remove an item

Right-click **Permissions…** or press **Alt+Enter**. Review the UID, GID and current octal mode. Set read, write and execute bits for owner, group and others, or choose a preset. Check the proposed mode on **Apply**. The server must allow opening the item and setting permissions on its handle. Special mode bits are unsupported.

Right-click **Delete…** or press **Delete**. Check the account, tab and path before choosing **Delete file** or **Delete empty folder**. Removal is permanent. A folder with contents is never removed recursively. Both operations reject links, special files and changed metadata. They act on a single inspected item.

## Compare two remote folders

1. Navigate to the two folders in separate trusted SSH tabs. Focus the sending tab and click the **Name / Size** header → **Compare folders…** or press **Ctrl+Shift+M** (⌘+Shift+M on Mac).
2. Select the target tab. **Refresh both** requests new listings. The comparison covers the immediate entries, using exact names, file types, sizes and modification times. Files marked **Same metadata** may still contain different bytes. Turn on **Show matches** or **Hidden** as needed.
3. Select source files absent from the target. **Select missing** checks up to 64 visible candidates. Large comparisons and filters run in batches. Filters preserve checked rows. Reveal hidden selections before copying or clear the selection. Changing the destination resets the review.
4. **Review copy** refreshes both pinned folders. Check the change counts and underlined values. Selections survive only while the source metadata is unchanged and the target name is free. Verify the account and destination in the final dialog before confirming.

This comparison does not merge directory trees, overwrite files with the same name or remove extra files.

## Copy directly to another SSH tab

Open both SSH tabs and go to the destination folder in the receiving tab. A split view is convenient but optional. In the source tab select one or more regular files and right-click **Copy to server…**. You can also press **Ctrl+Shift+S** (⌘+Shift+S on macOS) with Files focused or use the Files options menu.

![Copy to another SSH tab on Windows using two test sessions](../design/copy-to-server.png)

The other pane is preselected when available. Otherwise HopTerm chooses another connected SSH tab with a verified listing. Check the destination tab, account and folder. You can change the absolute destination path and give a single file a new name. Confirm the copy. **Tools → Transfers** shows progress on the source tab and lets you cancel. Completed copies refresh the receiving tab.

HopTerm uses both existing SSH logins. File bytes pass through bounded buffers on this computer without a temporary desktop copy. HopTerm checks the destination stage has owner-only permissions (0600), reads each block back and compares the bytes before publication. This extra read uses bandwidth. Servers that cannot report private file permissions may reject the transfer. No credentials are sent from one server to the other. The original stays in place. A server copy requires both tabs to stay open. Restart it manually if interrupted. Check the destination for an orphaned staging file after a network failure. Existing names are never overwritten.

Select up to 64 regular files. Folders and links are excluded. Each file is a separate job. Completed files remain if a later one fails. A change to either tab, the selected directory or the source metadata can require a new review. File size and modification time cannot detect every in-place edit. Avoid copying files that are actively changing.

## Existing files

When an uploaded file meets a file with the same name, HopTerm asks **Replace existing file?** with **Replace** and **Skip**. Check **Remember my choice** to stop asking. Change it later under **Settings → General → Uploads**: **Ask each time**, **Always replace** or **Always skip**. The choice lives in `upload-prefs.json` beside the workspace, so older versions ignore it.

Replace works for regular files only. HopTerm uploads the new file to a hidden `.hopterm-<identifier>.part` first, moves the old file aside, renames the new one into place with the old file's mode, then deletes the old copy. If the rename fails it puts the old file back. Folders, links and special files are never replaced.

## Keyboard controls

Press F6 in an SSH session to focus Files. F6 returns to the terminal. Use Tab to move between the path, filter and list. Arrow keys, Home, End and Page Up or Page Down move the selection. Hold Shift to select a range. Enter opens the selection. Backspace goes up one level. Use F2 for rename, F5 for refresh and Shift+F10 for options. Esc clears the filter or selection.

Ctrl+L edits the path, Ctrl+F filters, Ctrl+N creates a folder, Ctrl+U opens Upload and Ctrl+D downloads. On macOS use ⌘. Toggle hidden files with Ctrl+H on Windows and Linux or ⌘+Shift+. on macOS.

## Pause and resume files

Open **Tools → Transfers** and choose **Pause** on a tracked upload or download. You can close the app, change tabs or disconnect. HopTerm offers to resume when you reopen it. **Later** leaves the entry available under **Tools → Transfers → Resume transfers**. Uploads resume on their own when you reconnect to the same trusted server, and dropping the same unchanged file again continues it. Downloads wait for you here.

1. Check the direction, both full paths, SSH account, port and fingerprint. An upload sends a local file. A download writes a file on this computer.
2. Connect to the same account, or switch to its trusted tab. The key must already have been trusted when this session started. A changed or missing key blocks the transfer.
3. Select **Resume on tab**. If the partial is missing, HopTerm starts again at byte zero. If the final name exists HopTerm asks Replace or Skip, as for new uploads. Only one tab can resume a particular job at a time.

This works for individual regular files, including files selected together. Folder trees, temporary drag and clipboard copies and transfers between servers do not offer Pause. Keep the source stable and use trusted folders.

### Resume a download

**Offer to resume interrupted file downloads** is checked by default under **Tools → Transfers**. The choice affects new downloads on this device. A server that omits modification times can still provide ordinary downloads.

HopTerm keeps a plaintext `.hopterm-<identifier>.part` file in your selected folder. When you resume, HopTerm hashes the saved portion locally and checks it against the last SHA-256 checkpoint. It compares any extra bytes written since that checkpoint with the server before appending. A damaged prefix, changed remote size or modification time, or unsafe partial stops the transfer.

For a stable source, the default uses the local checkpoint and skips requesting those saved bytes again. **Recheck saved bytes on server** also reads the saved portion over SSH and verifies its hash. Choose it if the remote file could have been rewritten with the same size and timestamp. For published archives verify the final checksum independently. SFTP cannot guarantee that a file stays unchanged during a copy.

### Resume an upload

Every upload of a regular file is tracked. HopTerm checks the local size and modification time, waits for the remote partial to stop changing and verifies the prefix byte for byte. It sends only the missing data. A plaintext `.hopterm-<identifier>.part` file holds the partial in the remote folder.

### Cancel or forget a transfer

**Cancel** attempts to remove the verified partial. **Forget entry** removes just the local recovery record. Review the partial path in the prompt before cleaning it up. A connection failure during the final rename can leave a completed file and a record. Check the destination first.

The [local journal](../crates/hopterm/src/uploads.rs) keeps its original name, `pending-uploads.json`, for existing installations. It stores paths, SSH identity, size, modification time, progress, a random job ID and download checkpoint hashes. It contains no passwords or file contents and stays out of backups. If you need to downgrade, finish or forget any pending downloads first. Older versions cannot read the new download records.

## Recover other transfers

Open **Tools → Transfers** or click the status line below the file list to inspect progress, cancel a job or review an error. If the connection closed, choose **Session → Reconnect**. Reconnecting alone never starts another copy.

For ordinary uploads and downloads, choose **Retry** on the original tab. Check both full paths in the confirmation. A retry reads the source from the beginning. Folder transfers cannot merge into an existing folder. Start a new transfer for a failed clipboard copy.

A failed folder copy can leave completed files and new directories behind. A lost connection may leave a remote `.hopterm-….part` file. Inspect the destination first. If the destination name already exists, start a new transfer into a different folder. Repeat the original gesture for a failed temporary copy.

## Follow terminal

**Follow terminal** starts enabled per SSH session. [Bash integration](architecture.md#follow-the-terminal-directory) reports the working directory at the prompt. Files starts from the SFTP home and checks new paths on the same connection. Manually opening a directory, submitting a path or going up pins the view. Recheck **Follow terminal** to return to the latest reported directory. Browsing never changes the shell directory.

A matching or hostless [OSC 7 report](https://wezterm.org/shell-integration.html#osc-7-escape-sequence-to-set-the-working-directory) is a hint. Any program printing to that terminal can send one, including nested sessions. It can change the view within the original SFTP account. If the remote shell and SFTP namespaces differ, use manual navigation. Check the destination every time. HopTerm never sends a reported path to the shell as a command.

## Transfer engine

- The [upload planner](../crates/hopterm-transfers) checks the tab, authenticated endpoint and folder revision at approval. Changes after a target is captured invalidate the pending upload. Native drag targets may only become available at drop. Accepted jobs keep their original paths.
- One [SFTP subsystem](https://docs.rs/russh/latest/russh/struct.Channel.html#method.request_subsystem) supports browsing and two active transfers per session. [Monitoring](resources.md) uses its own channel. The queue accepts up to 64 unfinished top-level items per tab. An individual tree has limits of 50,000 entries and 64 nested levels.
- The [copy worker](../crates/hopterm-ssh/src/files/copy.rs) checks [local metadata](https://doc.rust-lang.org/std/fs/fn.symlink_metadata.html) and [remote LSTAT results](https://www.ietf.org/archive/id/draft-ietf-secsh-filexfer-02.txt). It requires supported UTF-8 names and rejects links, special files and [Windows reparse points](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-points-and-file-operations). Use trusted, stable local directories. Path checks cannot rule out concurrent filesystem changes.
- [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html) streams data in 32 KiB chunks. Regular files are staged beside their destinations. The worker checks length and source metadata, closes handles and refuses occupied names. Uploads use SFTP v3 rename, avoiding the [OpenSSH overwrite extension](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL). An approved replace moves the old file aside first and restores it if the rename fails. Downloads use a no-clobber local persist.
- These checks do not verify end-to-end hashes. Transfer state is excluded from [backups](backup.md).

## Native compatibility checks

Windows and macOS use [drag](https://docs.rs/drag/2.1.1/drag/) to offer existing staged files. Linux uses a separate [Wayland adapter](../crates/hopterm/src/linux_drag.rs) built on [guth-wayland-dnd](https://docs.rs/guth-wayland-dnd/0.3.1/guth_wayland_dnd/). Incoming Wayland drops use the same upload path. The adapter accepts copy operations only. On X11, HopTerm keeps an [arboard clipboard handle](https://docs.rs/arboard/3.7.0/arboard/struct.Clipboard.html) alive for the window's lifetime. Staged paths still depend on the SSH tab remaining open.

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
| Interrupt a 128 MiB upload and download at 50% | With recovery enabled, reopen HopTerm and reconnect. No bytes move until you confirm the trusted identity and both paths. Resume the file, compare its hash with the independent manifest and repeat with an occupied name. The existing file must stay intact. |
| Trigger access denial, disk full, failed close, link cycle, duplicate names and absent SFTP | No false success, source deletion, silent overwrite or write outside the chosen folder. Every failed or skipped item is visible. Other sessions stay usable. |
| Transfer 1 GiB with live resources active | Buffer use stays bounded. Cancellation feedback appears within one second on the test LAN. Measure input latency against the [desktop baseline](architecture.md). |
