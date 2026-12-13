//! Window controls and the small line icons shared between panels.
use crate::style::{color, line, muted, sunken};
use egui::{Color32 as C, *};
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("UI Semibold".into()))
}
pub fn box_at(origin: Pos2, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(origin + vec2(x, y), vec2(w, h))
}
pub fn child(ui: &mut Ui, salt: impl std::hash::Hash, r: Rect) -> Ui {
    let mut sub = ui.new_child(
        UiBuilder::new()
            .id_salt(salt)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    sub.set_clip_rect(ui.clip_rect().intersect(r));
    sub
}
pub fn panel(p: &Painter, r: Rect, fill: C) {
    #[cfg(windows)]
    if crate::software::paint(p, r, [fill; 4]) {
        return;
    }
    p.rect_filled(r, 0., fill);
}
pub fn gradient(p: &Painter, r: Rect, first: C, last: C, across: bool) {
    #[cfg(windows)]
    if crate::software::paint(
        p,
        r,
        if across {
            [first, last, first, last]
        } else {
            [first, first, last, last]
        },
    ) {
        return;
    }
    let mut mesh = Mesh::default();
    for (pos, c) in [
        (r.left_top(), first),
        (r.right_top(), if across { last } else { first }),
        (r.right_bottom(), last),
        (r.left_bottom(), if across { first } else { last }),
    ] {
        mesh.colored_vertex(pos, c)
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(mesh);
}
pub fn silver(ui: &Ui, r: Rect) {
    let (a, b) = if ui.visuals().dark_mode {
        (0x283341, 0x202834)
    } else {
        (0xf7f9fc, 0xe6ebf1)
    };
    gradient(ui.painter(), r, color(a), color(b), false);
    ui.painter().hline(
        r.x_range(),
        r.top() + 0.5,
        Stroke::new(
            1.0f32,
            C::from_white_alpha(if ui.visuals().dark_mode { 12 } else { 230 }),
        ),
    );
}
pub fn keycap(ui: &Ui, center: Pos2, text: &str) {
    let r = Rect::from_center_size(center, vec2(12. + text.chars().count() as f32 * 6.4, 18.));
    ui.painter()
        .rect_stroke(r, 3., Stroke::new(1.0f32, line(ui)), StrokeKind::Inside);
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        text,
        FontId::monospace(11.),
        muted(ui),
    );
}
pub fn icon(ui: &Ui, name: &str, center: Pos2, tint: C) {
    let p = ui.painter();
    let c = center;
    let pt = |x, y| c + vec2(x, y);
    let stroke = Stroke::new(1.15f32, tint);
    let seg = |x, y, u, v| {
        p.line_segment([pt(x, y), pt(u, v)], stroke);
    };
    let path = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    let outline = |x, y, w, h, r| {
        p.rect_stroke(
            box_at(c, x, y, w, h),
            CornerRadius::same(r),
            stroke,
            StrokeKind::Middle,
        );
    };
    match name {
        "folder" => {
            let edge = if ui.visuals().dark_mode {
                color(0xd5a34d)
            } else {
                color(0xb47b21)
            };
            p.rect_filled(box_at(c, -7.5, -5.8, 6.5, 4.), 1.5, edge);
            p.rect_filled(box_at(c, -7.5, -4.2, 15., 10.), 1.5, edge);
            p.rect_filled(box_at(c, -7., -5., 5.5, 4.), 1., color(0xffcf65));
            p.rect_filled(box_at(c, -7., -3.6, 14., 8.9), 1., color(0xf8c45e));
        }
        "file" => {
            path(&[
                (-4.5, -6.),
                (1.5, -6.),
                (5., -2.5),
                (5., 6.),
                (-4.5, 6.),
                (-4.5, -6.),
            ]);
            path(&[(1.5, -6.), (1.5, -2.5), (5., -2.5)]);
        }
        "host" | "server" => {
            for y in [-6., 1.4] {
                outline(-6.5, y, 13., 4.8, 1);
                p.circle_filled(pt(-4., y + 2.4), 0.7, tint);
            }
        }
        "up" => path(&[(-4., 2.), (0., -2.), (4., 2.)]),
        "back" => hopterm_ui::Icon::Back.paint(ui, c, tint),
        "copy" => hopterm_ui::Icon::Copy.paint(ui, c, tint),
        "right" => {
            seg(-5., 0., 5., 0.);
            path(&[(0., -5.), (5., 0.), (0., 5.)]);
        }
        "refresh" => {
            p.add(Shape::line(
                (0..=20)
                    .map(|i| {
                        let a = 0.10 + 5.36 * i as f32 / 20.;
                        pt(5.3 * a.cos(), 5.3 * a.sin())
                    })
                    .collect(),
                stroke,
            ));
            path(&[(0., -4.), (4., -3.5), (4., -7.)]);
        }
        "chevron" => path(&[(-2., -4.), (2., 0.), (-2., 4.)]),
        "lock" => {
            outline(-4.5, -1.5, 9., 7., 1);
            path(&[
                (-2.6, -1.5),
                (-2.6, -4.),
                (-1.4, -5.7),
                (1.4, -5.7),
                (2.6, -4.),
                (2.6, -1.5),
            ]);
            seg(0., 1., 0., 3.);
        }
        "more" => {
            for x in [-4., 0., 4.] {
                p.circle_filled(pt(x, 0.), 1.1, tint);
            }
        }
        "upload" | "download" => {
            path(&[(-6., 2.), (-6., 5.5), (6., 5.5), (6., 2.)]);
            seg(0., -6., 0., 2.);
            let (a, b) = if name == "upload" {
                (-2., -6.)
            } else {
                (-2., 2.)
            };
            path(&[(-4., a), (0., b), (4., a)]);
        }
        "sidebar" | "split" => {
            outline(-7., -5.6, 14., 11.2, 1);
            let x = if name == "sidebar" { -2.3 } else { 0. };
            seg(x, -5.5, x, 5.5);
        }
        "terminal" => {
            path(&[(-6., -5.), (-1., 0.), (-6., 5.)]);
            seg(0., 5., 6., 5.);
        }
        "close" => {
            seg(-3.75, -3.75, 3.75, 3.75);
            seg(-3.75, 3.75, 3.75, -3.75);
        }
        "plus" => {
            seg(-5., 0., 5., 0.);
            seg(0., -5., 0., 5.);
        }
        "moon" => path(&[
            (-1., -6.),
            (-4., -4.),
            (-6., 0.),
            (-5., 3.),
            (-2., 5.),
            (2., 5.),
            (5., 3.),
            (6., 1.),
            (3., 1.),
            (0., -1.),
            (-1., -4.),
            (-1., -6.),
        ]),
        "sun" | "settings" => {
            p.circle_stroke(c, 3., stroke);
            if name == "settings" {
                let pts = (0..=32)
                    .map(|i| {
                        let a = std::f32::consts::TAU * i as f32 / 32.;
                        let r = if (i + 1) % 4 < 2 { 7.2 } else { 5.75 };
                        pt(r * a.cos(), r * a.sin())
                    })
                    .collect();
                p.add(Shape::line(pts, stroke));
            } else {
                for i in 0..8 {
                    let a = i as f32 * std::f32::consts::FRAC_PI_4;
                    let v = Vec2::angled(a);
                    p.line_segment([c + v * 5., c + v * 6.6], stroke);
                }
            }
        }
        "cloud" => path(&[
            (-4., 5.),
            (-6., 4.5),
            (-7.5, 2.),
            (-7., 0.),
            (-5., -1.),
            (-4., -3.5),
            (-1., -5.),
            (1., -5.),
            (3.5, -3.),
            (4., -1.),
            (6., -0.6),
            (7.5, 1.5),
            (7., 4.),
            (5., 5.),
            (-4., 5.),
        ]),
        "signal" => {
            for i in 0..4 {
                let x = i as f32 * 3. - 4.5;
                seg(x, 4., x, 2. - i as f32 * 2.25);
            }
        }
        _ => {}
    }
}
pub fn ghost(ui: &mut Ui, r: Rect, id: &str) -> Response {
    let resp = ui.interact(r, ui.id().with(id), Sense::click());
    let label = match id {
        "commands" => "Open command palette",
        "theme" => "Switch light and dark themes",
        "hide" => "Hide sidebar",
        "open" => "Show sidebar",
        "split" => "Toggle split view",
        "new-tab" => "Open a session",
        title => title,
    };
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let kind = if matches!(id, "commands" | "theme" | "new-tab") {
        hopterm_ui::Face::Normal
    } else {
        hopterm_ui::Face::Toolbar
    };
    hopterm_ui::face(ui, r, &resp, kind, true);
    resp
}
pub fn caption(ui: &mut Ui, logo: TextureId, label: &str) {
    let r = ui.max_rect();
    let p = ui.painter();
    let dark = ui.visuals().dark_mode;
    let stops = if dark {
        [
            (0., 0x14305a),
            (0.66, 0x1c477d),
            (0.82, 0x1b4273),
            (1., 0x19375e),
        ]
    } else {
        [
            (0., 0x163875),
            (0.45, 0x1c56a4),
            (0.81, 0x3679c6),
            (1., 0x245ca6),
        ]
    };
    for stops in stops.windows(2) {
        let (x, a) = stops[0];
        let (y, b) = stops[1];
        gradient(
            p,
            Rect::from_min_max(
                pos2(r.left() + x * r.width(), r.top()),
                pos2(r.left() + y * r.width(), r.bottom()),
            ),
            color(a),
            color(b),
            true,
        );
    }
    p.hline(
        r.x_range(),
        r.top() + 0.5,
        Stroke::new(1.0f32, C::from_white_alpha(24)),
    );
    p.hline(
        r.x_range(),
        r.bottom() - 0.5,
        Stroke::new(1.0f32, C::from_black_alpha(60)),
    );
    p.image(
        logo,
        box_at(r.min, 10., 5.5, 24., 24.),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        C::WHITE,
    );
    p.text(
        r.left_center() + vec2(44., 0.),
        Align2::LEFT_CENTER,
        "HopTerm",
        bold(15.),
        C::WHITE,
    );
    let title = Rect::from_min_max(r.min, r.max - vec2(144., 0.));
    p.with_clip_rect(title).text(
        r.left_center() + vec2(117., 0.),
        Align2::LEFT_CENTER,
        format!("—   {label}"),
        FontId::proportional(14.),
        color(0xecf4ff),
    );
    if cfg!(windows) {
        let press = ui.interact(
            title.shrink2(vec2(3., 4.)),
            ui.id().with("move"),
            Sense::click_and_drag(),
        );
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if press.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max))
        }
        if press.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag)
        }
        for (index, (hint, cmd)) in [
            ("Minimize", ViewportCommand::Minimized(true)),
            (
                if max { "Restore" } else { "Maximize" },
                ViewportCommand::Maximized(!max),
            ),
            ("Close window", ViewportCommand::Close),
        ]
        .into_iter()
        .enumerate()
        {
            let area = box_at(r.right_top(), -138. + 46. * index as f32, 0., 46., 35.);
            let b = ui
                .interact(area, ui.id().with(hint), Sense::click())
                .on_hover_text(hint);
            b.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), hint));
            if b.hovered() || b.has_focus() {
                p.rect_filled(
                    area,
                    0.,
                    if b.is_pointer_button_down_on() {
                        C::from_black_alpha(66)
                    } else if index == 2 {
                        color(0xc42b1c)
                    } else {
                        C::from_white_alpha(29)
                    },
                );
            }
            let c = area.center()
                + vec2(
                    0.,
                    if b.is_pointer_button_down_on() {
                        1.
                    } else {
                        0.
                    },
                );
            let stroke = Stroke::new(1.05f32, C::WHITE);
            match index {
                0 => {
                    p.line_segment([c - vec2(5., 0.), c + vec2(5., 0.)], stroke);
                }
                1 => {
                    p.rect_stroke(
                        Rect::from_center_size(c, vec2(10., 10.)),
                        0.,
                        stroke,
                        StrokeKind::Inside,
                    );
                }
                _ => icon(ui, "close", c, C::WHITE),
            }
            if b.clicked() {
                ui.ctx().send_viewport_cmd(cmd);
            }
        }
    } else {
        p.text(
            r.right_center() - vec2(13., 0.),
            Align2::RIGHT_CENTER,
            "HopTerm",
            FontId::proportional(12.),
            C::WHITE,
        );
    }
}
pub fn resize_edges(ui: &Ui) {
    if !cfg!(windows) || ui.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    use ResizeDirection::*;
    let r = ui.max_rect();
    let w = r.width();
    let h = r.height();
    for (direction, cursor, x, y, sx, sy) in [
        (North, CursorIcon::ResizeVertical, 7., 0., w - 14., 4.),
        (South, CursorIcon::ResizeVertical, 7., h - 4., w - 14., 4.),
        (East, CursorIcon::ResizeHorizontal, w - 4., 7., 4., h - 14.),
        (West, CursorIcon::ResizeHorizontal, 0., 7., 4., h - 14.),
        (NorthWest, CursorIcon::ResizeNwSe, 0., 0., 7., 7.),
        (SouthEast, CursorIcon::ResizeNwSe, w - 7., h - 7., 7., 7.),
        (NorthEast, CursorIcon::ResizeNeSw, w - 7., 0., 7., 7.),
        (SouthWest, CursorIcon::ResizeNeSw, 0., h - 7., 7., 7.),
    ] {
        let resp = ui
            .interact(
                box_at(r.min, x, y, sx, sy),
                ui.id().with(("resize", x as i32, y as i32)),
                Sense::drag(),
            )
            .on_hover_cursor(cursor);
        if resp.drag_started() {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}
pub fn footer_row(ui: &mut Ui, r: Rect, name: &str, title: &str, key: Option<&str>) -> Response {
    let resp = ghost(ui, r, title);
    icon(ui, name, r.left_center() + vec2(18., 0.), muted(ui));
    ui.painter().text(
        r.left_center() + vec2(37., 0.),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.),
        ui.visuals().text_color(),
    );
    if let Some(k) = key {
        keycap(ui, r.right_center() - vec2(34., 0.), k);
    }
    resp
}
pub fn inset(ui: &Ui, r: Rect) {
    rounded_panel(ui.painter(), r, 3, sunken(ui));
    ui.painter()
        .rect_stroke(r, 3., Stroke::new(1.0f32, line(ui)), StrokeKind::Inside);
}

/// Preserve egui's rounded edges. The opaque middle does not need a texture.
pub fn rounded_panel(p: &Painter, r: Rect, radius: u8, fill: C) {
    #[cfg(windows)]
    {
        let middle = r.shrink2(vec2(0., f32::from(radius) + 1.));
        if crate::software::paint(p, middle, [fill; 4]) {
            for strip in [
                Rect::from_min_max(r.min, middle.right_top()),
                Rect::from_min_max(middle.left_bottom(), r.max),
            ] {
                p.with_clip_rect(strip).rect_filled(r, radius, fill);
            }
            return;
        }
    }
    p.rect_filled(r, radius, fill);
}
