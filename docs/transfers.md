# Files and SFTP transfers

**First release goal** · Open **Files** in an SSH tab, drag a folder to the server, then drag the result back. Keep the terminal usable throughout. This is the release plan for the [SSH file browser](mobaxterm.md#files-and-remote-editing).

## Make the destination obvious

```text
Files                                              [Hide files]
This computer                         Remote · ava@build-02
Home › Downloads                      /srv › releases
  build.zip       82 MiB                archive/
  notes.txt        3 KiB                latest.json      408 B
  [Upload →]                            [← Download]
───────────────────────────────────────────────────────────────
↑ build.zip → ava@build-02 /srv/releases   42%   8 MiB/s   Pause
```

- **Open.** Show a resizable panel with **This computer** and **Remote · user@host**. Each pane has breadcrumbs, an editable path, Up, Refresh, a name filter and sortable name, size and date. Start remote browsing at the SFTP account’s home. Remember both folders per tab. In a narrow window stack the panes and keep both folder labels visible.
- **Drag.** Highlight a target directory and show **Upload 3 items to ava@build-02 /srv/releases** before release. Dropping on blank space selects the displayed folder. Drag back to download. Copy by default and keep the source intact. Support multi-select, nested and empty folders, edge scrolling and Escape to abandon a drag. Never type a dropped path into a shell.
- **Use the keyboard.** Tab switches focus, arrows select, Space toggles selection and Enter opens a directory. Make **Upload** and **Download** reachable by keyboard. Offer **Choose files…**, **Choose folder…** and **Download to…** with [native dialogs](https://docs.rs/rfd/latest/rfd/struct.AsyncFileDialog.html). Keep these controls available on every desktop.
- **Track.** A single progress row opens the queue with source, destination, byte count, rate, pause, resume, cancel, retry and **Show in folder**. Report skipped and failed files separately. Closing Files leaves work running. Closing a connection with active jobs offers **Keep connected** or **Pause and disconnect**.

## Prove native drag and drop early

Build an in-app two-pane drag prototype alongside the [UI framework trial](architecture.md). Then test real desktop file managers in both directions. [Iced 0.14](https://docs.rs/iced/0.14.0/iced/window/enum.Event.html#variant.FileDropped) reports incoming file paths individually without drop coordinates and documents no Wayland file-drop events. Group each gesture into one batch. When the exact target is unknown, ask the user to confirm a named folder before starting.

| Desktop | Native integration to test |
| --- | --- |
| Windows Explorer | Accept local paths. Offer remote files as [Shell virtual files](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cfstr_filecontents) using descriptors and streams. Test [asynchronous extraction](https://learn.microsoft.com/en-us/windows/win32/shell/datascenarios) and cancellation while Explorer owns the destination. |
| macOS Finder | Accept file URLs. Use [AppKit file promises](https://developer.apple.com/documentation/appkit/supporting-drag-and-drop-through-file-promises) to fulfill downloads in the background. Report failure through the completion handler. |
| Linux Files and Dolphin | Exercise X11 and Wayland separately. Prototype native drag events and the [desktop file transfer portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.FileTransfer.html) for sandboxed apps. If a target requires an existing local file, offer **Download to…** and **Show in folder**. |

Advertise desktop drag support per tested target and separately for files and folders. If another application controls the final write, distinguish **Handed off** from **Verified**. Preserve in-app drag both ways even when desktop integration is unavailable.

## Transfer engine

1. **Bind the session.** Request the [SFTP subsystem](https://docs.rs/russh/latest/russh/struct.Channel.html#method.request_subsystem) on a dedicated channel of the authenticated SSH connection. Give it priority over [live monitoring](resources.md) if channels are limited. A refusal leaves the terminal usable. Never fall back to shell commands.
2. **Freeze each job.** Capture the account, endpoint, verified host key, connection generation and both paths at drop. Invalidate a pending gesture on tab or connection changes. Existing jobs retain their original endpoints. Block direct remote-to-remote drops in the first release. A nested shell login cannot redirect Files.
3. **Check paths.** Keep native paths and remote filename bytes separate from display labels. Traverse regular files and directories only. Skip links, junctions and devices with a reason. Reject traversal, embedded separators and invalid target names. Check for case and Unicode collisions. Use directory-relative, no-follow local operations to keep writes under the chosen folder.
4. **Stream.** Prototype [russh-sftp](https://docs.rs/russh-sftp/latest/russh_sftp/client/struct.SftpSession.html) with Tokio workers and bounded buffers. Begin with two files per host and four globally. Keep directory enumeration off the UI thread. Write exclusively to a unique sibling partial file with restrictive permissions. Await every write and [explicit close](https://docs.rs/russh-sftp/latest/russh_sftp/client/fs/struct.File.html#method.close). Respect server limits and negotiate [OpenSSH extensions](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL#L350-L517).
5. **Finish safely.** Recheck source size and modification time, destination size and close status. Offer SHA-256 verification by reading back the staged file before publication. Explain the extra traffic. Reserve **Verified** for matching hashes. Publish without overwriting using [SFTP v3 rename](https://www.ietf.org/archive/id/draft-ietf-secsh-filexfer-02.txt) or the local equivalent. Offer **Keep both**, **Skip** or explicit **Replace** only where safe replacement is supported. Recheck changed targets and never delete the original to force a rename.
6. **Recover.** Pause on disconnect. Save only local job metadata and the confirmed contiguous offset, excluded from [backups](backup.md). After reauthentication, recheck identity, paths, source metadata and the partial file. Compare the actual prefix hashes before seeking and require full verification on resume. If checks fail, offer a fresh copy. Cancel removes only the job’s known partial. If cleanup fails, show its location.

## Smoke tests and release criteria

Use two disposable SSH hosts with distinct host keys, synthetic files and independent SHA-256 manifests. Automate the transfer engine against OpenSSH in CI. Exercise the packaged UI with real file managers on Windows, macOS, Linux X11 and Linux Wayland before release. These are planned checks.

| Exercise | Pass condition |
| --- | --- |
| Drag files and a folder up and back, then repeat by keyboard | A zero-byte file, an 8 MiB binary, names with spaces and Unicode, and an empty subfolder survive with identical paths and hashes. Exactly one job per file. |
| Switch from host A to B during drag, then during an active upload | Pending drop cancels. Active upload finishes only on A. No new files on B. Footer and Files show the focused host. |
| Interrupt a 128 MiB upload and download halfway | Existing destination remains intact. Restart and resume on the same host. Hash matches. Changed host key, changed source or edited partial blocks automatic continuation. |
| Force permission denial, disk full, close failure and no SFTP | Each error names its cause where known. No false success or damaged original. Shell remains usable. Retry succeeds once the fault clears. |
| Cancel a native drag, decline a replacement, test a link loop and a conflicting filename | No unintended write, deletion, duplicate job or escape from the selected folder. Report every skipped item. |
| Transfer 1 GiB while typing with monitoring active | Memory stays bounded as file size grows. The queue responds to pause within one second on the test LAN. Record p95 input latency against an idle baseline. |
