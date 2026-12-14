//! Settings: a fixed-size dialog with a page list on the left. Every page
//! scrolls on its own. Drawing uses plain fills so Remote Desktop and the GDI
//! renderer stay cheap.
#[cfg(windows)]
use super::warn;
use super::{Action, App, Dialog, Master, VaultLock, rule};
use crate::style::check;
use crate::{
    actions::CommandId,
    appearance::{Accent, Density, THEMES, ThemeDef},
    chrome,
    style::{ActionButton, Icon, action_button, choice, color, confirm, line, muted},
};
use egui::*;

pub(super) const WIDTH: f32 = 680.;
const HEIGHT: f32 = 540.;
const NAV: f32 = 158.;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    General,
    Appearance,
    Terminal,
    Security,
    Sync,
    Shortcuts,
}

impl Page {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Terminal,
        Self::Security,
        Self::Sync,
        Self::Shortcuts,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::Security => "Security",
            Self::Sync => "Sync & backups",
            Self::Shortcuts => "Shortcuts",
        }
    }
    fn glyph(self) -> &'static str {
        match self {
            Self::General => "settings",
            Self::Appearance => "moon",
            Self::Terminal => "terminal",
            Self::Security => "lock",
            Self::Sync => "cloud",
            Self::Shortcuts => "more",
        }
    }
}

/// The last page stays selected until the app quits. It is not saved.
fn page_id() -> Id {
    Id::new("hopterm-settings-page")
}

fn section(ui: &mut Ui, title: &str, note: &str) {
    ui.label(
        RichText::new(title)
            .font(chrome::bold(14.))
            .color(ui.visuals().strong_text_color()),
    );
    if !note.is_empty() {
        ui.weak(note);
    }
    ui.add_space(1.);
}

fn gap(ui: &mut Ui) {
    ui.add_space(6.);
    rule(ui);
    ui.add_space(2.);
}

fn nav(ui: &mut Ui, page: Page, selected: bool) -> Response {
    let label = page.label();
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, label));
    if !ui.is_rect_visible(r) {
        return resp;
    }
    let v = ui.visuals();
    let p = ui.painter();
    let fill = r.shrink2(vec2(4., 0.));
    if selected {
        p.rect_filled(fill, 4., v.selection.bg_fill);
        p.rect_filled(
            Rect::from_min_size(
                fill.left_top() + vec2(0., 7.),
                vec2(3., fill.height() - 14.),
            ),
            1.,
            v.hyperlink_color,
        );
    } else if resp.hovered() || resp.has_focus() {
        p.rect_filled(fill, 4., v.widgets.hovered.bg_fill);
    }
    let tint = if selected {
        v.hyperlink_color
    } else {
        muted(ui)
    };
    chrome::icon(ui, page.glyph(), r.left_center() + vec2(22., 0.), tint);
    p.text(
        r.left_center() + vec2(39., 0.),
        Align2::LEFT_CENTER,
        label,
        if selected {
            chrome::bold(13.)
        } else {
            FontId::proportional(13.)
        },
        v.text_color(),
    );
    resp
}

/// A preview drawn in the theme's own colors: four swatches and the name.
fn theme_card(ui: &mut Ui, def: &ThemeDef, selected: bool, width: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 46.), Sense::click());
    resp.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, def.name)
    });
    if !ui.is_rect_visible(r) {
        return resp;
    }
    let p = ui.painter();
    let pal = &def.palette;
    p.rect_filled(r, 5., color(pal.panel));
    let strip = Rect::from_min_size(r.min + vec2(8., 8.), vec2(r.width() - 16., 13.));
    let step = strip.width() / 4.;
    for (i, c) in [def.terminal.background, pal.base, pal.link, pal.good]
        .into_iter()
        .enumerate()
    {
        let x = strip.left() + step * i as f32;
        p.rect_filled(
            Rect::from_min_max(pos2(x, strip.top()), pos2(x + step, strip.bottom())),
            0.,
            color(c),
        );
    }
    p.rect_stroke(
        strip,
        0.,
        Stroke::new(1.0f32, color(pal.border)),
        StrokeKind::Outside,
    );
    p.text(
        pos2(r.left() + 8., r.bottom() - 13.),
        Align2::LEFT_CENTER,
        def.name,
        FontId::proportional(12.),
        color(pal.ink),
    );
    let accent = ui.visuals().hyperlink_color;
    if selected {
        Icon::Check.paint(ui, pos2(r.right() - 12., r.bottom() - 13.), color(pal.link));
    }
    let stroke = if selected {
        Stroke::new(2.0f32, accent)
    } else if resp.hovered() || resp.has_focus() {
        Stroke::new(1.0f32, accent)
    } else {
        Stroke::new(1.0f32, line(ui))
    };
    p.rect_stroke(r, 5., stroke, StrokeKind::Inside);
    resp
}

fn chip(ui: &mut Ui, label: &str, swatch: u32, selected: bool) -> Response {
    let v = ui.visuals();
    let text =
        ui.painter()
            .layout_no_wrap(label.into(), FontId::proportional(12.5), v.text_color());
    let (r, resp) = ui.allocate_exact_size(vec2(text.size().x + 36., 26.), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, label));
    if !ui.is_rect_visible(r) {
        return resp;
    }
    let v = ui.visuals();
    let fill = if selected {
        v.selection.bg_fill
    } else if resp.hovered() || resp.has_focus() {
        v.widgets.hovered.bg_fill
    } else {
        v.faint_bg_color
    };
    let stroke = if selected {
        Stroke::new(1.5f32, v.hyperlink_color)
    } else {
        Stroke::new(1.0f32, line(ui))
    };
    let p = ui.painter();
    p.rect(r, 13., fill, stroke, StrokeKind::Inside);
    p.circle_filled(r.left_center() + vec2(14., 0.), 6., color(swatch));
    p.galley(
        pos2(r.left() + 26., r.center().y - text.size().y / 2.),
        text,
        v.text_color(),
    );
    resp
}

impl App {
    pub(super) fn settings(&mut self, ui: &mut Ui) -> Action {
        let ctx = ui.ctx().clone();
        let mut page = ctx
            .data(|d| d.get_temp::<Page>(page_id()))
            .unwrap_or_default();
        let total = (ctx.content_rect().height() - 72.).clamp(240., HEIGHT);
        let top = ui.cursor().top();
        ui.heading("Settings");
        rule(ui);
        let footer = 44.;
        let body = (total - (ui.cursor().top() - top) - footer).max(120.);
        let width = ui.available_width();
        let mut action = Action::Stay;
        ui.allocate_ui_with_layout(vec2(width, body), Layout::left_to_right(Align::Min), |ui| {
            ui.set_min_size(vec2(width, body));
            ui.allocate_ui_with_layout(vec2(NAV, body), Layout::top_down(Align::Min), |ui| {
                ui.set_min_size(vec2(NAV, body));
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add_space(4.);
                for p in Page::ALL {
                    if nav(ui, p, page == p).clicked() {
                        page = p;
                    }
                }
            });
            let (r, _) = ui.allocate_exact_size(vec2(1., body), Sense::hover());
            ui.painter()
                .vline(r.center().x, r.y_range(), Stroke::new(1.0f32, line(ui)));
            ui.add_space(8.);
            ui.vertical(|ui| {
                ScrollArea::vertical()
                    .id_salt(("settings-page", page as u8))
                    .max_height(body)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(4.);
                        ui.set_max_width(ui.available_width() - 6.);
                        action = match page {
                            Page::General => self.general_page(ui),
                            Page::Appearance => self.appearance_page(ui),
                            Page::Terminal => self.terminal_page(ui),
                            Page::Security => self.security_page(ui),
                            Page::Sync => self.sync_page(ui),
                            Page::Shortcuts => shortcuts_page(ui),
                        };
                        ui.add_space(6.);
                    });
            });
        });
        ctx.data_mut(|d| d.insert_temp(page_id(), page));
        rule(ui);
        let done = ui
            .horizontal(|ui| {
                let clicked = confirm(ui, "Done", Icon::Check).clicked();
                ui.add_space(6.);
                ui.weak("Changes are saved as you make them.");
                clicked
            })
            .inner;
        if done || ui.input(|i| i.key_pressed(Key::Escape)) {
            return Action::Close;
        }
        action
    }

    fn general_page(&mut self, ui: &mut Ui) -> Action {
        let mut action = Action::Stay;
        section(
            ui,
            "Updates",
            "HopTerm checks GitHub daily and installs verified updates when you quit.",
        );
        ui.horizontal_wrapped(|ui| {
            self.updates.toggle(ui);
            if action_button(ui, "Updates…", Icon::Download).clicked() {
                action = Action::Show(Dialog::Updates);
            }
        });
        self.updates.warning(ui);
        #[cfg(windows)]
        {
            gap(ui);
            section(
                ui,
                "File Explorer",
                "Adds the folder and desktop right-click menu for this Windows account.",
            );
            self.explorer_settings(ui);
        }
        gap(ui);
        section(
            ui,
            "Uploads",
            "When a file you drop or paste already exists on the server.",
        );
        self.upload_setting(ui);
        gap(ui);
        section(ui, "Workspace recovery", "");
        self.recovery_setting(ui);
        gap(ui);
        section(ui, "About", "");
        ui.label(format!("HopTerm {}", env!("CARGO_PKG_VERSION")));
        ui.weak("Licensed under MIT or Apache-2.0.");
        ui.horizontal_wrapped(|ui| {
            if action_button(ui, "What’s new", Icon::Next).clicked() {
                action = Action::Show(Dialog::Changelog);
            }
            ui.hyperlink_to("Source on GitHub", "https://github.com/k4z-1337/Hopterm");
        });
        action
    }

    #[cfg(windows)]
    fn explorer_settings(&mut self, ui: &mut Ui) {
        use crate::explorer;

        let mut enabled = match *self.explorer_status.get_or_insert_with(explorer::installed) {
            Ok(value) => value,
            Err(message) => return warn(ui, message),
        };
        let toggle = check(ui, &mut enabled, "Open in HopTerm")
            .on_hover_text("Windows 11 may put it under Show more options.");
        if !toggle.clicked() {
            return;
        }
        let result = if enabled {
            explorer::install().map(|()| "Open in HopTerm added to the right-click menu.")
        } else {
            explorer::remove().map(|()| "Open in HopTerm removed for this copy.")
        };
        self.explorer_status = Some(explorer::installed());
        self.tell(result.unwrap_or_else(|message| message));
    }

    fn appearance_page(&mut self, ui: &mut Ui) -> Action {
        let mut look = self.appearance.look;
        section(
            ui,
            "Theme",
            "Older versions and synced devices show the nearest of Dark, Light or Classic blue.",
        );
        let spacing = 8.;
        let columns = if ui.available_width() > 440. { 4 } else { 3 };
        let width =
            ((ui.available_width() - spacing * (columns - 1) as f32) / columns as f32).floor();
        for row in 0..THEMES.len().div_ceil(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = spacing;
                for (i, def) in THEMES.iter().enumerate().skip(row * columns).take(columns) {
                    if theme_card(ui, def, look.theme_index() == i, width).clicked() {
                        look = look.with_theme(i);
                    }
                }
            });
        }
        gap(ui);
        section(
            ui,
            "Accent",
            "Links, selection, focus rings and primary buttons.",
        );
        let theme = look.theme();
        ui.horizontal_wrapped(|ui| {
            for accent in Accent::ALL {
                if chip(
                    ui,
                    accent.name(),
                    accent.swatch(theme),
                    look.accent == accent,
                )
                .clicked()
                {
                    look.accent = accent;
                }
            }
        });
        gap(ui);
        section(
            ui,
            "Density",
            "Compact fits more controls on small screens.",
        );
        ui.horizontal(|ui| {
            for (label, density) in [
                ("Comfortable", Density::Comfortable),
                ("Compact", Density::Compact),
            ] {
                let selected = look.density == density;
                if ui
                    .add(ActionButton::new(label).selected(selected))
                    .clicked()
                {
                    look.density = density;
                }
            }
        });
        if look != self.appearance.look {
            self.set_look(&ui.ctx().clone(), look);
        }
        Action::Stay
    }

    fn terminal_page(&mut self, ui: &mut Ui) -> Action {
        let mut action = Action::Stay;
        section(ui, "Text size", "Split panes use a size 2 points smaller.");
        let previous = self.work.settings.clone();
        if ui
            .add(
                Slider::new(&mut self.work.settings.font, 10.0..=26.0)
                    .step_by(1.)
                    .suffix(" pt")
                    .text("Terminal size"),
            )
            .changed()
        {
            self.save_settings(&ui.ctx().clone(), previous);
        }
        gap(ui);
        section(
            ui,
            "Highlight & scrolling",
            "Color matching terminal output and scroll split panes together.",
        );
        let terminal = self.tabs.get(self.active).is_some_and(|t| !t.files_only);
        if ui
            .add_enabled(
                terminal,
                ActionButton::new("Highlight & scrolling…").with_icon(Icon::Terminal),
            )
            .clicked()
        {
            action = Action::Run(CommandId::Highlight);
        }
        gap(ui);
        section(
            ui,
            "Smart colors",
            "Text a program already colored and full-screen apps are left alone.",
        );
        let mut smart = self.productivity.smart_colors();
        if check(
            ui,
            &mut smart,
            "Color errors, warnings, links, addresses and times",
        )
        .changed()
        {
            match self.productivity.save_smart_colors(smart) {
                Ok(()) => {
                    for tab in &mut self.tabs {
                        tab.terminal.set_smart_colors(smart);
                    }
                    ui.ctx().request_repaint();
                }
                Err(e) => self.tell(e),
            }
        }
        action
    }

    fn security_page(&mut self, ui: &mut Ui) -> Action {
        let mut action = Action::Stay;
        section(ui, "Master key", "");
        if self.vault.is_some() {
            let mut lock = self.work.vault_lock();
            ui.horizontal_wrapped(|ui| {
                choice(
                    ui,
                    &mut lock,
                    VaultLock::Switch,
                    "On app switch",
                    Icon::Lock,
                );
                choice(ui, &mut lock, VaultLock::Idle, "5 min idle", Icon::Lock);
                choice(
                    ui,
                    &mut lock,
                    VaultLock::Session,
                    "Once per session",
                    Icon::Key,
                );
            });
            if self.work.vault_lock() != lock
                && let Err(e) = self.set_vault_lock(lock)
            {
                self.tell(e);
            }
            ui.weak(self.work.vault_lock().explanation());
        } else {
            ui.weak("No master password. Choose System keychain to save a login on this device.");
        }
        ui.horizontal_wrapped(|ui| {
            if self.unlocked {
                if action_button(ui, "Lock vault", Icon::Lock).clicked() {
                    self.lock()
                }
            } else if action_button(
                ui,
                if self.vault.is_some() {
                    "Unlock vault"
                } else {
                    "Set up master key"
                },
                Icon::Key,
            )
            .clicked()
            {
                action = Action::Show(Dialog::Master(Master::default()))
            }
            if self.vault.is_some() && ui.add(ActionButton::new("Change passphrase")).clicked() {
                action = Action::Show(Dialog::Master(Master {
                    rotate: true,
                    ..Default::default()
                }))
            }
            if self.vault.is_some() && ui.add(ActionButton::new("No master password…")).clicked()
            {
                action = Action::Show(Dialog::NoMaster(Box::default()));
            }
        });
        gap(ui);
        section(
            ui,
            "Trusted servers",
            "Host keys you accepted. Forget one to verify it again on the next connection.",
        );
        if self.work.trust.is_empty() {
            ui.weak("None yet");
        }
        for (endpoint, hash) in &self.work.trust {
            ui.horizontal_wrapped(|ui| {
                ui.strong(endpoint);
                if action_button(ui, "Forget…", Icon::Trash).clicked() {
                    action = Action::Show(Dialog::Forget(endpoint.clone()))
                }
            });
            ui.monospace(hash);
        }
        gap(ui);
        section(ui, "Agent access", "");
        ui.label("MCP is off by default. The separate hopterm-mcp tool limits agents to a list of approved hosts and operations. Service restarts require local confirmation.");
        ui.hyperlink_to(
            "Open setup guide",
            "https://github.com/k4z-1337/Hopterm/blob/main/docs/mcp.md",
        );
        action
    }

    fn sync_page(&mut self, ui: &mut Ui) -> Action {
        section(
            ui,
            "Sync & backups",
            "Keep settings and hosts in your own database, or save an encrypted backup file.",
        );
        ui.weak(self.sync.status());
        ui.add_space(2.);
        if action_button(ui, "Sync & backups…", Icon::Refresh).clicked() {
            return Action::Show(Dialog::Sync(Box::default()));
        }
        Action::Stay
    }
}

fn shortcuts_page(ui: &mut Ui) -> Action {
    let mod_key = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    section(ui, "Keyboard shortcuts", "");
    Grid::new("settings-keys")
        .num_columns(2)
        .spacing(vec2(18., 6.))
        .show(ui, |ui| {
            for (key, action) in [
                ("Mod+K", "Commands and hosts"),
                ("Mod+Shift+N", "SSH connection"),
                ("Mod+Shift+T", "Local shell"),
                ("Mod+Shift+O", "Open a local folder"),
                ("Mod+Shift+D", "Split view"),
                ("Ctrl+Tab", "Next tab"),
                ("Ctrl+Shift+Tab", "Previous tab"),
                ("F6", "Switch between Files and the terminal"),
                ("Mod+Shift+F", "Find in terminal"),
                ("Mod+Shift+W", "Close tab"),
                ("Mod+,", "Settings"),
            ] {
                ui.monospace(key.replace("Mod", mod_key));
                ui.label(action);
                ui.end_row();
            }
        });
    Action::Stay
}
