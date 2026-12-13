//! One set of actions for the menus, command palette and shortcuts.
use super::{App, Dialog, Editor, Profile, State, Theme, dialogs::Master, style::*};
use egui::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    Open,
    New,
    Local,
    LocalFolder,
    Sftp,
    Clients,
    Collections,
    ResourceDetails,
    Resume,
    Import,
    Duplicate,
    Reconnect,
    Close,
    Hosts,
    Files,
    Sidebar,
    Split,
    Switch,
    Previous,
    Theme,
    Monitor,
    Commands,
    Search,
    Transfers,
    Tunnels,
    Vpn,
    Macros,
    Transcript,
    Highlight,
    Clipboard,
    Stacked,
    Grid,
    Detach,
    Vault,
    Backups,
    Settings,
    Help,
    Updates,
    Changelog,
    Host(usize),
    Tab(usize),
}
use CommandId as Cmd;
const SESSION: &[(Cmd, &str, &str)] = &[
    (Cmd::Open, "Open session…", ""),
    (Cmd::New, "New SSH connection…", "Ctrl+Shift+N"),
    (Cmd::Sftp, "New SFTP connection…", ""),
    (Cmd::Local, "Local terminal", "Ctrl+Shift+T"),
    (Cmd::LocalFolder, "Open local folder…", "Ctrl+Shift+O"),
    (Cmd::Clients, "Shells & other clients…", ""),
    (Cmd::Collections, "Saved workspaces…", ""),
    (Cmd::Resume, "Resume workspace…", ""),
    (Cmd::Import, "Import SSH hosts…", ""),
    (Cmd::Duplicate, "Duplicate session", ""),
    (Cmd::Reconnect, "Reconnect", ""),
    (Cmd::Switch, "Next tab", "Ctrl+Tab"),
    (Cmd::Previous, "Previous tab", "Ctrl+Shift+Tab"),
    (Cmd::Close, "Close tab", "Ctrl+Shift+W"),
];
const VIEW: &[(Cmd, &str, &str)] = &[
    (Cmd::Hosts, "Hosts", ""),
    (Cmd::Files, "File explorer", ""),
    (Cmd::Sidebar, "Toggle sidebar", ""),
    (Cmd::Split, "Toggle split", "Ctrl+Shift+D"),
    (Cmd::Stacked, "Stack panes", ""),
    (Cmd::Detach, "Detach or return terminal", ""),
    (Cmd::Grid, "Four panes", "Ctrl+Shift+4"),
    (Cmd::ResourceDetails, "Resource details…", ""),
    (Cmd::Monitor, "Toggle resources", ""),
    (Cmd::Theme, "Switch light / dark", ""),
];
const TOOLS: &[(Cmd, &str, &str)] = &[
    (Cmd::Commands, "Commands…", "Ctrl+K"),
    (Cmd::Search, "Find in terminal…", "Ctrl+Shift+F"),
    (Cmd::Transfers, "Transfers…", ""),
    (Cmd::Tunnels, "SSH tunnels…", ""),
    (Cmd::Vpn, "WireGuard VPN…", ""),
    (Cmd::Macros, "Macros & broadcast…", ""),
    (Cmd::Transcript, "Terminal transcript…", ""),
    (Cmd::Highlight, "Highlight & scrolling…", ""),
    (Cmd::Clipboard, "Clipboard requests…", ""),
    (Cmd::Vault, "Saved passwords…", ""),
    (Cmd::Backups, "Sync & backups…", ""),
    (Cmd::Settings, "Settings…", "Ctrl+,"),
];
const HELP: &[(Cmd, &str, &str)] = &[
    (Cmd::Help, "Explore HopTerm", "F1"),
    (Cmd::Changelog, "What’s new", ""),
    (Cmd::Updates, "Check for updates…", ""),
];

type Menu = (&'static str, &'static [(Cmd, &'static str, &'static str)]);
pub const MENUS: [Menu; 4] = [
    ("Session", SESSION),
    ("View", VIEW),
    ("Tools", TOOLS),
    ("Help", HELP),
];

impl CommandId {
    pub fn glyph(self) -> &'static str {
        match self {
            Cmd::Host(_) | Cmd::Hosts => "host",
            Cmd::Tab(_) | Cmd::Local | Cmd::Commands => "terminal",
            Cmd::New => "plus",
            Cmd::Files | Cmd::LocalFolder | Cmd::Import | Cmd::Sftp => "folder",
            Cmd::Vault => "lock",
            Cmd::Backups => "cloud",
            Cmd::Settings => "settings",
            Cmd::Split | Cmd::Stacked | Cmd::Grid => "split",
            Cmd::Macros => "terminal",
            Cmd::Transcript => "download",
            Cmd::Highlight => "settings",
            Cmd::Sidebar => "sidebar",
            Cmd::Reconnect | Cmd::Resume => "refresh",
            Cmd::Close => "close",
            Cmd::Theme => "sun",
            Cmd::Monitor | Cmd::ResourceDetails => "signal",
            Cmd::Clients => "terminal",
            Cmd::Collections => "folder",
            Cmd::Transfers | Cmd::Updates => "download",
            Cmd::Tunnels => "host",
            Cmd::Vpn => "lock",
            Cmd::Previous => "back",
            Cmd::Duplicate => "copy",
            _ => "right",
        }
    }
}

pub struct Picker {
    commands: bool,
    query: String,
    cursor: usize,
    first: bool,
}
impl Picker {
    fn new(commands: bool) -> Self {
        Self {
            commands,
            query: String::new(),
            cursor: 0,
            first: true,
        }
    }
    pub fn show(&mut self, ui: &mut Ui, app: &App) -> Option<Cmd> {
        ui.heading(if self.commands {
            "Command palette"
        } else {
            "Open a session"
        });
        let text = ui.add(
            TextEdit::singleline(&mut self.query)
                .hint_text("Search commands, tabs and saved hosts")
                .desired_width(f32::INFINITY),
        );
        if self.first {
            text.request_focus();
            self.first = false;
        }
        if text.changed() {
            self.cursor = 0
        }
        let query = self.query.trim().to_lowercase();
        let mut entries = Vec::new();
        let mut add = |cmd: Cmd, name: String, hint: String| {
            if app.enabled(cmd) && name.to_lowercase().contains(&query) {
                entries.push((cmd, name, hint))
            }
        };
        if !self.commands {
            add(
                Cmd::New,
                "New SSH connection…".into(),
                "Ctrl+Shift+N".into(),
            );
            add(
                Cmd::Clients,
                "Shells & other clients…".into(),
                "RDP, VNC, X11…".into(),
            );
            add(Cmd::Sftp, "New SFTP connection…".into(), String::new());
            add(Cmd::Local, "Local terminal".into(), "Ctrl+Shift+T".into());
            add(
                Cmd::LocalFolder,
                "Open local folder…".into(),
                "Ctrl+Shift+O".into(),
            );
        }
        for (i, h) in app.work.hosts.iter().enumerate() {
            let a = &h.address;
            add(
                Cmd::Host(i),
                format!("{}   ·   {}", a.name, a.target()),
                "Connect".into(),
            );
        }
        for (i, t) in app.tabs.iter().enumerate() {
            add(
                Cmd::Tab(i),
                format!("Tab {}   ·   {}", t.id, t.name),
                if app.active == i { "Current" } else { "Switch" }.into(),
            );
        }
        if self.commands {
            for (_, menu) in MENUS {
                for &(cmd, name, hint) in menu {
                    if cmd != Cmd::Commands {
                        add(cmd, name.into(), hint.into())
                    }
                }
            }
        }
        if entries.is_empty() {
            ui.weak("No matches");
            return None;
        }
        let down = ui.input(|i| i.key_pressed(Key::ArrowDown));
        let up = ui.input(|i| i.key_pressed(Key::ArrowUp));
        self.cursor = (self.cursor + entries.len() + down as usize - up as usize) % entries.len();
        let mut next = ui
            .input(|i| i.key_pressed(Key::Enter))
            .then(|| entries[self.cursor].0);
        ScrollArea::vertical()
            .id_salt("commands")
            .max_height(297.)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for (i, (cmd, name, hint)) in entries.iter().enumerate() {
                    let r = row(ui, cmd.glyph(), name, hint, i == self.cursor);
                    if (down || up || text.changed()) && i == self.cursor {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() {
                        next = Some(*cmd)
                    }
                }
            });
        next
    }
}
impl App {
    pub fn enabled(&self, cmd: Cmd) -> bool {
        let t = &self.tabs[self.active];
        match cmd {
            Cmd::Files => t.profile.is_some(),
            Cmd::Monitor | Cmd::ResourceDetails => t.supports_monitor(),
            Cmd::Search
            | Cmd::Detach
            | Cmd::Transcript
            | Cmd::Highlight
            | Cmd::Clipboard
            | Cmd::Macros => !t.files_only,
            Cmd::Switch | Cmd::Previous => self.tabs.len() > 1,
            Cmd::Reconnect => t.state == State::Closed,
            _ => true,
        }
    }
    pub fn run(&mut self, cmd: Cmd, ctx: &Context) {
        if !self.enabled(cmd) {
            return;
        }
        match cmd {
            Cmd::Open | Cmd::Commands => {
                self.dialog = Some(Dialog::Picker(Picker::new(cmd == Cmd::Commands)))
            }
            Cmd::New => {
                self.dialog = Some(Dialog::Editor(Box::new(Editor::new(Profile::default()))))
            }
            Cmd::Clients => self.dialog = Some(Dialog::Clients(Box::default())),
            Cmd::Collections => {
                self.dialog = Some(Dialog::Collections(Box::new(
                    crate::resume::collections::Panel::new(self),
                )))
            }
            Cmd::ResourceDetails => self.resource_details(),
            Cmd::Sftp => {
                let mut edit = Editor::new(Profile::default());
                edit.files_only = true;
                self.dialog = Some(Dialog::Editor(Box::new(edit)));
            }
            Cmd::Duplicate => self.duplicate(self.active, ctx),
            Cmd::Reconnect => self.reconnect(self.active, ctx),
            Cmd::Local => self.local(ctx),
            Cmd::Resume => self.dialog = Some(Dialog::Resume),
            Cmd::Import => self.dialog = Some(Dialog::Import(Box::default())),
            Cmd::LocalFolder => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Open in HopTerm")
                    .pick_folder()
                {
                    self.local_at(ctx, Some(path));
                }
            }
            Cmd::Close => self.request_close(self.active, ctx),
            Cmd::Hosts | Cmd::Files => {
                self.sidebar = true;
                self.files = cmd == Cmd::Files && !self.tabs[self.active].files_only;
                self.files_focus = cmd == Cmd::Files;
                self.tabs[self.active].files.invalidate();
                ctx.memory_mut(|m| m.stop_text_input());
            }
            Cmd::Sidebar => {
                self.sidebar = !self.sidebar;
                self.files_focus = false;
                self.tabs[self.active].files.invalidate();
                self.tabs[self.active].terminal.request_focus();
            }
            Cmd::Split => self.toggle_split(ctx),
            Cmd::Stacked => self.stack_panes(ctx),
            Cmd::Grid => self.four_panes(ctx),
            Cmd::Detach => self.toggle_detached(ctx),
            Cmd::Macros | Cmd::Transcript | Cmd::Highlight | Cmd::Clipboard => {
                self.open_terminal_tools(cmd)
            }
            Cmd::Settings => {
                #[cfg(windows)]
                {
                    self.explorer_status = None;
                }
                self.dialog = Some(Dialog::Settings);
            }
            Cmd::Transfers => self.dialog = Some(Dialog::Transfers),
            Cmd::Vpn => self.dialog = Some(Dialog::Vpn(Box::new(crate::vpn::Panel::open(self)))),
            Cmd::Tunnels => self.dialog = Some(Dialog::Tunnels(self.tunnel_target())),
            Cmd::Backups => self.dialog = Some(Dialog::Sync(Box::default())),
            Cmd::Vault => {
                if self.unlocked {
                    self.lock();
                    self.tell("Vault locked");
                } else {
                    self.dialog = Some(Dialog::Master(Master::default()))
                }
            }
            Cmd::Switch => self.select((self.active + 1) % self.tabs.len()),
            Cmd::Previous => self.select((self.active + self.tabs.len() - 1) % self.tabs.len()),
            Cmd::Host(i) => {
                if let Some(p) = self.work.hosts.get(i) {
                    self.open_profile(p.clone())
                }
            }
            Cmd::Tab(i) => {
                if i < self.tabs.len() {
                    self.select(i)
                }
            }
            Cmd::Changelog => self.dialog = Some(Dialog::Changelog),
            Cmd::Updates => {
                if self.updates.badge().is_none() {
                    self.updates.check_now();
                }
                self.dialog = Some(Dialog::Updates);
            }
            Cmd::Help => self.dialog = Some(Dialog::Help),
            Cmd::Search => {
                self.files_focus = false;
                self.tabs[self.active].terminal.open_search();
            }
            Cmd::Monitor => self.collapsed = !self.collapsed,
            Cmd::Theme => {
                let previous = self.work.settings.clone();
                self.work.settings.theme = if self.work.settings.theme == Theme::Paper {
                    Theme::Midnight
                } else {
                    Theme::Paper
                };
                self.save_settings(ctx, previous);
            }
        }
    }
    pub fn shortcuts(&mut self, ctx: &Context) {
        if self.enabled(Cmd::Files)
            && ctx.input_mut(|i| i.modifiers.is_none() && i.consume_key(Modifiers::NONE, Key::F6))
        {
            if self.files && self.sidebar && self.files_focus {
                self.files_focus = false;
                ctx.memory_mut(|m| m.stop_text_input());
                self.tabs[self.active].terminal.request_focus();
            } else {
                self.run(Cmd::Files, ctx);
            }
            return;
        }
        let both = Modifiers::COMMAND | Modifiers::SHIFT;
        for (m, key, cmd) in [
            (both, Key::N, Cmd::New),
            (both, Key::T, Cmd::Local),
            (both, Key::O, Cmd::LocalFolder),
            (both, Key::W, Cmd::Close),
            (both, Key::D, Cmd::Split),
            (both, Key::Num4, Cmd::Grid),
            (Modifiers::COMMAND, Key::Comma, Cmd::Settings),
            (Modifiers::CTRL | Modifiers::SHIFT, Key::Tab, Cmd::Previous),
            (Modifiers::CTRL, Key::Tab, Cmd::Switch),
            (Modifiers::COMMAND, Key::K, Cmd::Commands),
            (Modifiers::NONE, Key::F1, Cmd::Help),
        ] {
            if ctx.input_mut(|i| i.consume_key(m, key)) {
                self.run(cmd, ctx);
                break;
            }
        }
    }
    pub(super) fn duplicate(&mut self, index: usize, ctx: &Context) {
        if let Some(p) = self.tabs[index].profile.clone() {
            self.reopen_session(p, None, self.tabs[index].files_only);
        } else if let Some(program) = self.tabs[index].program.clone() {
            self.add(super::Tab::client(self.serial + 1, ctx, program));
        } else {
            self.local_at(ctx, self.tabs[index].start_folder.clone());
        }
    }
}
