use super::{
    App, Dialog, State, Tab,
    actions::{CommandId as Cmd, MENUS},
    chrome::*,
    dialogs::groups,
    files, metrics,
    style::*,
};
use egui::{Color32 as C, *};
const CAPTION: f32 = 35.;
const MENUBAR: f32 = 32.;
const TABBAR: f32 = 41.;
const FOOTER: f32 = 29.;

// Reserve the trailing slot even when the inactive tab hides its close button.
fn tab_close_rect(rect: Rect) -> Rect {
    Rect::from_center_size(rect.right_center() + vec2(-18., 1.), vec2(22., 22.))
}

fn destination(t: &Tab) -> String {
    t.profile.as_ref().map_or_else(
        || "Local".into(),
        |p| format!("{}@{}", p.address.user, p.address.name),
    )
}

fn hybrid_exchange(algorithm: &str) -> Option<&'static str> {
    match algorithm {
        "mlkem768x25519-sha256" => Some("Hybrid · ML-KEM"),
        "sntrup761x25519-sha512" | "sntrup761x25519-sha512@openssh.com" => Some("Hybrid · SNTRUP"),
        _ => None,
    }
}

fn exchange_tip(ui: &mut Ui, algorithm: &str) {
    ui.label(if hybrid_exchange(algorithm).is_some() {
        "Hybrid SSH key exchange"
    } else {
        "SSH key exchange"
    });
    ui.monospace(algorithm);
}

// Use the remaining footer space without displacing the tunnel control or shell.
// The lock and endpoint still expose the algorithm if even the short label won't fit.
fn exchange_status(ui: &Ui, slot: Rect, algorithm: &str) {
    let hybrid = hybrid_exchange(algorithm);
    let color = if hybrid.is_some() {
        accent(ui)
    } else {
        muted(ui)
    };
    let labels = match hybrid {
        Some(label) => [label, "Hybrid"],
        None => ["Key exchange", "KEX"],
    };
    for label in labels {
        let text = ui
            .painter()
            .layout_no_wrap(label.into(), FontId::proportional(12.), color);
        if text.size().x <= slot.width() {
            let rect = Align2::LEFT_CENTER.anchor_size(slot.left_center(), text.size());
            ui.painter().galley(rect.min, text, color);
            ui.interact(rect, ui.id().with("key-exchange"), Sense::hover())
                .on_hover_ui(|ui| exchange_tip(ui, algorithm));
            break;
        }
    }
}

impl App {
    pub fn window(&mut self, ctx: &Context, frame: &eframe::Frame) {
        if self.dialog.is_none() && !Popup::is_any_open(ctx) {
            self.shortcuts(ctx);
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(ctx.style().visuals.panel_fill))
            .show(ctx, |ui| {
                ui.visuals_mut().disabled_alpha = 1.;
                if self.dialog.is_some() {
                    ui.disable();
                }
                let r = ui.max_rect();
                let w = r.width();
                let h = r.height();
                let top = CAPTION + MENUBAR;
                let caption_rect = box_at(r.min, 0., 0., w, CAPTION);
                let title = format!(
                    "{}   /   {}",
                    destination(&self.tabs[self.active]),
                    if self.files { "Files" } else { "Hosts" }
                );
                caption(
                    &mut child(ui, "caption", caption_rect),
                    self.logo.id(),
                    &title,
                );
                self.menubar(&mut child(
                    ui,
                    "menu",
                    box_at(r.min, 0., CAPTION, w, MENUBAR),
                ));
                let mut side = 0.;
                if self.sidebar {
                    let max_width = (w - 525.).clamp(274., 465.);
                    side = self
                        .sidebar_width
                        .unwrap_or((w * 0.24).round().clamp(300., 368.))
                        .clamp(274., max_width);
                    let rail = box_at(r.min, 0., top, side, h - top);
                    self.rail(&mut child(ui, "rail", rail), frame);
                }
                let main = box_at(r.min, side, top, w - side, h - top);
                self.tab_bar(&mut child(
                    ui,
                    "tabs",
                    box_at(main.min, 0., 0., main.width(), TABBAR),
                ));
                self.status(&child(
                    ui,
                    "status",
                    box_at(main.min, 0., main.height() - FOOTER, main.width(), FOOTER),
                ));
                let t = &self.tabs[self.active];
                let stats = if t.supports_monitor() {
                    if self.collapsed { 34. } else { 109. }
                } else {
                    0.
                };
                if stats > 0. {
                    let chart = box_at(
                        main.min,
                        0.,
                        main.height() - FOOTER - stats,
                        main.width(),
                        stats,
                    );
                    if metrics::show(
                        &mut child(ui, "resources", chart),
                        &mut self.tabs[self.active],
                        &mut self.collapsed,
                    ) {
                        self.resource_details();
                    }
                }
                let shell = box_at(
                    main.min,
                    0.,
                    TABBAR,
                    main.width(),
                    main.height() - TABBAR - stats - FOOTER,
                );
                self.terminals(&mut child(ui, "shells", shell), frame);
                if side > 0. {
                    let edge = box_at(r.min, side - 3., top, 6., h - top);
                    let grab = ui
                        .interact(edge, ui.id().with("resize-rail"), Sense::click_and_drag())
                        .on_hover_cursor(CursorIcon::ResizeHorizontal);
                    if grab.dragged() {
                        self.sidebar_width =
                            Some((side + grab.drag_delta().x).clamp(274., (w - 525.).max(274.)))
                    }
                    if grab.double_clicked() {
                        self.sidebar_width = None
                    }
                }
                resize_edges(ui);
            });
    }
    fn menubar(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let ctx = ui.ctx().clone();
        silver(ui, r);
        ui.painter()
            .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0f32, line(ui)));
        let mut menu = child(ui, "menus", box_at(r.min, 6., 3., r.width() - 245., 26.));
        menu.spacing_mut().button_padding = vec2(9., 3.);
        menu.spacing_mut().item_spacing.x = 0.;
        let mut action = None;
        MenuBar::new().ui(&mut menu, |ui| {
            ui.spacing_mut().button_padding = vec2(9., 3.);
            for (title, list) in MENUS {
                ui.menu_button(title, |ui| {
                    ui.set_width(265.);
                    ui.spacing_mut().item_spacing.y = 1.;
                    ui.spacing_mut().button_padding = vec2(9., 6.);
                    for &(cmd, label, hint) in list {
                        let title = match cmd {
                            Cmd::Vault if self.unlocked => "Lock vault",
                            _ => label,
                        };
                        if menu_item(ui, self.enabled(cmd), title, hint, cmd.glyph()).clicked() {
                            action = Some(cmd);
                            ui.close()
                        }
                    }
                });
            }
        });
        if let Some(label) = self.updates.badge() {
            let update = box_at(r.right_top(), -386., 3., 142., 25.);
            if ghost(ui, update, "updates").clicked() {
                action = Some(Cmd::Updates);
            }
            Icon::Download.paint(ui, update.left_center() + vec2(15., 0.), accent(ui));
            ui.painter().text(
                update.left_center() + vec2(29., 0.),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(12.),
                accent(ui),
            );
        }
        let quick = box_at(r.right_top(), -239., 3., 156., 25.);
        let b = ghost(ui, quick, "commands");
        Icon::Terminal.paint(
            ui,
            quick.left_center() + vec2(15., 0.),
            ui.visuals().hyperlink_color,
        );
        ui.painter().text(
            quick.left_center() + vec2(28., 0.),
            Align2::LEFT_CENTER,
            "Commands",
            FontId::proportional(12.),
            muted(ui),
        );
        keycap(
            ui,
            quick.right_center() - vec2(33., 0.),
            if cfg!(target_os = "macos") {
                "Cmd K"
            } else {
                "Ctrl K"
            },
        );
        if b.clicked() {
            action = Some(Cmd::Commands);
        }
        let toggle = box_at(r.right_top(), -76., 3., 69., 25.);
        let dark = ui.visuals().dark_mode;
        if ghost(ui, toggle, "theme").clicked() {
            action = Some(Cmd::Theme);
        }
        icon(
            ui,
            if dark { "sun" } else { "moon" },
            toggle.left_center() + vec2(17., 0.),
            ui.visuals().text_color(),
        );
        ui.painter().text(
            toggle.left_center() + vec2(30., 0.),
            Align2::LEFT_CENTER,
            if dark { "Light" } else { "Dark" },
            FontId::proportional(12.),
            ui.visuals().text_color(),
        );
        if let Some(cmd) = action {
            self.run(cmd, &ctx);
        }
    }
    fn rail(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let r = ui.max_rect();
        let w = r.width() - 1.;
        let ctx = ui.ctx().clone();
        if !ui.visuals().dark_mode {
            gradient(ui.painter(), r, color(0xeff2f7), color(0xe3e9f0), true);
        }
        ui.painter()
            .vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0f32, line(ui)));
        let ssh = self.tabs[self.active].profile.is_some();
        let title = if self.files && ssh {
            "Server files"
        } else {
            "Sessions"
        };
        ui.painter().text(
            r.min + vec2(15., 21.),
            Align2::LEFT_CENTER,
            title,
            bold(14.),
            ui.visuals().text_color(),
        );
        let hide = box_at(r.min, w - 37., 6., 30., 30.);
        if ghost(ui, hide, "hide")
            .on_hover_text("Hide sidebar")
            .clicked()
        {
            self.run(Cmd::Sidebar, &ctx);
        }
        icon(ui, "sidebar", hide.center(), muted(ui));
        let width = (w - 27.) / 2.;
        for (index, (label, symbol, cmd)) in [
            ("Hosts", "host", Cmd::Hosts),
            ("Files", "folder", Cmd::Files),
        ]
        .iter()
        .enumerate()
        {
            let rect = box_at(r.min, 11. + index as f32 * (width + 5.), 42., width, 31.);
            let active = self.files == (index == 1);
            let available = self.enabled(*cmd);
            let b = ui.interact(rect, ui.id().with(label), Sense::click());
            b.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    available && ui.is_enabled(),
                    active,
                    *label,
                )
            });
            let rect = face(
                ui,
                rect,
                &b,
                if active { Face::Selected } else { Face::Normal },
                available,
            );
            let ink = if available {
                ui.visuals().text_color()
            } else {
                muted(ui)
            };
            icon(ui, symbol, rect.center() - vec2(21., 0.), ink);
            ui.painter().text(
                rect.center() + vec2(11., 0.),
                Align2::CENTER_CENTER,
                label,
                if active {
                    bold(13.)
                } else {
                    FontId::proportional(13.)
                },
                ink,
            );
            if b.clicked() && available {
                self.run(*cmd, &ctx)
            }
            if !available {
                b.on_hover_text("Connect to a server to open its files");
            }
        }
        let body = box_at(r.min, 11., 84., w - 22., r.height() - 160.);
        if self.files && ssh {
            self.show_file_browser(ui, body, frame);
        } else {
            self.hosts(&mut child(ui, "hosts", body))
        }
        let backup = box_at(r.left_bottom(), 11., -73., w - 22., 32.);
        if footer_row(ui, backup, "cloud", "Sync & backups", None).clicked() {
            self.run(Cmd::Backups, &ctx)
        }
        ui.painter().text(
            backup.right_center() - vec2(9., 0.),
            Align2::RIGHT_CENTER,
            self.sync.status(),
            FontId::proportional(12.),
            muted(ui),
        );
        let settings = box_at(r.left_bottom(), 11., -41., w - 22., 32.);
        if footer_row(
            ui,
            settings,
            "settings",
            "Settings",
            Some(if cfg!(target_os = "macos") {
                "Cmd ,"
            } else {
                "Ctrl ,"
            }),
        )
        .clicked()
        {
            self.run(Cmd::Settings, &ctx)
        }
    }
    fn show_file_browser(&mut self, ui: &mut Ui, body: Rect, frame: &eframe::Frame) {
        let t = &mut self.tabs[self.active];
        let result = files::panel(
            &mut child(ui, ("files", t.id), body),
            t,
            frame,
            &mut self.files_focus,
        );
        if let Some(req) = result {
            match req {
                files::Request::Transfers => self.dialog = Some(Dialog::Transfers),
                files::Request::Notice(msg) => self.tell(msg),
                files::Request::Upload(review) => {
                    self.dialog = Some(Dialog::Upload(review, t.recover_uploads))
                }
                files::Request::Relay(names) => {
                    let source = t.id;
                    match crate::relay::Review::new(self, source, names) {
                        Ok(review) => self.dialog = Some(Dialog::Relay(Box::new(review))),
                        Err(message) => self.tell(message),
                    }
                }
                files::Request::Compare => {
                    let tab = t.id;
                    match crate::relay::Compare::new(self, tab) {
                        Ok(view) => self.dialog = Some(Dialog::Compare(Box::new(view))),
                        Err(message) => self.tell(message),
                    }
                }
                files::Request::Tool(kind, name) => {
                    let tab = t.id;
                    match files::Tool::open(self, tab, kind, name) {
                        Ok(tool) => self.dialog = Some(Dialog::FileTool(Box::new(tool))),
                        Err(message) => self.tell(message),
                    }
                }
                files::Request::Manage(original) => {
                    self.dialog = Some(Dialog::Manage {
                        value: original.clone().unwrap_or_default(),
                        original,
                        path: t.files.path.clone(),
                        tab: t.id,
                    })
                }
            }
        }
    }
    fn hosts(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let field = box_at(r.min, 0., 0., r.width(), 31.);
        ui.put(
            field,
            TextEdit::singleline(&mut self.filter)
                .hint_text("Find a host or group")
                .margin(Margin::symmetric(8, 5))
                .desired_width(r.width() - 16.),
        );
        let q = self.filter.trim().to_lowercase();
        let mut hosts = self
            .work
            .hosts
            .iter()
            .filter(|p| groups::matches(p, &q))
            .collect::<Vec<_>>();
        hosts.sort_by_cached_key(|p| {
            (
                p.address.group.to_lowercase(),
                p.address.group.clone(),
                p.address.name.to_lowercase(),
            )
        });
        let mut action = None;
        let mut group_action = None;
        let list = box_at(r.min, 0., 39., r.width(), r.height() - 80.);
        inset(ui, list);
        let mut region = child(ui, "saved", list.shrink(6.));
        region.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut region, |ui| {
                if hosts.is_empty() {
                    ui.add_space(10.);
                    ui.label(
                        RichText::new(if q.is_empty() {
                            "No saved hosts"
                        } else {
                            "No matching hosts"
                        })
                        .font(bold(13.)),
                    );
                    ui.add_space(5.);
                    if q.is_empty() {
                        ui.weak(
                            "Add an SSH connection to browse server files and see live resources.",
                        );
                    }
                }
                let mut previous = None;
                let mut show = true;
                for p in hosts {
                    let group = &p.address.group;
                    if previous != Some(group) {
                        previous = Some(group);
                        let id = ui.id().with(("group", group));
                        let mut collapsed = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
                        let (mut a, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::hover());
                        let opt = box_at(a.right_top(), -27., 1., 27., 29.);
                        a.set_right(opt.left() - 2.);
                        let b = ui.interact(a, id.with("header"), Sense::click());
                        let more = ui
                            .interact(opt, id.with("more"), Sense::click())
                            .on_hover_text("Group actions");
                        more.widget_info(|| {
                            WidgetInfo::labeled(
                                WidgetType::Button,
                                ui.is_enabled(),
                                format!("Actions for group {group}"),
                            )
                        });
                        let opt = face(ui, opt, &more, Face::Toolbar, true);
                        icon(ui, "more", opt.center(), muted(ui));
                        if let Some(task) = groups::menu(&b, &more) {
                            group_action = Some((group.clone(), task));
                        }
                        b.widget_info(|| {
                            WidgetInfo::selected(
                                WidgetType::CollapsingHeader,
                                ui.is_enabled(),
                                !collapsed,
                                if group.is_empty() {
                                    "Saved hosts"
                                } else {
                                    group.as_str()
                                },
                            )
                        });
                        if b.clicked() {
                            collapsed = !collapsed;
                            ui.data_mut(|d| d.insert_temp(id, collapsed));
                        }
                        show = !collapsed || !q.is_empty();
                        let symbol =
                            Rect::from_center_size(a.left_center() + vec2(10., 0.), vec2(12., 12.));
                        ui.painter().rect_stroke(
                            symbol,
                            1.,
                            Stroke::new(1.0f32, line(ui)),
                            StrokeKind::Inside,
                        );
                        ui.painter().text(
                            symbol.center(),
                            Align2::CENTER_CENTER,
                            if show { "−" } else { "+" },
                            FontId::monospace(12.),
                            muted(ui),
                        );
                        icon(ui, "folder", a.left_center() + vec2(32., 0.), muted(ui));
                        ui.painter().with_clip_rect(a).text(
                            a.left_center() + vec2(47., 0.),
                            Align2::LEFT_CENTER,
                            if group.is_empty() {
                                "Saved hosts"
                            } else {
                                group
                            },
                            bold(13.5),
                            ui.visuals().text_color(),
                        );
                    }
                    if !show {
                        continue;
                    }
                    let mut matching = self.tabs.iter().filter(|t| {
                        t.profile.as_ref().is_some_and(|x| {
                            x.id == p.id && x.address.target() == p.address.target()
                        }) && t.state == State::Live
                            && !t.files_only
                    });
                    let first = matching.next().map(|t| t.id);
                    let live = usize::from(first.is_some()) + matching.count();
                    let info = if live == 0 {
                        String::new()
                    } else {
                        format!("{live} live")
                    };
                    let (area, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::hover());
                    let paint = ui.painter();
                    for i in 0..11 {
                        paint.circle_filled(area.min + vec2(10., i as f32 * 3.), 0.65, muted(ui));
                    }
                    for i in 0..5 {
                        paint.circle_filled(
                            area.left_center() + vec2(10. + i as f32 * 3., 0.),
                            0.65,
                            muted(ui),
                        );
                    }
                    let item = box_at(area.min, 25., 0., area.width() - 54., 33.);
                    let mut slot = child(ui, p.id, item);
                    let host = row(
                        &mut slot,
                        "host",
                        &p.address.name,
                        &info,
                        self.selected_host == Some(p.id),
                    )
                    .on_hover_text(format!(
                        "{}  ·  Double-click to connect",
                        p.address.target()
                    ));
                    let opt = box_at(area.right_top(), -27., 2., 27., 29.);
                    let b = ui
                        .interact(opt, ui.id().with(("edit", p.id)), Sense::click())
                        .on_hover_text("Host actions");
                    b.widget_info(|| {
                        WidgetInfo::labeled(
                            WidgetType::Button,
                            ui.is_enabled(),
                            format!("Actions for {}", p.address.name),
                        )
                    });
                    let opt = face(ui, opt, &b, Face::Toolbar, true);
                    icon(ui, "more", opt.center(), muted(ui));
                    if let Some(choice) =
                        crate::host_menu::interact(&host, &b, p.id, &mut self.selected_host, first)
                    {
                        action = Some((p.id, choice));
                    }
                }
            });
        if let Some((id, choice)) = action {
            self.host_command(ui.ctx(), id, choice);
        }
        if let Some((group, task)) = group_action {
            self.dialog = Some(groups::Review::dialog(self, group, &q, task));
        }
        let new = box_at(r.left_bottom(), 0., -33., r.width(), 31.);
        let b = ui.interact(new, ui.id().with("new"), Sense::click());
        b.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "New SSH connection")
        });
        let new = face(ui, new, &b, Face::Primary, true);
        Icon::Plus.paint(ui, new.center() - vec2(59., 0.), C::WHITE);
        ui.painter().text(
            new.center() + vec2(10., 0.),
            Align2::CENTER_CENTER,
            "New connection",
            bold(13.),
            C::WHITE,
        );
        if b.clicked() {
            self.run(Cmd::New, ui.ctx())
        }
    }
    fn tab_bar(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let ctx = ui.ctx().clone();
        if !ui.visuals().dark_mode {
            gradient(ui.painter(), r, color(0xe8edf4), color(0xd5dee9), false);
        }
        ui.painter()
            .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0f32, line(ui)));
        let mut start = 9.;
        if !self.sidebar {
            let open = box_at(r.min, 5., 4., 30., 31.);
            if ghost(ui, open, "open")
                .on_hover_text("Show sidebar")
                .clicked()
            {
                self.run(Cmd::Sidebar, &ctx)
            }
            icon(ui, "sidebar", open.center(), muted(ui));
            start = 40.;
        }
        let split = box_at(r.right_top(), -39., 5., 31., 30.);
        let b = ghost(ui, split, "split").on_hover_text(
            if self.split.is_some() || self.grid.is_some() {
                "Show one pane"
            } else {
                "Split with another session"
            },
        );
        icon(
            ui,
            "split",
            split.center(),
            if self.split.is_some() || self.grid.is_some() {
                accent(ui)
            } else {
                muted(ui)
            },
        );
        if b.clicked() {
            self.run(Cmd::Split, &ctx)
        }
        b.context_menu(|ui| {
            ui.set_width(220.);
            for (cmd, name) in [
                (Cmd::Split, "Side by side"),
                (Cmd::Stacked, "Stack panes"),
                (Cmd::Grid, "Four panes"),
            ] {
                if menu_item(ui, true, name, "", "split").clicked() {
                    if cmd == Cmd::Split && (self.stacked || self.grid.is_some()) {
                        self.grid = None;
                        self.split = None;
                    }
                    self.run(cmd, &ctx);
                    ui.close();
                }
            }
        });
        let tab_space = box_at(r.min, start, 0., r.width() - start - 45., TABBAR);
        let mut strip = child(ui, "strip", tab_space);
        strip.spacing_mut().item_spacing = vec2(3., 0.);
        let mut pick = None;
        let mut close = None;
        let mut dup = None;
        let mut add = false;
        let width = ((tab_space.width() - 47.) / self.tabs.len() as f32 - 3.).clamp(134., 195.);
        ScrollArea::horizontal()
            .auto_shrink([false, false])
            .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut strip, |ui| {
                ui.horizontal(|ui| {
                    for (index, t) in self.tabs.iter().enumerate() {
                        let active = self.active == index;
                        let (space, _) =
                            ui.allocate_exact_size(vec2(width, TABBAR), Sense::hover());
                        let top = if active { 4. } else { 8. };
                        let rect = box_at(space.min, 0., top, width, 40. - top);
                        let resp = ui.interact(rect, ui.id().with(t.id), Sense::click());
                        resp.widget_info(|| {
                            WidgetInfo::selected(
                                WidgetType::SelectableLabel,
                                ui.is_enabled(),
                                active,
                                format!("Tab {} · {}", t.id, t.title()),
                            )
                        });
                        if active && self.scroll_tab {
                            resp.scroll_to_me(None);
                        }
                        let p = ui.painter();
                        let dark = ui.visuals().dark_mode;
                        let base = if active {
                            if dark { 0x101622 } else { 0xfcfdff }
                        } else if dark {
                            0x242e3a
                        } else {
                            0xe4ebf4
                        };
                        let corner = CornerRadius {
                            nw: 6,
                            ne: 6,
                            sw: 0,
                            se: 0,
                        };
                        p.rect_filled(rect, corner, color(base));
                        if !active {
                            if resp.hovered() || resp.has_focus() {
                                p.rect_filled(rect, corner, ui.visuals().widgets.hovered.bg_fill);
                            } else {
                                gradient(
                                    p,
                                    rect.shrink2(vec2(2., 1.)),
                                    color(if dark { 0x283341 } else { 0xf2f5fa }),
                                    color(if dark { 0x202834 } else { 0xd9e1ec }),
                                    false,
                                );
                            }
                        }
                        p.rect_stroke(
                            rect,
                            corner,
                            Stroke::new(
                                1.0f32,
                                if active && dark {
                                    color(0x414d5d)
                                } else {
                                    line(ui)
                                },
                            ),
                            StrokeKind::Inside,
                        );
                        if active {
                            let stripe =
                                box_at(rect.min, 1., 1., width - 2., if dark { 2. } else { 3. });
                            p.rect_filled(
                                stripe,
                                1.5,
                                if dark { accent(ui) } else { color(0xffb137) },
                            );
                        }
                        let center = rect.left_center() + vec2(17., 1.);
                        if t.profile.is_none() && t.state == State::Live {
                            icon(ui, "terminal", center + vec2(4., 0.), muted(ui));
                        } else {
                            p.circle_filled(
                                center,
                                3.5,
                                match t.state {
                                    State::Closed => muted(ui),
                                    State::Live => accent(ui),
                                    _ => ui.visuals().warn_fg_color,
                                },
                            );
                        }
                        let label = if self.tabs[..index].iter().any(|a| a.name == t.name) {
                            format!("{}  ·  {}", t.name, t.id)
                        } else {
                            t.name.clone()
                        };
                        let x = if t.profile.is_some() { 30. } else { 40. };
                        let close_btn = tab_close_rect(rect);
                        let mut origin = rect.left_center() + vec2(x, 1.);
                        if t.terminal.is_logging() {
                            p.text(
                                origin,
                                Align2::LEFT_CENTER,
                                "REC",
                                bold(10.),
                                ui.visuals().error_fg_color,
                            );
                            origin.x += 26.;
                        }
                        let mut job = text::LayoutJob::simple_singleline(
                            label,
                            if active {
                                bold(13.)
                            } else {
                                FontId::proportional(13.)
                            },
                            ui.visuals().text_color(),
                        );
                        job.wrap.max_width = close_btn.left() - origin.x - 5.;
                        job.wrap.max_rows = 1;
                        job.wrap.break_anywhere = true;
                        let label = p.layout_job(job);
                        p.galley(
                            origin - vec2(0., label.size().y / 2.),
                            label,
                            ui.visuals().text_color(),
                        );
                        if active || ui.rect_contains_pointer(rect) || resp.has_focus() {
                            let x =
                                ui.interact(close_btn, ui.id().with(("x", t.id)), Sense::click());
                            x.widget_info(|| {
                                WidgetInfo::labeled(
                                    WidgetType::Button,
                                    ui.is_enabled(),
                                    format!("Close {}", t.name),
                                )
                            });
                            let x = x.on_hover_text("Close tab");
                            let close_btn = face(ui, close_btn, &x, Face::Toolbar, true);
                            icon(
                                ui,
                                "close",
                                close_btn.center(),
                                if x.hovered() {
                                    ui.visuals().error_fg_color
                                } else {
                                    muted(ui)
                                },
                            );
                            if x.clicked() {
                                close = Some(index)
                            }
                        }
                        if resp.clicked() {
                            pick = Some(index)
                        }
                        if resp.middle_clicked() {
                            close = Some(index)
                        }
                        resp.on_hover_text(t.title()).context_menu(|ui| {
                            ui.set_width(229.);
                            ui.spacing_mut().item_spacing.y = 1.;
                            if let Some(path) = &t.start_folder
                                && menu_item(ui, true, "Copy starting folder", "", "folder")
                                    .clicked()
                            {
                                ctx.copy_text(path.to_string_lossy().into_owned());
                                ui.close();
                            }
                            if menu_item(ui, true, "Duplicate session", "", "copy").clicked() {
                                dup = Some(index);
                                ui.close();
                            }
                            if menu_item(ui, true, "Close tab", "Ctrl+Shift+W", "close").clicked() {
                                close = Some(index);
                                ui.close();
                            }
                        });
                    }
                    let (slot, _) = ui.allocate_exact_size(vec2(37., TABBAR), Sense::hover());
                    let rect = slot.shrink2(vec2(3., 5.));
                    let b = ghost(ui, rect, "new-tab").on_hover_text("Open a session");
                    icon(ui, "plus", rect.center(), muted(ui));
                    add = b.clicked();
                });
            });
        self.scroll_tab = false;
        if let Some(i) = close {
            self.request_close(i, &ctx)
        } else if let Some(i) = dup {
            self.select(i);
            self.run(Cmd::Duplicate, &ctx)
        } else if let Some(i) = pick {
            self.select(i)
        } else if add {
            self.run(Cmd::Open, &ctx)
        }
    }
    fn status(&mut self, ui: &Ui) {
        let r = ui.max_rect();
        if ui.visuals().dark_mode {
            silver(ui, r)
        } else {
            gradient(ui.painter(), r, color(0xe7edf4), color(0xdae2ec), false)
        }
        let p = ui.painter();
        let t = &self.tabs[self.active];
        let ink = ui.visuals().text_color();
        p.hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0f32, line(ui)));
        let label = match t.state {
            State::Closed => "Closed",
            State::Connecting => "Connecting",
            State::Verify => "Verify key",
            State::Live if t.files_only => "SFTP",
            State::Live if t.profile.is_some() => "SSH",
            _ => "Local",
        };
        let ssh = t.profile.is_some() && t.state == State::Live;
        let exchange = if ssh { t.key_exchange() } else { None };
        let algorithm: Option<&str> = exchange.as_ref().map(AsRef::as_ref);
        let show_tunnels = ssh && !t.files_only && r.width() >= 610.;
        let controls = r.right() - if show_tunnels { 229. } else { 125. };
        let pos = r.left_center() + vec2(34., 0.);
        icon(
            ui,
            if t.profile.is_some() {
                "lock"
            } else {
                "terminal"
            },
            pos,
            if algorithm.and_then(hybrid_exchange).is_some() {
                accent(ui)
            } else {
                muted(ui)
            },
        );
        let endpoint = if t.profile.is_some() {
            format!("{label} · {}", destination(t))
        } else {
            format!("{label} shell")
        };
        let mut width = (r.width() * 0.45).min(310.);
        if algorithm.is_some() {
            // Leave room for latency and at least the compact exchange label.
            width = width.min(controls - r.left() - 165.);
        }
        let view = Rect::from_min_max(r.min, r.left_bottom() + vec2(width, 0.));
        let info = p.with_clip_rect(view).text(
            pos + vec2(13., 0.),
            Align2::LEFT_CENTER,
            endpoint,
            FontId::proportional(12.),
            ink,
        );
        ui.interact(
            info.union(Rect::from_center_size(pos, vec2(16., 16.)))
                .intersect(view),
            ui.id().with("endpoint"),
            Sense::hover(),
        )
        .on_hover_ui(|ui| {
            ui.label(t.title());
            if let Some(algorithm) = algorithm {
                ui.separator();
                exchange_tip(ui, algorithm);
            }
        });
        let mut offset = info.right().min(view.right()) + 15.;
        let divider = |x| {
            p.vline(x, r.y_range().shrink(6.), Stroke::new(1.0f32, line(ui)));
        };
        divider(offset);
        if let Some(ms) = t
            .samples
            .back()
            .and_then(|m| m.response_ms)
            .filter(|_| t.monitor && t.state == State::Live)
        {
            icon(ui, "signal", pos2(offset + 21., pos.y), muted(ui));
            let label = if ms == 0 {
                "<1 ms".to_owned()
            } else {
                format!("{ms} ms")
            };
            let rect = p.text(
                pos2(offset + 33., pos.y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(12.),
                ink,
            );
            ui.interact(rect, ui.id().with("rtt"), Sense::hover())
                .on_hover_text("Monitor request and response, including server collection time");
            offset = rect.right() + 15.;
            divider(offset);
        }
        if let Some(algorithm) = algorithm {
            let slot = Rect::from_min_max(
                pos2(offset + 12., r.top()),
                pos2(controls - 10., r.bottom()),
            );
            exchange_status(ui, slot, algorithm);
        }
        if show_tunnels {
            let count = t.tunnels.count();
            let txt = match count {
                0 => "SSH tunnels".to_owned(),
                1 => "1 tunnel".to_owned(),
                n => format!("{n} tunnels"),
            };
            let rect = box_at(r.right_top(), -229., 2., 96., 24.);
            let response = ui
                .interact(rect, ui.id().with("tunnels"), Sense::click())
                .on_hover_text("Manage SSH tunnels on this tab")
                .on_hover_cursor(CursorIcon::PointingHand);
            if response.hovered() {
                p.rect_filled(rect, 2., sunken(ui));
            }
            let color = if count > 0 { accent(ui) } else { ink };
            icon(ui, "host", rect.left_center() + vec2(12., 0.), color);
            p.text(
                rect.left_center() + vec2(25., 0.),
                Align2::LEFT_CENTER,
                txt,
                FontId::proportional(12.),
                color,
            );
            if response.clicked() {
                self.dialog = Some(Dialog::Tunnels(t.id));
            }
        }
        let shell = match &t.profile {
            Some(_) if t.shell_id.is_some() => "tmux",
            Some(_) if t.files_only => "SFTP",
            Some(_) if t.windows_server() => "ssh",
            Some(p) if p.address.bash => "bash",
            Some(_) => "ssh",
            None if t.program.is_some() => "client",
            None if cfg!(windows) => "PowerShell",
            None => "local",
        };
        let width = 65. + shell.len() as f32 * 6.5;
        let chip = box_at(r.right_top(), -13. - width, 5., width, 19.);
        p.rect_filled(chip, 1., sunken(ui));
        p.text(
            chip.center(),
            Align2::CENTER_CENTER,
            format!("{shell}   ·   UTF-8"),
            FontId::proportional(12.),
            ink,
        );
    }
    fn terminals(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let r = ui.max_rect();
        let dark = ui.visuals().dark_mode;
        let edge = if dark { color(0x344359) } else { line(ui) };
        ui.painter()
            .rect_filled(r, 0., if dark { color(0x0c111a) } else { C::WHITE });
        if dark {
            ui.painter()
                .hline(r.x_range(), r.top() + 1., Stroke::new(2.0f32, edge));
            ui.painter()
                .vline(r.left(), r.y_range(), Stroke::new(1.0f32, edge));
        }
        if self.dialog.is_some()
            || (Popup::is_any_open(ui.ctx())
                && !self.tabs[self.active].terminal.context_menu_open(ui.ctx()))
        {
            ui.disable();
        }
        let mut changed = None;
        let mut retry = None;
        let mut fresh_shell = None;
        let mut open_files = None;
        let order = self.visible_tabs();
        let count = order.len();
        let split = count > 1;
        for (index, i) in order.into_iter().enumerate() {
            let active = self.active == i;
            let area = crate::panes::area(r, index, count, self.stacked);
            if self.tabs[i].files_only && self.tabs[i].state == State::Live {
                if active {
                    self.show_file_browser(ui, area.shrink(10.), frame);
                } else {
                    let mut pane = child(ui, ("sftp", self.tabs[i].id), area);
                    pane.centered_and_justified(|ui| {
                        if action_button(ui, &self.tabs[i].name, Icon::Folder).clicked() {
                            changed = Some(i);
                        }
                    });
                }
                continue;
            }
            if self.detached_placeholder(ui, i, area) {
                continue;
            }
            let t = &mut self.tabs[i];
            let mut pane = child(ui, ("term", t.id), area);
            if split {
                let bar = box_at(area.min, 0., 0., area.width(), 25.);
                pane.painter()
                    .rect_filled(bar, 0., pane.visuals().panel_fill);
                pane.painter().hline(
                    bar.x_range(),
                    bar.bottom(),
                    Stroke::new(1.0f32, if active { accent(&pane) } else { edge }),
                );
                pane.painter().text(
                    bar.left_center() + vec2(12., 0.),
                    Align2::LEFT_CENTER,
                    format!("#{}   {}", t.id, t.title()),
                    FontId::monospace(12.),
                    if active { accent(&pane) } else { muted(&pane) },
                );
            }
            if pane.is_enabled()
                && !Popup::is_any_open(pane.ctx())
                && pane.rect_contains_pointer(area)
                && pane.input(|i| i.pointer.any_pressed())
            {
                changed = Some(i);
                if !active || self.files_focus {
                    t.terminal.request_focus();
                }
            }
            let (dx, dy) = if split {
                (14., 37.)
            } else {
                (26., if dark { 21. } else { 19. })
            };
            let mut body = child(
                &mut pane,
                "body",
                box_at(
                    area.min,
                    dx,
                    dy,
                    area.width() - dx - 12.,
                    area.height() - dy - 9.,
                ),
            );
            if t.state != State::Live || t.error.is_some() {
                body.horizontal_wrapped(|ui| {
                    ui.label(t.error.as_deref().unwrap_or(match t.state {
                        State::Closed => "Session ended",
                        State::Verify => "Waiting for host verification",
                        State::Connecting => "Opening session…",
                        _ => "",
                    }));
                    if t.state == State::Closed {
                        let persistent = t.shell_id.is_some();
                        let label = if persistent { "Reattach" } else { "Reconnect" };
                        if action_button(ui, label, Icon::Refresh).clicked() {
                            retry = Some(i);
                        }
                        if !t.files_only
                            && !persistent
                            && t.profile.is_some()
                            && action_button(ui, "SFTP only", Icon::Folder).clicked()
                        {
                            open_files = Some(i);
                        }
                        if persistent && action_button(ui, "Fresh SSH tab", Icon::Plus).clicked() {
                            fresh_shell = Some(i);
                        }
                    }
                });
            }
            let activating = changed == Some(i)
                && pane.input(|i| i.pointer.button_pressed(PointerButton::Secondary));
            if (!active || self.files_focus) && !activating {
                body.visuals_mut().disabled_alpha = 0.96;
                body.disable();
            }
            t.terminal
                .set_font_size((self.work.settings.font - if split { 2. } else { 0. }).max(10.));
            for event in t.terminal.show(&mut body) {
                t.handle(event)
            }
        }
        if let Some(i) = changed {
            if i != self.active {
                self.select(i)
            }
            self.files_focus = false;
        }
        if let Some(i) = open_files
            && let Some(profile) = self.tabs[i].profile.clone()
        {
            self.reopen_session(profile, None, true);
        }
        if let Some(i) = fresh_shell {
            self.duplicate(i, ui.ctx());
        }
        if let Some(i) = retry {
            self.reconnect(i, ui.ctx());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_indicator_fits_its_slot_and_only_marks_negotiated_hybrids() {
        let ctx = Context::default();
        let label = |algorithm: &str, width| {
            let slot = Rect::from_min_size(pos2(20., 20.), vec2(width, FOOTER));
            let output = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| exchange_status(ui, slot, algorithm));
            });
            output.shapes.into_iter().find_map(|shape| {
                if let Shape::Text(text) = shape.shape {
                    assert!(slot.contains_rect(Rect::from_min_size(text.pos, text.galley.size())));
                    Some(text.galley.text().to_owned())
                } else {
                    None
                }
            })
        };
        let mlkem = "mlkem768x25519-sha256";
        assert_eq!(label(mlkem, 150.).as_deref(), Some("Hybrid · ML-KEM"));
        for name in [
            "sntrup761x25519-sha512",
            "sntrup761x25519-sha512@openssh.com",
        ] {
            assert_eq!(label(name, 150.).as_deref(), Some("Hybrid · SNTRUP"));
        }
        assert_eq!(label(mlkem, 55.).as_deref(), Some("Hybrid"));
        assert_eq!(label("curve25519-sha256", 55.).as_deref(), Some("KEX"));
        assert_eq!(
            label("mlkem-unknown", 150.).as_deref(),
            Some("Key exchange")
        );
        assert_eq!(label(mlkem, 8.), None);
    }
}
