# Terminal tools

Open **Tools** or press **Ctrl+K** and type the name of a tool. Use ⌘ on macOS.

## Copy, paste and find text

Right-click inside a terminal, including a split pane or detached window. If a program handles mouse clicks itself, hold **Shift** while right-clicking to open HopTerm’s menu. Press **Esc** to dismiss it.

- **Copy** keeps the current selection. Drag across text, double-click a word or triple-click a line to select it. Copy stays disabled until you select text.
- **Paste** sends clipboard text to this pane. HopTerm asks you to review line breaks and tabs, removes trailing line breaks, and rejects unsafe controls or text over 64 KiB. To upload files from the clipboard, use the server file list.
- **Select all** includes this pane’s available scrollback. Choose **Copy** afterward to copy it.
- **Copy line** captures the line you clicked, including wrapped text. It stays the same if new output scrolls into view.
- **Copy screen** copies just the visible rows, even when you’ve scrolled up.
- **Find…** opens search in this pane. You can also press **Ctrl+Shift+F**.

## Move a terminal to another window

Choose **View → Detach or return terminal** on a connected tab. Move the new window to another display or resize it independently. The main workspace keeps the tab, server explorer, file transfers and resource graphs. Use **Show window** in the original pane to bring the terminal forward.

Choose **Return to tab** in either window or close the detached window. The connection and history stay open. Closing the original tab ends the session. Disconnected terminals return to the main window for reconnect. Detached windows stay separate from synchronized scrolling and are not recreated on restart.

## Send a command to several tabs

1. Open the terminals and check that each is at a shell prompt. Avoid sending text into a password prompt or an interactive editor.
2. Choose **Tools → Macros & broadcast**. Type a command such as `pwd`, or select a saved macro.
3. Check the destination tabs. Only the current tab starts selected when it is ready. Check **Press Enter after the last line** if you want to submit it. Each earlier line break sends Enter.
4. Click **Review input**. Check the text and every tab number, hostname and account. Confirm the checkbox if shown, then choose **Send once**.

You can mix local shells and SSH sessions in the same broadcast. Choose commands that work in every selected shell. Check each destination by its tab number, especially if two tabs connect to the same host.

If a selected session closes, reconnects or loses its trusted key during review, HopTerm crosses it out and disables **Send once** for the whole group. Choose **Back**. Unchanged tabs stay selected. Select the new connection explicitly if you want to include it, then review the input again.

HopTerm rechecks every target before sending one block to each chosen tab. Further keystrokes go only to the focused terminal. Delivery can fail partway through a group. Check the output in each terminal before retrying. The app cannot confirm a command succeeded.

**Save** stores the named text locally in plain text. It never saves targets or the final Enter choice. Choose **New text** before creating a separate macro. Select an existing macro to update it, or choose **Delete** and confirm. Keep credentials out of the editor. Each macro supports up to 256 lines and 16 KiB. Tabs, control characters and a final line break are refused.

## Save terminal output

In **Tools → Terminal transcript**, acknowledge that output can include secrets, then pick a new filename in a private folder.

- **Start recording** writes subsequent output from this tab. Return to the same panel and choose **Stop recording** to finish. Recording stops on disconnect or tab close.
- **Save scrollback** exports the current screen and available history. Older history can expire.
- **Save selection** exports the selected terminal text.

Recording captures printed text, including commands echoed by the shell. It excludes raw keyboard events and control sequences. Full-screen programs and progress bars can produce repeated output. Recording stops if the destination cannot keep up. Existing files are never overwritten. Check the saved file before sharing it. Logs are separate from the password vault and database sync.

## Highlight important text

Choose **Tools → Highlight & scrolling**. Load the example rules or choose **Add rule** and enter a word. Select a color and choose **Apply**. Enable **Case** for case-sensitive matching. Enable **Regex** for regular expressions such as `\b5[0-9]{2}\b` to highlight three-digit codes starting with 5. Rules match one displayed row at a time. The first matching color wins. Up to eight rules apply to all tabs.

Enable **Scroll visible terminal panes together** to mirror the mouse wheel or Shift+Page Up and Shift+Page Down across split panes. Each pane stops at the limits of its own history. Programs that handle their own mouse input or use an alternate screen can handle scrolling separately.

Macros and display preferences stay on this computer in `terminal-tools.json`, and the Smart colors off switch in `terminal-colors.json`. They are excluded from database sync and encrypted profile backups.

## Review a clipboard request

Some terminal programs use OSC 52 to send text to a local clipboard. **Tools → Clipboard requests** lets you enable this for the current tab until disconnect. It starts off. Each suggestion requires a separate review. Return to the panel and click **Copy once** or **Discard**. A later suggestion cannot replace a pending one.

Terminal programs cannot read the clipboard through OSC 52. Suggestions support up to 4 KiB of UTF-8 text. Check for line breaks before pasting into another shell.
