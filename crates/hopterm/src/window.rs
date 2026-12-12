use super::{App, Dialog, Editor, Profile, State, Tab, Theme, files, style::*};
use egui::*;

impl App {
    pub fn window(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let enabled = self.dialog.is_none();
        if enabled {
            self.shortcuts(ctx);
        }
        TopBottomPanel::top("bar")
            .frame(
                Frame::new()
                    .inner_margin(Margin::symmetric(10, 4))
                    .fill(ctx.style().visuals.widgets.inactive.bg_fill),
            )
            .show(ctx, |ui| {
                if !enabled {
                    ui.disable();
                }
                ui.horizontal(|ui| {
                    ui.image((self.logo.id(), vec2(24., 24.)));
                    ui.strong("HopTerm");
                    ui.separator();
                    if primary(ui, "+  SSH")
                        .on_hover_text("New SSH connection    Ctrl+Shift+N")
                        .clicked()
                    {
                        self.edit(Profile::default());
                    }
                    if small(ui, "Local shell")
                        .on_hover_text("Ctrl+Shift+T")
                        .clicked()
                    {
                        self.local(ctx);
                    }
                    if small(
                        ui,
                        if self.split.is_some() {
                            "Unsplit"
                        } else {
                            "Split"
                        },
                    )
                    .on_hover_text("Show two terminals side by side")
                    .clicked()
                    {
                        self.toggle_split(ctx);
                    }
                    if small(ui, "Transfers").clicked() {
                        self.dialog = Some(Dialog::Transfers)
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small(ui, "Settings").clicked() {
                            self.dialog = Some(Dialog::Settings)
                        }
                        if small(
                            ui,
                            if self.work.settings.theme == Theme::Paper {
                                "Dark"
                            } else {
                                "Light"
                            },
                        )
                        .clicked()
                        {
                            self.work.settings.theme = if self.work.settings.theme == Theme::Paper {
                                Theme::Midnight
                            } else {
                                Theme::Paper
                            };
                            style(ctx, self.work.settings.theme);
                            self.save();
                        }
                        if small(ui, "Backup").clicked() {
                            self.dialog = Some(Dialog::Backup(Box::default()));
                        }
                        if self.unlocked && small(ui, "Lock vault").clicked() {
                            self.lock();
                        }
                    });
                });
            });
        TopBottomPanel::bottom("status")
            .frame(
                Frame::new()
                    .fill(ctx.style().visuals.widgets.inactive.bg_fill)
                    .inner_margin(Margin::symmetric(11, 3)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let t = &self.tabs[self.active];
                    if let Some((s, _)) = &self.notice {
                        ui.add(Label::new(RichText::new(s).color(accent(ui))).truncate())
                            .on_hover_text(s);
                    } else {
                        ui.colored_label(
                            if t.state == State::Live {
                                accent(ui)
                            } else {
                                muted(ui)
                            },
                            match t.state {
                                State::Live if t.profile.is_none() => "Local",
                                State::Live => "SSH",
                                State::Closed => "Closed",
                                State::Connecting => "Connecting…",
                                State::Verify => "Verify key",
                            },
                        );
                        ui.separator();
                        ui.add(Label::new(t.title()).truncate());
                        if t.files.count() != 0 {
                            ui.separator();
                            ui.label(format!("{} transfers", t.files.count()));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.weak("UTF-8");
                            ui.separator();
                            let count = self
                                .tabs
                                .iter()
                                .filter(|t| t.profile.is_some() && t.state == State::Live)
                                .count();
                            ui.weak(format!("{count} SSH connected"));
                            ui.separator();
                            ui.weak(if self.unlocked {
                                "Vault unlocked"
                            } else if self.vault.is_some() {
                                "Vault locked"
                            } else {
                                "Session manager"
                            });
                        });
                    }
                });
            });
        if self.sidebar {
            SidePanel::left("sidebar")
                .default_width(294.)
                .width_range(266.0..=465.0)
                .frame(
                    Frame::new()
                        .fill(ctx.style().visuals.panel_fill)
                        .inner_margin(10),
                )
                .show(ctx, |ui| {
                    if !enabled {
                        ui.disable();
                    }
                    ui.horizontal(|ui| {
                        ui.strong(if self.files {
                            "Server files"
                        } else {
                            "Connections"
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if small(ui, "‹").on_hover_text("Hide sidebar").clicked() {
                                self.sidebar = false;
                                self.files_focus = false;
                            }
                        });
                    });
                    let ssh = self.tabs[self.active].profile.is_some();
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 6.) / 2.;
                        for (label, is_files) in [("Hosts", false), ("Files", true)] {
                            let b = ui.add_enabled(
                                !is_files || ssh,
                                Button::new(label)
                                    .selected(is_files == self.files)
                                    .min_size(vec2(w, 28.)),
                            );
                            let pt = b.rect.left_center() + vec2(10., -8.);
                            glyph(ui, pt, if is_files { "folder" } else { "host" });
                            if b.clicked() {
                                self.files = is_files;
                                self.files_focus = is_files;
                                self.tabs[self.active].files.invalidate();
                                ui.memory_mut(|m| m.stop_text_input());
                            }
                            if !ssh && is_files {
                                b.on_hover_text("Connect to an SSH server to browse files");
                            }
                        }
                    });
                    ui.add_space(1.);
                    if self.files && ssh {
                        let t = &mut self.tabs[self.active];
                        if let Some(req) = files::panel(ui, t, frame, &mut self.files_focus) {
                            match req {
                                files::Request::Transfers => self.dialog = Some(Dialog::Transfers),
                                files::Request::Notice(text) => self.tell(text),
                                files::Request::Upload(review) => {
                                    self.dialog = Some(Dialog::Upload(review))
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
                    } else {
                        self.hosts(ui)
                    }
                });
        }
        let t = &self.tabs[self.active];
        if t.profile.is_some() && t.state == State::Live {
            TopBottomPanel::bottom("metrics")
                .frame(
                    Frame::new()
                        .fill(ctx.style().visuals.panel_fill)
                        .inner_margin(Margin::symmetric(14, 6)),
                )
                .show(ctx, |ui| {
                    if !enabled {
                        ui.disable()
                    }
                    resources(ui, &mut self.tabs[self.active]);
                });
        }
        CentralPanel::default()
            .frame(Frame::new().fill(ctx.style().visuals.panel_fill))
            .show(ctx, |ui| {
                if self.dialog.is_some() {
                    ui.disable();
                }
                self.tab_bar(ui);
                let active = self.active;
                let mut next = None;
                let mut reopen = None;
                if let Some(other) = self.split {
                    let order = if self.other_first {
                        [other, active]
                    } else {
                        [active, other]
                    };
                    ui.spacing_mut().item_spacing.x = 2.;
                    ui.columns(2, |cols| {
                        for (col, &i) in cols.iter_mut().zip(&order) {
                            let (focus, again) = pane(
                                col,
                                &mut self.tabs[i],
                                self.work.settings.font,
                                true,
                                i == active,
                                self.files_focus,
                            );
                            if focus {
                                next = Some(i)
                            }
                            if again {
                                reopen = Some(i)
                            }
                        }
                    });
                } else {
                    let (focus, again) = pane(
                        ui,
                        &mut self.tabs[active],
                        self.work.settings.font,
                        false,
                        true,
                        self.files_focus,
                    );
                    if focus {
                        next = Some(active)
                    }
                    if again {
                        reopen = Some(active)
                    }
                }
                if let Some(i) = next {
                    if i != self.active {
                        self.select(i);
                    }
                    self.files_focus = false;
                }
                if let Some(i) = reopen {
                    if let Some(p) = self.tabs[i].profile.clone() {
                        self.open_profile(
                            self.work
                                .hosts
                                .iter()
                                .find(|x| x.id == p.id)
                                .cloned()
                                .unwrap_or(p),
                        );
                    } else {
                        self.local(ctx)
                    }
                }
            });
    }
    fn edit(&mut self, p: Profile) {
        self.dialog = Some(Dialog::Editor(Box::new(Editor::new(p))));
    }
    fn shortcuts(&mut self, ctx: &Context) {
        let hit = |m, key| ctx.input_mut(|i| i.consume_key(m, key));
        if hit(Modifiers::COMMAND | Modifiers::SHIFT, Key::N) {
            self.edit(Profile::default());
        } else if hit(Modifiers::COMMAND | Modifiers::SHIFT, Key::T) {
            self.local(ctx);
        } else if hit(Modifiers::COMMAND | Modifiers::SHIFT, Key::W) {
            self.request_close(self.active, ctx);
        } else if hit(Modifiers::COMMAND, Key::Comma) {
            self.dialog = Some(Dialog::Settings);
        } else if hit(Modifiers::CTRL, Key::Tab) {
            self.select((self.active + 1) % self.tabs.len());
        } else if hit(Modifiers::COMMAND | Modifiers::SHIFT, Key::D) {
            self.toggle_split(ctx);
        }
    }
    fn hosts(&mut self, ui: &mut Ui) {
        ui.add(
            TextEdit::singleline(&mut self.filter)
                .hint_text("Find a host or group")
                .desired_width(f32::INFINITY),
        );
        let q = self.filter.trim().to_lowercase();
        let mut hosts = self
            .work
            .hosts
            .iter()
            .filter(|p| {
                let a = &p.address;
                format!("{} {} {}", a.name, a.target(), a.group)
                    .to_lowercase()
                    .contains(&q)
            })
            .collect::<Vec<_>>();
        hosts.sort_by_cached_key(|p| {
            (
                p.address.group.to_lowercase(),
                p.address.name.to_lowercase(),
            )
        });
        let mut open = None;
        let mut edit = None;
        let active_group = &mut String::new();
        ScrollArea::vertical().max_height((ui.available_height()-48.).max(50.)).auto_shrink([false,false]).show(ui,|ui|{
   if hosts.is_empty(){
    ui.add_space(10.);ui.strong(if q.is_empty(){"No saved hosts"}else{"No matching hosts"});
    if q.is_empty(){ui.weak("Connect over SSH to open the server’s files and live resource monitor.");}
   }
   for p in hosts{
    if *active_group!=p.address.group{active_group.clone_from(&p.address.group);ui.add_space(4.);ui.weak(&*active_group);rule(ui);}
    ui.push_id(p.id,|ui|{
     ui.horizontal(|ui|{
      let open_count=self.tabs.iter().filter(|t|t.profile.as_ref().is_some_and(|x|x.id==p.id)&&t.state==State::Live).count();
      let width=(ui.available_width()-43.).max(60.);
      ui.allocate_ui(vec2(width,32.),|ui|{
       let info=if open_count==0{String::new()}else{format!("{open_count} live")};
       let r=row(ui,"host",&p.address.name,&info,false).on_hover_text(format!("Open {} in a new tab",p.address.target()));
       if r.clicked(){open=Some(p.clone());}
      });
      if small(ui,"…").on_hover_text("Edit connection").clicked(){edit=Some(p.clone())}
     });
    });
   }
  });
        if let Some(p) = open {
            self.open_profile(p);
        }
        if let Some(p) = edit {
            self.edit(p);
        }
        rule(ui);
        if ui
            .add_sized(
                [ui.available_width(), 29.],
                Button::new("+  New connection"),
            )
            .clicked()
        {
            self.edit(Profile::default());
        }
    }
    fn tab_bar(&mut self, ui: &mut Ui) {
        let mut pick = None;
        let mut close = None;
        let mut duplicate = None;
        ui.horizontal(|ui| {
            ui.add_space(2.);
            if !self.sidebar && small(ui, "›").on_hover_text("Show sidebar").clicked() {
                self.sidebar = true;
            }
            ScrollArea::horizontal()
                .auto_shrink([false, true])
                .max_width((ui.available_width() - 42.).max(100.))
                .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.;
                        for (i, t) in self.tabs.iter().enumerate() {
                            let (r, _) = ui.allocate_exact_size(vec2(155., 34.), Sense::hover());
                            let r = r.shrink2(vec2(0., 2.));
                            let active = self.active == i;
                            let rr = ui.interact(r, ui.id().with(("tab", t.id)), Sense::click());
                            let p = ui.painter();
                            let color = if active {
                                sunken(ui)
                            } else if rr.hovered() {
                                ui.visuals().widgets.hovered.bg_fill
                            } else {
                                ui.visuals().widgets.inactive.bg_fill
                            };
                            p.rect(
                                r,
                                4.,
                                color,
                                Stroke::new(1.0f32, line(ui)),
                                StrokeKind::Inside,
                            );
                            if active {
                                p.hline(
                                    r.x_range().shrink(4.),
                                    r.top() + 1.,
                                    Stroke::new(2.0_f32, accent(ui)),
                                );
                            }
                            let dot = match t.state {
                                State::Closed => muted(ui),
                                State::Live if t.profile.is_none() => ui.visuals().hyperlink_color,
                                State::Live => accent(ui),
                                _ => ui.visuals().warn_fg_color,
                            };
                            p.circle_filled(r.left_center() + vec2(13., 0.), 3.3, dot);
                            let title = if self.tabs[..i].iter().any(|prev| prev.name == t.name) {
                                format!("{}  ·  {}", t.name, t.id)
                            } else {
                                t.name.clone()
                            };
                            p.with_clip_rect(r.shrink2(vec2(22., 0.))).text(
                                r.left_center() + vec2(24., 0.),
                                Align2::LEFT_CENTER,
                                title,
                                FontId::proportional(13.),
                                ui.visuals().text_color(),
                            );
                            let x = Rect::from_center_size(
                                r.right_center() - vec2(13., 0.),
                                vec2(22., 25.),
                            );
                            let cr = ui.interact(x, ui.id().with(("x", t.id)), Sense::click());
                            p.text(
                                x.center(),
                                Align2::CENTER_CENTER,
                                "×",
                                FontId::proportional(17.),
                                if cr.hovered() {
                                    ui.visuals().error_fg_color
                                } else {
                                    muted(ui)
                                },
                            );
                            if cr.clicked() || rr.middle_clicked() {
                                close = Some(i)
                            } else if rr.clicked() {
                                pick = Some(i)
                            }
                            if active && t.terminal.has_focus() {
                                rr.scroll_to_me(None);
                            }
                            rr.on_hover_text(t.title()).context_menu(|ui| {
                                if ui.button("Duplicate session").clicked() {
                                    duplicate = Some(t.profile.clone());
                                    ui.close();
                                }
                                if ui.button("Close tab").clicked() {
                                    close = Some(i);
                                    ui.close();
                                }
                            });
                        }
                    });
                });
            if small(ui, "+").on_hover_text("Open local shell").clicked() {
                self.local(ui.ctx())
            }
        });
        if let Some(i) = pick {
            self.select(i);
        }
        if let Some(i) = close {
            self.request_close(i, ui.ctx())
        }
        if let Some(p) = duplicate {
            if let Some(p) = p {
                self.open_profile(p)
            } else {
                self.local(ui.ctx())
            }
        }
    }
}
fn pane(
    ui: &mut Ui,
    t: &mut Tab,
    font: f32,
    split: bool,
    active: bool,
    files_focus: bool,
) -> (bool, bool) {
    let mut focus = false;
    let mut again = false;
    ui.push_id(t.id, |ui| {
        if split {
            let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 25.), Sense::click());
            ui.painter().text(
                r.left_center() + vec2(10., 0.),
                Align2::LEFT_CENTER,
                format!("#{}   {}", t.id, t.title()),
                FontId::monospace(12.),
                if active { accent(ui) } else { muted(ui) },
            );
            if res.clicked() {
                focus = true;
                t.terminal.request_focus();
            }
        }
        let r = ui.available_rect_before_wrap();
        let clicked =
            ui.is_enabled() && ui.rect_contains_pointer(r) && ui.input(|i| i.pointer.any_pressed());
        if clicked {
            if files_focus {
                t.terminal.request_focus();
            }
            focus = true;
        }
        if t.state != State::Live || t.error.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(6.);
                ui.label(t.error.as_deref().unwrap_or(match t.state {
                    State::Closed => "Session ended",
                    State::Verify => "Waiting for host verification",
                    State::Connecting => "Opening session…",
                    _ => "",
                }));
                if t.state == State::Closed && ui.button("Reconnect").clicked() {
                    again = true;
                }
            });
        }
        let r = ui.available_rect_before_wrap();
        let bg = if ui.visuals().dark_mode {
            color(0x0e1219)
        } else {
            color(0xfafbfd)
        };
        ui.painter().rect_filled(r, 0., bg);
        if split && active {
            ui.painter()
                .rect_stroke(r, 0., Stroke::new(1.0f32, accent(ui)), StrokeKind::Inside);
        }
        Frame::new()
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                if !active || files_focus {
                    ui.visuals_mut().disabled_alpha = 0.90;
                    ui.disable();
                }
                t.terminal.set_font_size(font);
                for e in t.terminal.show(ui) {
                    t.handle(e)
                }
            });
    });
    (focus, again)
}
