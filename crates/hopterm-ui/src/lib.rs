//! Small native-style egui controls shared by the desktop, terminal and agent prompt.
//! Painting is independent of allocation so fixed-size toolbars use the same faces.
use egui::{Color32 as Color, emath::GuiRounding, *};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Normal,
    Primary,
    Danger,
    Selected,
    Toolbar,
}

#[derive(Clone, Copy)]
pub enum Icon {
    Up,
    Down,
    Close,
    Play,
    Check,
    Key,
    Save,
    Upload,
    Plus,
    Back,
    Folder,
    Trash,
    Refresh,
    Copy,
    Next,
    Download,
    Terminal,
    Lock,
    Sun,
    Moon,
    Windows,
}

/// Per-theme button colors as `[top, bottom, rim]`, plus a compact sizing flag.
/// Without a skin the controls keep their built-in dark and light faces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Skin {
    pub normal: [u32; 3],
    pub selected: [u32; 3],
    pub primary: [u32; 3],
    pub compact: bool,
}

fn skin_id() -> Id {
    Id::new("hopterm-ui-skin")
}

/// Install button colors for this context. Call again after every theme change.
pub fn set_skin(ctx: &Context, skin: Option<Skin>) {
    ctx.data_mut(|d| match skin {
        Some(skin) => d.insert_temp(skin_id(), skin),
        None => d.remove::<Skin>(skin_id()),
    });
}

pub fn skin(ctx: &Context) -> Option<Skin> {
    ctx.data(|d| d.get_temp(skin_id()))
}

fn rgb(c: u32) -> Color {
    Color::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// One-pixel facets with a rolled top edge and a darker rail along the bottom.
/// The vertices stop inside the outline so corners stay transparent.
fn surface(p: &Painter, rect: Rect, top: Color, bottom: Color, rim: Color, down: bool) {
    let r = rect.round_to_pixels(p.pixels_per_point());
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(8);
    mesh.indices.reserve(18);
    for (y, inset, tone) in [
        (r.top() + 0.5, 2.5, top),
        (r.top() + 2.5, 0.5, top),
        (r.bottom() - 2.5, 0.5, bottom),
        (r.bottom() - 0.5, 2.5, bottom),
    ] {
        mesh.colored_vertex(pos2(r.left() + inset, y), tone);
        mesh.colored_vertex(pos2(r.right() - inset, y), tone);
    }
    for i in [0, 2, 4] {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 2, i + 1, i + 3);
    }
    p.add(mesh);
    let inner = r.shrink(1.);
    let high = Color::from_white_alpha(if down { 22 } else { 46 });
    let low = Color::from_black_alpha(if down { 64 } else { 37 });
    let (a, b) = if down { (low, high) } else { (high, low) };
    let stroke = |color| Stroke::new(1.0f32, color);
    p.hline(inner.x_range().shrink(2.), inner.top() + 0.5, stroke(a));
    p.hline(inner.x_range().shrink(2.), inner.bottom() - 0.5, stroke(b));
    p.rect_stroke(r, 4., stroke(rim), StrokeKind::Inside);
}

/// Returns the depressed content rectangle. Keep the hit rectangle fixed while pressing.
pub fn face(ui: &Ui, r: Rect, response: &Response, kind: Face, enabled: bool) -> Rect {
    let p = ui.painter();
    let dark = ui.visuals().dark_mode;
    let enabled = enabled && ui.is_enabled();
    let pressed = enabled && response.is_pointer_button_down_on();
    let hot = enabled && (response.hovered() || response.has_focus());
    if !ui.is_rect_visible(r) || (kind == Face::Toolbar && !hot && !pressed) {
        return r;
    }
    if !enabled {
        p.rect(
            r,
            4.,
            ui.visuals().faint_bg_color,
            Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
            StrokeKind::Inside,
        );
        return r;
    }
    let skin = skin(ui.ctx());
    let [mut top, mut bottom, mut rim] = match (kind, dark, skin) {
        (Face::Danger, _, _) => [0xbb4347, 0x8f222f, 0xea8c89],
        (Face::Primary, _, Some(s)) => s.primary,
        (Face::Selected, _, Some(s)) => s.selected,
        (_, _, Some(s)) => s.normal,
        (Face::Primary, _, None) => [0x3377c7, 0x1a5297, 0x76aff4],
        (Face::Selected, true, None) => [0x1c3859, 0x285484, 0x689fdc],
        (Face::Selected, false, None) => [0xb2d1f7, 0xe1eeff, 0x4478b7],
        (_, true, None) => [0x364456, 0x242f3e, 0x526279],
        (_, false, None) => [0xffffff, 0xdde4ee, 0x98a6b8],
    }
    .map(rgb);
    let down = pressed || kind == Face::Selected;
    if pressed {
        top = bottom.lerp_to_gamma(Color::BLACK, 0.19);
        rim = ui.visuals().hyperlink_color;
    } else if hot {
        let tint = if matches!(kind, Face::Primary | Face::Danger) {
            Color::WHITE
        } else {
            ui.visuals().hyperlink_color
        };
        top = top.lerp_to_gamma(tint, 0.10);
        bottom = bottom.lerp_to_gamma(tint, 0.12);
        rim = if kind == Face::Danger {
            rgb(0xffbdbb)
        } else {
            ui.visuals().hyperlink_color
        };
    }
    if !down {
        p.rect_filled(
            r.translate(vec2(0., 1.)),
            4.,
            Color::from_black_alpha(if dark { 85 } else { 32 }),
        );
    }
    surface(p, r, top, bottom, rim, down);
    if response.has_focus() {
        let ring = if dark { rgb(0xb7dcff) } else { rgb(0x104e9b) };
        p.rect_stroke(
            r.expand(1.8),
            5.,
            Stroke::new(1.4_f32, ring),
            StrokeKind::Inside,
        );
    }
    r.translate(vec2(0., if pressed { 1. } else { 0. }))
}

/// Draw a menu icon at the provided center point.
pub type MenuIcon<'a> = &'a dyn Fn(&Ui, Pos2);

/// Leave the menu flat at rest. A single full-width hit area includes the shortcut.
pub fn menu_item(
    ui: &mut Ui,
    enabled: bool,
    label: &str,
    shortcut: &str,
    icon: Option<MenuIcon<'_>>,
) -> Response {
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
    let hint = ui.painter().layout_no_wrap(
        shortcut,
        FontId::proportional(12.),
        ui.visuals().weak_text_color(),
    );
    let gutter = if icon.is_none() { 9. } else { 32. };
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
    if let Some(draw) = icon {
        draw(ui, r.left_center() + vec2(15., 0.));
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
        ui.visuals().weak_text_color(),
    );
    if !enabled {
        p.rect_filled(r, 0., ui.visuals().window_fill.gamma_multiply(0.5));
    }
    response
}

#[must_use = "Add the button to a UI"]
pub struct Button<'a> {
    label: &'a str,
    face: Face,
    icon: Option<Icon>,
    icon_only: bool,
    font: Option<FontId>,
    choice: Option<bool>,
}
impl<'a> Button<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            face: Face::Normal,
            icon: None,
            icon_only: false,
            font: None,
            choice: None,
        }
    }
    pub fn primary(label: &'a str) -> Self {
        Self {
            face: Face::Primary,
            ..Self::new(label)
        }
    }
    pub fn danger(label: &'a str) -> Self {
        Self {
            face: Face::Danger,
            ..Self::new(label)
        }
    }
    pub fn icon(icon: Icon, label: &'a str) -> Self {
        Self {
            icon: Some(icon),
            icon_only: true,
            ..Self::new(label)
        }
    }
    pub fn with_icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn font(mut self, font: FontId) -> Self {
        self.font = Some(font);
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.choice = Some(selected);
        if selected {
            self.face = Face::Selected;
        }
        self
    }
}
impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let strong = matches!(self.face, Face::Primary | Face::Danger);
        let ink = if strong && ui.is_enabled() {
            Color::WHITE
        } else {
            ui.visuals().text_color()
        };
        let text = (!self.icon_only).then(|| {
            ui.painter().layout_no_wrap(
                self.label.to_owned(),
                self.font
                    .unwrap_or_else(|| TextStyle::Button.resolve(ui.style())),
                ink,
            )
        });
        let gap = if self.icon.is_some() && !self.icon_only {
            21.
        } else {
            0.
        };
        let width = text.as_ref().map_or(0., |t| t.size().x) + gap;
        let compact = skin(ui.ctx()).is_some_and(|s| s.compact);
        let size = if let Some(t) = &text {
            let (pad, min) = if compact { (6., 25.) } else { (10., 29.) };
            vec2(
                (width.ceil() + pad * 2. + 2.).max(if strong { 84. } else { 62. }),
                (t.size().y + pad).max(min),
            )
        } else {
            Vec2::splat(if compact { 23. } else { 26. })
        };
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        resp.widget_info(|| match self.choice {
            Some(selected) => WidgetInfo::selected(
                WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                self.label,
            ),
            None => WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), self.label),
        });
        if ui.is_rect_visible(rect) {
            let r = face(ui, rect, &resp, self.face, true);
            let left = r.center().x - width / 2.;
            if let Some(icon) = self.icon {
                let x = if self.icon_only {
                    r.center().x
                } else {
                    left + 7.
                };
                icon.paint(
                    ui,
                    pos2(x, r.center().y),
                    if strong {
                        ink
                    } else {
                        ui.visuals().hyperlink_color
                    },
                );
            }
            if let Some(text) = text {
                ui.painter().galley(
                    pos2(left + gap, r.center().y - text.size().y / 2.),
                    text,
                    ink,
                );
            }
        }
        resp
    }
}

mod icons;
