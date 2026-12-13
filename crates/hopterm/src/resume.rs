//! Local layout recovery. Saved profiles remain the only source of identities,
//! credentials and trust. Never replay terminal input or restart a tunnel.
pub(crate) mod collections;
pub(crate) mod store;

use crate::{
    App, Dialog, Editor, State, Tab,
    model::{Profile, Workspace, decode},
    style::*,
};
use egui::*;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

const LIMIT: usize = 32;
const MISSING: &str = "Saved host, account or trusted key changed. Skipping this tab.";
const BLOCKED: &str = "Workspace recovery is unavailable. Check the local configuration directory.";

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    pub tabs: Vec<Item>,
    pub active: usize,
    pub other: Option<usize>,
    pub other_first: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stacked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<[usize; 4]>,
    pub files: bool,
    pub sidebar: bool,
    pub collapsed: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Item {
    Local {
        start: Option<PathBuf>,
    },
    Ssh {
        profile: Uuid,
        target: String,
        fingerprint: String,
        shell: Option<Uuid>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        files_only: bool,
        pinned: Option<String>,
    },
}

impl Item {
    fn profile<'a>(&self, work: &'a Workspace) -> Option<&'a Profile> {
        let Self::Ssh {
            profile,
            target,
            fingerprint,
            ..
        } = self
        else {
            return None;
        };
        let saved = work.hosts.iter().find(|p| p.id == *profile)?;
        (saved.address.target() == *target
            && work.trust.get(&saved.address.endpoint()) == Some(fingerprint))
        .then_some(saved)
    }

    fn from_tab(tab: &Tab, work: &Workspace) -> Option<Self> {
        if tab.program.is_some() {
            return None;
        }
        let Some(p) = tab.profile.as_ref() else {
            return Some(Self::Local {
                start: tab.start_folder.clone(),
            });
        };
        let item = Self::Ssh {
            profile: p.id,
            target: p.address.target(),
            fingerprint: tab.key.clone()?,
            shell: tab.shell_id,
            files_only: tab.files_only,
            pinned: tab.pinned_folder(),
        };
        // Retain the manual tmux reference even after a profile edit.
        // Automatic restore still requires a current exact profile and pin.
        if tab.shell_id.is_none() {
            item.profile(work)?;
        }
        Some(item)
    }
}

impl Layout {
    fn valid(&self) -> bool {
        let count = self.tabs.len();
        let mut ids = std::collections::HashSet::new();
        count <= LIMIT
            && self.active < count.max(1)
            && (!self.stacked || self.other.is_some())
            && self.grid.as_ref().is_none_or(|slots| {
                self.other.is_none() && crate::panes::valid(slots, self.active, count)
            })
            && self.other.is_none_or(|n| n < count && n != self.active)
            && self.tabs.iter().all(|item| match item {
                Item::Local { start } => start
                    .as_ref()
                    .is_none_or(|p| p.is_absolute() && p.as_os_str().len() <= 65536),
                Item::Ssh {
                    profile,
                    target,
                    fingerprint,
                    shell,
                    files_only,
                    pinned,
                } => {
                    (!files_only || shell.is_none())
                        && !profile.is_nil()
                        && !target.is_empty()
                        && target.len() <= 1024
                        && !target.contains(char::is_control)
                        && decode(fingerprint).is_ok()
                        && shell.is_none_or(|id| id.get_version_num() == 4 && ids.insert(id))
                        && pinned.as_ref().is_none_or(|s| {
                            s.starts_with('/')
                                && s.len() <= 16384
                                && !s.contains(char::is_control)
                                && !s.split('/').any(|name| name == "..")
                        })
                }
            })
    }

    fn capture(app: &App) -> Self {
        let mut layout = Self {
            sidebar: app.sidebar,
            files: app.files,
            collapsed: app.collapsed,
            other_first: app.other_first,
            ..Default::default()
        };
        let mut map = [None; 4];
        for (idx, tab) in app.tabs.iter().enumerate() {
            let Some(item) = Item::from_tab(tab, &app.work) else {
                continue;
            };
            if let Some(n) = app
                .grid
                .and_then(|slots| slots.iter().position(|i| *i == idx))
            {
                map[n] = Some(layout.tabs.len());
            }
            if idx == app.active {
                layout.active = layout.tabs.len();
            }
            if app.split == Some(idx) {
                layout.other = Some(layout.tabs.len());
            }
            layout.tabs.push(item);
        }
        if layout.other == Some(layout.active) {
            layout.other = None;
        }
        if let [Some(a), Some(b), Some(c), Some(d)] = map {
            layout.grid = Some([a, b, c, d]);
        }
        layout.stacked = app.stacked && layout.other.is_some();
        layout
    }

    fn meaningful(&self) -> bool {
        !matches!(self.tabs.as_slice(), [] | [Item::Local { start: None }])
    }
}

#[derive(Default)]
pub struct Recovery {
    dir: Option<PathBuf>,
    saved: Option<Layout>,
    pending: bool,
    placeholder: bool,
    confirm_reset: bool,
    next_check: Option<Instant>,
    problem: Option<&'static str>,
}

impl Recovery {
    /// The private per-workspace folder for small local-only files.
    pub(crate) fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
    pub fn open(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self::default();
        };
        let mut state = Self {
            dir: Some(dir.to_owned()),
            ..Default::default()
        };
        match store::read(dir) {
            Ok(saved) => {
                state.pending = saved.as_ref().is_some_and(Layout::meaningful);
                state.saved = saved;
            }
            Err(e) => state.problem = Some(e),
        }
        state
    }

    pub fn issue(&self) -> Option<&'static str> {
        self.problem
    }

    pub fn can_start(&self) -> Result<(), &'static str> {
        if self.pending {
            return Err("Review the previous workspace in the Session menu first.");
        }
        if self.dir.is_none() {
            return Err(BLOCKED);
        }
        Ok(())
    }

    pub fn enabled(&self) -> bool {
        self.saved.is_some()
    }

    fn save(&mut self, layout: Layout) -> Result<(), &'static str> {
        if layout.tabs.len() > LIMIT {
            return Err("Keep up to 32 tabs for workspace recovery. The last layout is unchanged.");
        }
        if self.saved.as_ref() != Some(&layout) {
            store::write(self.dir.as_deref().ok_or(BLOCKED)?, &layout)?;
            self.saved = Some(layout);
        }
        self.problem = None;
        Ok(())
    }

    fn disable(&mut self) -> Result<(), &'static str> {
        store::clear(self.dir.as_deref().ok_or(BLOCKED)?)?;
        self.saved = None;
        self.pending = false;
        self.problem = None;
        Ok(())
    }
}

impl App {
    pub fn offer_layout(&mut self, ctx: &Context, cwd: Option<PathBuf>) {
        if self.recovery.pending && cwd.is_none() {
            // No process runs behind the startup choice. The rest of the
            // window still expects one tab during its first layout pass.
            self.recovery.placeholder = true;
            self.add(Tab::empty(1, "Workspace".into()));
            self.dialog = Some(Dialog::Resume);
        } else {
            self.local_at(ctx, cwd);
            if self.recovery.pending {
                self.tell("Previous workspace available in Session → Resume workspace.");
            } else {
                self.offer_recovery();
            }
        }
    }

    pub fn remember_layout(&mut self, ctx: &Context, force: bool) {
        if !self.recovery.enabled()
            || self.recovery.pending
            || self.smoke.is_some()
            || self.fatal.is_some()
        {
            return;
        }
        let now = Instant::now();
        if !force
            && let Some(next) = self.recovery.next_check
            && next > now
        {
            ctx.request_repaint_after(next - now);
            return;
        }
        // Bound disk activity, skip identical snapshots and recheck only
        // after another UI change or a close request.
        self.recovery.next_check = Some(now + Duration::from_secs(2));
        let layout = Layout::capture(self);
        if let Err(e) = self.recovery.save(layout) {
            if self.recovery.problem != Some(e) {
                self.tell(e);
            }
            self.recovery.problem = Some(e);
        }
    }

    pub fn reserve_shell(
        &mut self,
        p: &Profile,
        fingerprint: &str,
        token: Uuid,
    ) -> Result<(), &'static str> {
        self.recovery.can_start()?;
        let mut layout = Layout::capture(self);
        layout.active = layout.tabs.len();
        layout.tabs.push(Item::Ssh {
            profile: p.id,
            target: p.address.target(),
            fingerprint: fingerprint.to_owned(),
            shell: Some(token),
            files_only: false,
            pinned: None,
        });
        self.recovery.save(layout)
    }

    pub fn enable_layout(&mut self) -> Result<(), &'static str> {
        if self.recovery.pending {
            return Err("Review the previous workspace in the Session menu first.");
        }
        self.recovery.save(Layout::capture(self))
    }

    pub fn recovery_setting(&mut self, ui: &mut Ui) {
        let mut enabled = self.recovery.enabled();
        let live = self.tabs.iter().any(|t| t.shell_id.is_some());
        let toggle = ui
            .add_enabled_ui(!live && !self.recovery.pending, |ui| {
                check(ui, &mut enabled, "Offer to resume my workspace on startup")
            })
            .inner;
        if toggle.clicked() {
            let result = if enabled {
                self.enable_layout()
            } else {
                self.recovery.disable()
            };
            if let Err(e) = result {
                self.tell(e);
            }
        }
        ui.weak(if live {
            "Close persistent tabs before disabling recovery."
        } else if self.recovery.pending {
            "Review the previous workspace from the Session menu first."
        } else {
            "Remember local folders, saved SSH tabs and split panes on this device."
        });
        if let Some(e) = self.recovery.problem {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
    }

    fn restore_layout(&mut self, ctx: &Context, layout: &Layout) {
        let mut map = vec![None; layout.tabs.len()];
        let mut missed = 0;
        let mut logins = 0;
        for (n, item) in layout.tabs.iter().enumerate() {
            let before = self.tabs.len();
            match item {
                Item::Local { start } => {
                    if start
                        .as_deref()
                        .is_some_and(|p| !crate::launch::directory(p))
                    {
                        missed += 1;
                        continue;
                    }
                    self.local_at(ctx, start.clone());
                }
                Item::Ssh {
                    shell,
                    files_only,
                    pinned,
                    fingerprint,
                    ..
                } => {
                    let Some(profile) = item.profile(&self.work).cloned() else {
                        missed += 1;
                        continue;
                    };
                    let mut editor = Editor::new(profile.clone());
                    let id = self.serial + 1;
                    let mut tab = Tab::empty(id, profile.address.name.clone());
                    tab.profile = Some(profile);
                    tab.state = State::Closed;
                    tab.key = Some(fingerprint.clone());
                    tab.shell_id = *shell;
                    tab.files_only = *files_only;
                    editor.files_only = *files_only;
                    tab.restore_folder = pinned.clone();
                    self.add(tab);
                    editor.reconnect = Some(id);
                    if let Err(reason) = self.connect(&mut editor) {
                        self.tabs[before].error =
                            Some(format!("{reason} Choose Reconnect to continue."));
                        logins += 1;
                    }
                }
            }
            map[n] = Some(before);
        }
        if let Some(active) = map
            .get(layout.active)
            .copied()
            .flatten()
            .or_else(|| map.iter().flatten().copied().next())
        {
            self.split = None;
            self.grid = None;
            self.select(active);
            self.split = layout.other.and_then(|n| map[n]).filter(|i| *i != active);
            self.other_first = layout.other_first;
            self.stacked = layout.stacked && self.split.is_some();
            if let Some(slots) = layout.grid
                && let [Some(a), Some(b), Some(c), Some(d)] = slots.map(|n| map[n])
                && [a, b, c, d].contains(&active)
            {
                self.grid = Some([a, b, c, d]);
            }
            self.files = layout.files
                && self.tabs[active].profile.is_some()
                && !self.tabs[active].files_only;
            self.sidebar = layout.sidebar;
            self.collapsed = layout.collapsed;
        }
        if missed + logins > 0 {
            self.tell(format!(
                "{missed} skipped · {logins} waiting for login. Use Reconnect on those tabs."
            ));
        }
    }

    // Exercise the real recovery dialog with disposable example profiles.
    // There is no persistent server or saved login in the screenshot fixture.
    pub fn preview_layout(&mut self) {
        assert!(self.work.hosts.is_empty());
        for tab in &self.tabs {
            if let Some(profile) = &tab.profile {
                self.work.hosts.push(profile.clone());
            }
        }
        let mut layout = Layout::capture(self);
        if let Some(Item::Ssh { shell, .. }) = layout.tabs.first_mut() {
            *shell = Some(Uuid::new_v4());
        }
        self.recovery.saved = Some(layout);
        self.recovery.pending = true;
        self.dialog = Some(Dialog::Resume);
    }

    pub fn workspace_panel(&mut self, ui: &mut Ui) -> bool {
        ui.heading("Resume workspace");
        if !self.recovery.pending {
            self.recovery_setting(ui);
            ui.label("Choose Keep shell running when connecting to a server with tmux. Other tabs start a fresh shell.");
            return confirm(ui, "Done", Icon::Check).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape));
        }
        let Some(layout) = self.recovery.saved.as_ref() else {
            return true;
        };
        let transfers = self.interrupted().len();
        let count = layout
            .tabs
            .iter()
            .filter(|t| matches!(t, Item::Ssh { shell: Some(_), .. }))
            .count();
        ui.weak(format!(
            "{} tabs   ·   {} to reattach   ·   {} interrupted transfers",
            layout.tabs.len(),
            count,
            transfers
        ));
        rule(ui);
        ScrollArea::vertical().max_height(200.).show(ui, |ui| {
            for item in &layout.tabs {
                let (title, desc) = match item {
                    Item::Local { start } => (
                        start
                            .as_ref()
                            .map_or_else(|| "Local terminal".into(), |p| p.display().to_string()),
                        "Fresh shell",
                    ),
                    Item::Ssh {
                        target,
                        shell,
                        files_only,
                        ..
                    } => (
                        item.profile(&self.work).map_or_else(
                            || target.clone(),
                            |p| format!("{}   ·   {target}", p.address.name),
                        ),
                        if item.profile(&self.work).is_none() {
                            "Unavailable"
                        } else if *files_only {
                            "SFTP only"
                        } else if shell.is_some() {
                            "Check & reattach"
                        } else {
                            "Fresh SSH login"
                        },
                    ),
                };
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 151.).max(70.);
                    ui.allocate_ui_with_layout(
                        vec2(width, 23.),
                        egui::Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(width);
                            let (r, _) = ui.allocate_exact_size(vec2(22., 22.), Sense::hover());
                            crate::chrome::icon(
                                ui,
                                if matches!(item, Item::Local { .. }) {
                                    "terminal"
                                } else {
                                    "host"
                                },
                                r.center(),
                                muted(ui),
                            );
                            ui.add(Label::new(&title).truncate()).on_hover_text(&title);
                        },
                    );
                    ui.colored_label(
                        if desc == "Check & reattach" {
                            accent(ui)
                        } else {
                            muted(ui)
                        },
                        desc,
                    );
                });
            }
        });
        rule(ui);
        ui.label("HopTerm checks the saved host keys before connecting. A missing tmux shell stays closed. No commands or tunnels restart.");
        if transfers > 0 {
            ui.weak("Review interrupted transfers separately before continuing.");
        }
        if layout
            .tabs
            .iter()
            .any(|item| matches!(item, Item::Ssh { .. }) && item.profile(&self.work).is_none())
        {
            ui.colored_label(ui.visuals().warn_fg_color, MISSING);
            for item in &layout.tabs {
                if let Item::Ssh {
                    shell: Some(token), ..
                } = item
                    && item.profile(&self.work).is_none()
                {
                    ui.label(
                        "Copy the manual command before continuing. This shortcut will be removed.",
                    );
                    ui.monospace(format!("tmux -L hopterm-{} attach", token.simple()));
                }
            }
        }
        if self.recovery.confirm_reset {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Starting fresh forgets all shortcuts here. It leaves remote shells running.",
            );
        }
        let (restore, fresh, later) = ui
            .horizontal_wrapped(|ui| {
                (
                    confirm(ui, "Resume workspace", Icon::Play).clicked(),
                    action_button(
                        ui,
                        if self.recovery.confirm_reset {
                            "Forget layout"
                        } else {
                            "Start fresh"
                        },
                        Icon::Terminal,
                    )
                    .on_hover_text("Replace this local layout. Remote shells are not terminated.")
                    .clicked(),
                    ui.add(ActionButton::new("Later")).clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape)),
                )
            })
            .inner;
        if !(restore || fresh || later) {
            return false;
        }
        if fresh && count > 0 && !self.recovery.confirm_reset {
            self.recovery.confirm_reset = true;
            return false;
        }
        self.recovery.confirm_reset = false;
        let layout = layout.clone();
        if std::mem::take(&mut self.recovery.placeholder) {
            self.tabs.clear();
            self.active = 0;
        }
        self.recovery.pending = later;
        if restore {
            self.restore_layout(ui.ctx(), &layout);
        }
        if self.tabs.is_empty() {
            self.local(ui.ctx());
        }
        if !later {
            self.remember_layout(ui.ctx(), true);
        }
        self.offer_recovery();
        true
    }
}
