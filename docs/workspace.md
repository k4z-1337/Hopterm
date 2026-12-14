# Resume workspace

## Named workspaces

Choose **Session → Saved workspaces**, enter a name and save. Select a workspace to preview all destinations, then **Open in new tabs**. Local folders, saved SSH and SFTP-only sessions with verified server keys, selected panes and sidebar choices are stored in `workspaces-v1.json` on this device. Use up to 64 names and 32 tabs per workspace. Give each snapshot a unique name. Removing one leaves open tabs alone.

HopTerm opens fresh sessions. External clients, unsaved hosts, credentials, shell history, tmux tokens and tunnels stay out of this file. Accounts and keys must still match. If a tab needs authentication, choose **Reconnect**. To reattach an existing tmux shell use startup recovery instead.

## Startup recovery

Use **Session → Resume workspace…** or **Settings → General → Offer to resume my workspace on startup**. The option starts off. Opening the app presents the previous layout for review. Nothing reconnects until you choose **Resume workspace**.

![Resume workspace in the Windows app with sample tabs](../design/resume.png)

## Keep a remote job running

1. Choose **Session → New SSH connection…** or edit a connection before starting it. Select **Save connection profile** and **Keep shell running on server (tmux)**. This option applies to this connection and enables local layout recovery. It cannot move an already-running process into tmux.
2. Connect and verify the host key. The status bar identifies a tmux tab. Leave that tab open when you quit HopTerm. The remote shell runs in its own named [tmux session](https://github.com/tmux/tmux/wiki/Getting-Started) on the server.
3. On reopening, choose **Resume workspace**. A matching saved login can reconnect. If a password or a vault unlock is required, use **Reattach** on the closed tab. A missing session, a different identity or an already attached client stops the attempt. **Fresh SSH tab** opens a separate login.
4. To end a persistent shell, use `exit` in that remote shell. Removing the tab forgets the shortcut and can leave the process running remotely. The close dialog includes a manual attach command.

The server needs a POSIX shell, tmux with exact session targeting and client PID support, and permission to run additional SSH commands. HopTerm uses a dedicated tmux socket and session per tab. A short SSH check confirms that the new client appears in the expected session. HopTerm samples the active pane directory every three seconds for **Follow terminal**. This mode uses the tmux server’s shell instead of the usual Bash prompt hook. Closing a laptop or losing the network can interrupt SSH. Server restarts, account policies and exiting the last tmux pane can terminate a job.

## What reopens

- **Check & reattach** tries the previously saved session after SSH verification. This label is a request to check the server. HopTerm cannot know whether a job survived before logging in.
- **Fresh SSH login** starts a new shell on that verified saved host. **Fresh shell** starts a new local process in the original starting folder when one was chosen. Ordinary SSH and local processes cannot be recovered by replaying input.
- HopTerm remembers tab order, the active split, sidebar visibility and pinned SFTP folders. An unpinned explorer follows the actual shell directory when the server provides one. Unsaved SSH profiles are omitted.
- **Later** keeps the last layout available from the Session menu. **Start fresh** replaces the saved layout. Neither action terminates a remote job. A launch from Explorer opens its requested folder first.
- [Interrupted uploads](transfers.md#pause-and-resume-files) resume when the same trusted server reconnects. Interrupted downloads have their own review. Check the account, source and destination before resuming. Tunnels, server copies and commands never restart automatically.

## Privacy

The file `resume-v1.json` in the local configuration folder contains up to 32 tab references, account and host identifiers, trusted key fingerprints, tmux identifiers and relevant paths in plain text. It does not contain passwords, private keys, terminal contents or history. Keep this directory private. Recovery is local to this installation. Database sync does not include this file. Turning off layout recovery removes the file. Close persistent tabs first.
