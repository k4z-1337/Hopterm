use crate::{chrome, model::Theme};
use egui::{Color32 as C, *};
pub fn color(hex: u32) -> C {
    C::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}
pub fn accent(ui: &Ui) -> C {
    if ui.visuals().dark_mode {
        color(0x67e9b0)
    } else {
        color(0x057050)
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
                "C:/Windows/Fonts/consola.ttf",
                "C:/Windows/Fonts/CascadiaMono.ttf",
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
    let mut strong = fonts.families[&FontFamily::Proportional].clone();
    let faces = [
        "C:/Windows/Fonts/seguisb.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ];
    if let Some(bytes) = faces
        .iter()
        .filter(|p| std::path::Path::new(p).is_absolute())
        .find_map(|p| std::fs::read(p).ok())
    {
        fonts
            .font_data
            .insert("semibold".into(), FontData::from_owned(bytes).into());
        strong.insert(0, "semibold".into());
    }
    fonts.families.insert(chrome::bold(13.).family, strong);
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
            0x191f29, 0x10151d, 0x242e3b, 0x293546, 0x203f60, 0x364255, 0xe7ecf4, 0xb7c4d5,
            0x87bbff,
        ],
        Theme::Classic => [
            0x17263b, 0x101c30, 0x203857, 0x305285, 0x254b7c, 0x3b5882, 0xf2f5ff, 0xb7cae8,
            0x76afff,
        ],
        Theme::Paper => [
            0xebeff4, 0xffffff, 0xf8fbff, 0xe3effe, 0xdbeafe, 0xb9c3d1, 0x17253b, 0x384960,
            0x1e5daa,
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
        s.animation_time = 0.07;
        s.spacing.item_spacing = vec2(6., 6.);
        s.spacing.button_padding = vec2(9., 5.);
        s.spacing.interact_size.y = 25.;
        s.spacing.window_margin = 14.into();
        s.spacing.combo_width = 135.;
        s.spacing.menu_margin = 6.into();
        s.text_styles.insert(TextStyle::Heading, chrome::bold(17.));
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(13.));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(13.));
    });
}
pub use hopterm_ui::{Button as ActionButton, Face, Icon, face};

pub fn primary(ui: &mut Ui, label: &str) -> Response {
    ui.add(ActionButton::primary(label).font(chrome::bold(13.)))
}
pub fn confirm(ui: &mut Ui, label: &str, icon: Icon) -> Response {
    ui.add(
        ActionButton::primary(label)
            .with_icon(icon)
            .font(chrome::bold(13.)),
    )
}
pub fn danger(ui: &mut Ui, label: &str) -> Response {
    ui.add(ActionButton::danger(label).font(chrome::bold(13.)))
}
pub fn action_button(ui: &mut Ui, label: &str, icon: Icon) -> Response {
    ui.add(ActionButton::new(label).with_icon(icon))
}
pub fn choice<T: PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    option: T,
    label: &str,
    icon: Icon,
) -> Response {
    let selected = *current == option;
    let mut resp = ui.add(ActionButton::new(label).with_icon(icon).selected(selected));
    if resp.clicked() && !selected {
        *current = option;
        resp.mark_changed();
    }
    resp
}

pub fn checkmark(ui: &Ui, tick: Rect, response: &Response, checked: bool, enabled: bool) {
    let dark = ui.visuals().dark_mode;
    let blue = ui.visuals().hyperlink_color;
    let p = ui.painter();
    if checked {
        p.rect_filled(tick, 3., blue);
        Icon::Check.paint(
            ui,
            tick.center(),
            if dark { color(0x112943) } else { C::WHITE },
        );
    } else {
        p.rect(
            tick,
            3.,
            sunken(ui),
            Stroke::new(
                1.0_f32,
                if dark {
                    color(0x788ba3)
                } else {
                    color(0x64798e)
                },
            ),
            StrokeKind::Inside,
        );
    }
    if enabled && (response.hovered() || response.has_focus()) {
        p.rect_stroke(
            tick.expand(2.),
            4.,
            Stroke::new(1.0_f32, blue),
            StrokeKind::Inside,
        );
    }
}

pub fn check(ui: &mut Ui, checked: &mut bool, label: impl AsRef<str>) -> Response {
    let label = label.as_ref();
    let ink = ui.visuals().text_color();
    let text = ui.painter().layout(
        label.into(),
        TextStyle::Body.resolve(ui.style()),
        ink,
        (ui.available_width() - 23.).max(30.),
    );
    let (rect, mut resp) = ui.allocate_exact_size(
        vec2(text.size().x + 23., (text.size().y + 4.).max(24.)),
        Sense::click(),
    );
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    resp.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *checked, label)
    });
    let y = rect.center().y;
    let tick = Rect::from_center_size(pos2(rect.left() + 8., y), Vec2::splat(15.));
    checkmark(ui, tick, &resp, *checked, ui.is_enabled());
    ui.painter()
        .galley(pos2(rect.left() + 23., y - text.size().y / 2.), text, ink);
    resp
}

// Leave the menu flat at rest. A single full-width hit area includes the shortcut.
pub fn menu_item(ui: &mut Ui, enabled: bool, label: &str, shortcut: &str, glyph: &str) -> Response {
    let shortcut = if cfg!(target_os = "macos") {
        shortcut.replace("Ctrl", "Cmd")
    } else {
        shortcut.to_owned()
    };
    let text = ui.painter().layout_no_wrap(
        label.into(),
        TextStyle::Button.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    let hint = ui
        .painter()
        .layout_no_wrap(shortcut, FontId::proportional(12.), muted(ui));
    let gutter = if glyph.is_empty() { 9. } else { 32. };
    // Avoid inheriting the initial popup width (often 600 points).
    let width = ui
        .available_width()
        .min(265.)
        .max(gutter + text.size().x + hint.size().x + 28.);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 27.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled && ui.is_enabled(), label));
    let r = if enabled {
        face(ui, rect, &response, Face::Toolbar, true)
    } else {
        rect
    };
    if !glyph.is_empty() {
        chrome::icon(
            ui,
            glyph,
            r.left_center() + vec2(15., 0.),
            ui.visuals().hyperlink_color,
        );
    }
    let p = ui.painter();
    p.galley(
        pos2(r.left() + gutter, r.center().y - text.size().y / 2.),
        text,
        ui.visuals().text_color(),
    );
    p.galley(
        pos2(
            r.right() - hint.size().x - 9.,
            r.center().y - hint.size().y / 2.,
        ),
        hint,
        muted(ui),
    );
    if !enabled {
        p.rect_filled(r, 0., ui.visuals().window_fill.gamma_multiply(0.5));
    }
    response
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
pub fn row(ui: &mut Ui, kind: &str, name: &str, right: &str, selected: bool) -> Response {
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::click_and_drag());
    let p = ui.painter();
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, name)
    });
    if selected || response.hovered() || response.has_focus() {
        let inside = r.shrink2(vec2(0., 0.5));
        p.rect_filled(
            inside,
            3.,
            if selected {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.hovered.bg_fill
            },
        );
        if selected {
            p.rect_stroke(
                inside,
                3.,
                Stroke::new(
                    1.0f32,
                    if ui.visuals().dark_mode {
                        color(0x38618d)
                    } else {
                        color(0xa5c6f2)
                    },
                ),
                StrokeKind::Inside,
            );
        }
    }
    chrome::icon(
        ui,
        kind,
        r.left_center() + vec2(15., 0.),
        ui.visuals().hyperlink_color,
    );
    let right = p.text(
        r.right_center() - vec2(8., 0.),
        Align2::RIGHT_CENTER,
        right,
        FontId::proportional(12.),
        muted(ui),
    );
    let left = r.left_center() + vec2(32., 0.);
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
