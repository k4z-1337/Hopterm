use crate::{model::Theme, session::Tab};
use egui::{Color32 as C, *};
pub fn color(hex: u32) -> C {
    C::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
pub fn accent(ui: &Ui) -> C {
    if ui.visuals().dark_mode {
        color(0x64e3bb)
    } else {
        color(0x08695b)
    }
}
pub fn muted(ui: &Ui) -> C {
    ui.visuals().weak_text_color()
}
pub fn line(ui: &Ui) -> C {
    ui.visuals().widgets.noninteractive.bg_stroke.color
}
pub fn sunken(ui: &Ui) -> C {
    ui.visuals().extreme_bg_color
}
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    // Prefer local OS fonts, and keep egui's bundled fallbacks for missing glyphs.
    let paths: [(FontFamily, &[&str]); 2] = [
        (
            FontFamily::Proportional,
            &[
                "C:/Windows/Fonts/segoeui.ttf",
                "/System/Library/Fonts/Supplemental/Arial.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
        ),
        (
            FontFamily::Monospace,
            &[
                "C:/Windows/Fonts/CascadiaMono.ttf",
                "C:/Windows/Fonts/consola.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            ],
        ),
    ];
    for (family, choices) in paths {
        if let Some(data) = choices
            .iter()
            .filter(|p| std::path::Path::new(p).is_absolute())
            .find_map(|p| std::fs::read(p).ok())
        {
            let name = format!("system-{family}");
            fonts
                .font_data
                .insert(name.clone(), FontData::from_owned(data).into());
            fonts.families.entry(family).or_default().insert(0, name);
        }
    }
    ctx.set_fonts(fonts);
}
pub fn style(ctx: &Context, theme: Theme) {
    let dark = theme != Theme::Paper;
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let palette = match theme {
        Theme::Midnight => [
            0x1a202a, 0x101620, 0x252e3b, 0x334458, 0x233f5b, 0x374459, 0xe2eaf8, 0xa7b7ce,
            0x649fd8,
        ],
        Theme::Classic => [
            0x17263b, 0x101c30, 0x203857, 0x305285, 0x254b7c, 0x3b5882, 0xf2f5ff, 0xb7cae8,
            0x76afff,
        ],
        Theme::Paper => [
            0xeef2f7, 0xffffff, 0xf8fbff, 0xe3effe, 0xcfe3fe, 0xc0cddd, 0x16283c, 0x4b5f78,
            0x2268ac,
        ],
    };
    let [panel, bg, base, hover, sel, border, ink, dim, blue] = palette.map(color);
    v.panel_fill = panel;
    v.window_fill = panel;
    v.extreme_bg_color = bg;
    v.faint_bg_color = base;
    v.text_edit_bg_color = Some(bg);
    v.window_corner_radius = 6.into();
    v.menu_corner_radius = 4.into();
    v.window_stroke = Stroke::new(1.0f32, border);
    v.selection.bg_fill = sel;
    v.selection.stroke = Stroke::new(1.0f32, blue);
    v.weak_text_color = Some(dim);
    v.hyperlink_color = blue;
    v.widgets.noninteractive.fg_stroke.color = ink;
    v.widgets.noninteractive.bg_stroke.color = border;
    for (w, b, s) in [
        (&mut v.widgets.inactive, base, border),
        (&mut v.widgets.hovered, hover, blue),
        (&mut v.widgets.active, sel, blue),
        (&mut v.widgets.open, sel, blue),
    ] {
        w.weak_bg_fill = b;
        w.bg_fill = b;
        w.bg_stroke = Stroke::new(1.0f32, s);
        w.fg_stroke = Stroke::new(1.0f32, ink);
        w.corner_radius = 3.into();
        w.expansion = 0.;
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(6., 6.);
        s.spacing.button_padding = vec2(9., 5.);
        s.spacing.interact_size.y = 25.;
        s.spacing.window_margin = 14.into();
        s.spacing.combo_width = 135.;
        s.spacing.menu_margin = 6.into();
        s.text_styles
            .insert(TextStyle::Heading, FontId::proportional(17.));
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(13.));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(13.));
    });
}
pub fn primary(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).strong().color(C::WHITE))
            .fill(color(0x215a91))
            .stroke(Stroke::new(1.0f32, color(0x528fc7)))
            .min_size(vec2(78., 28.)),
    )
}
pub fn small(ui: &mut Ui, label: &str) -> Response {
    ui.add(Button::new(label).frame_when_inactive(false))
}
pub fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.top(), Stroke::new(1.0f32, line(ui)));
}
pub fn size(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1} GiB", n as f64 / 1073741824.)
    } else if n >= 1 << 20 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else if n >= 1024 {
        format!("{:.0} KiB", n as f64 / 1024.)
    } else {
        format!("{n} B")
    }
}
pub fn glyph(ui: &Ui, pt: Pos2, kind: &str) {
    let p = ui.painter();
    let rect = |x, y, w, h| Rect::from_min_size(pt + vec2(x, y), vec2(w, h));
    match kind {
        "folder" => {
            p.rect_filled(rect(0., 2., 6., 5.), 1., color(0xe3a444));
            p.rect_filled(rect(0., 4., 15., 10.), 1., color(0xf7c55f));
            p.hline(
                rect(1., 5., 13., 1.).x_range(),
                pt.y + 5.,
                Stroke::new(1.0f32, color(0xffdd95)),
            );
        }
        "host" => {
            for y in [1., 9.] {
                p.rect_stroke(
                    rect(0., y, 16., 6.),
                    1.,
                    Stroke::new(1.0f32, muted(ui)),
                    StrokeKind::Inside,
                );
                p.circle_filled(pt + vec2(3., y + 3.), 1., accent(ui));
                p.hline(
                    rect(8., y, 5., 1.).x_range(),
                    pt.y + y + 3.,
                    Stroke::new(1.0f32, muted(ui)),
                );
            }
        }
        _ => {
            let c = if ui.visuals().dark_mode {
                color(0x90b8dc)
            } else {
                color(0x245178)
            };
            p.rect_stroke(
                rect(2., 1., 11., 14.),
                1.,
                Stroke::new(1.0f32, c),
                StrokeKind::Inside,
            );
            for y in [6., 9.] {
                p.hline(
                    rect(4., y, 6., 1.).x_range(),
                    pt.y + y,
                    Stroke::new(1.0f32, c),
                );
            }
        }
    }
}
pub fn row(ui: &mut Ui, kind: &str, name: &str, right: &str, selected: bool) -> Response {
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 27.), Sense::click_and_drag());
    let p = ui.painter();
    if selected || response.hovered() {
        p.rect_filled(
            r,
            2.,
            if selected {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.hovered.bg_fill
            },
        );
    }
    glyph(ui, r.left_center() + vec2(7., -8.), kind);
    let right = p.text(
        r.right_center() - vec2(8., 0.),
        Align2::RIGHT_CENTER,
        right,
        FontId::proportional(11.5),
        muted(ui),
    );
    let left = r.left_center() + vec2(30., 0.);
    p.with_clip_rect(Rect::from_min_max(
        r.min,
        pos2(right.left() - 3., r.bottom()),
    ))
    .text(
        left,
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.),
        ui.visuals().text_color(),
    );
    response.on_hover_text(name)
}
pub fn resources(ui: &mut Ui, t: &mut Tab) {
    let stale = t.seen.is_none_or(|i| i.elapsed().as_secs() > 9);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(17., 15.), Sense::hover());
        let points = [
            (0., 8.),
            (4., 8.),
            (7., 1.),
            (10., 14.),
            (13., 8.),
            (17., 8.),
        ]
        .map(|(x, y)| r.min + vec2(x, y));
        ui.painter().add(Shape::line(
            points.to_vec(),
            Stroke::new(1.3f32, accent(ui)),
        ));
        ui.strong("Live resources");
        ui.weak(&t.name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if small(ui, if t.monitor { "Pause" } else { "Resume" }).clicked() {
                t.monitor = !t.monitor;
                t.send(hopterm_ssh::Command::Monitor(t.monitor));
            }
            ui.weak(if !t.monitor {
                "Paused"
            } else if stale {
                "Awaiting Linux stats"
            } else {
                "2 s samples"
            });
        });
    });
    let m = t.samples.back().cloned().unwrap_or_default();
    let dim = muted(ui);
    let unknown = "—".to_owned();
    let samples = |key: fn(&hopterm_ssh::Metrics) -> Option<f64>| {
        t.samples
            .iter()
            .map(|m| key(m).unwrap_or(0.) as f32)
            .collect::<Vec<_>>()
    };
    let mem =
        |m: &hopterm_ssh::Metrics| Some(m.used_kib? as f64 * 100. / m.total_kib?.max(1) as f64);
    let rx = samples(|r| r.rx);
    let tx = samples(|r| r.tx);
    let rates = rx.iter().chain(&tx).copied().fold(1024_f32, f32::max);
    let rate = |n: Option<f64>| n.map_or(unknown.clone(), |n| format!("{}/s", size(n as u64)));
    ui.spacing_mut().item_spacing.x = 18.;
    ui.columns(4, |cols| {
        let items = [
            (
                "CPU",
                m.cpu.map_or(unknown.clone(), |v| format!("{v:.0}%")),
                accent(&cols[0]),
                samples(|m| m.cpu),
                100.,
            ),
            (
                "RAM",
                m.used_kib
                    .zip(m.total_kib)
                    .map_or(unknown.clone(), |(a, b)| {
                        format!(
                            "{} / {}",
                            size(a.saturating_mul(1024)),
                            size(b.saturating_mul(1024))
                        )
                    }),
                color(0x63adfa),
                samples(mem),
                100.,
            ),
            (
                "Disk /",
                m.disk.map_or(unknown.clone(), |v| format!("{v}%")),
                color(0xaf92ed),
                samples(|m| m.disk.map(|n| n as f64)),
                100.,
            ),
            (
                "Net",
                format!("In {}  Out {}", rate(m.rx), rate(m.tx)),
                color(0xe7b35e),
                rx,
                rates,
            ),
        ];
        for (ui, (label, reading, c, values, max)) in cols.iter_mut().zip(items) {
            let c = if stale || !t.monitor { dim } else { c };
            ui.horizontal(|ui| {
                ui.strong(label);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(&reading).monospace().size(11.5)).truncate())
                        .on_hover_text(&reading);
                });
            });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::hover());
            let p = ui.painter();
            p.rect_filled(r, 1., sunken(ui));
            let border = line(ui);
            for x in 1..10 {
                p.vline(
                    r.left() + r.width() * x as f32 / 10.,
                    r.y_range(),
                    Stroke::new(0.6_f32, border),
                );
            }
            for y in 1..4 {
                p.hline(
                    r.x_range(),
                    r.top() + r.height() * y as f32 / 4.,
                    Stroke::new(0.6_f32, border),
                );
            }
            if label == "Disk /" {
                for i in 0..40 {
                    let bar = Rect::from_min_size(
                        r.min + vec2(3. + (r.width() - 5.) * i as f32 / 40., 5.),
                        vec2(((r.width() - 5.) / 40. - 1.5).max(1.), r.height() - 10.),
                    );
                    p.rect_filled(
                        bar,
                        0.,
                        if (i as f32) * 2.5 < values.last().copied().unwrap_or_default() {
                            c
                        } else {
                            border
                        },
                    );
                }
            } else {
                let draw = |data: &[f32], col: C| {
                    let step = r.width() / (data.len().max(2) - 1) as f32;
                    let pts = data
                        .iter()
                        .rev()
                        .enumerate()
                        .map(|(i, y)| {
                            pos2(
                                r.right() - i as f32 * step,
                                r.bottom() - 2. - (r.height() - 4.) * (y / max).clamp(0., 1.),
                            )
                        })
                        .collect::<Vec<_>>();
                    if pts.len() > 1 {
                        p.add(Shape::line(pts, Stroke::new(1.6_f32, col)));
                    }
                };
                draw(&values, c);
                if label == "Net" {
                    draw(&tx, dim);
                }
            }
            p.rect_stroke(r, 1., Stroke::new(1.0f32, border), StrokeKind::Inside);
        }
    });
}
