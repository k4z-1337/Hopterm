use super::Icon;
use egui::{Color32 as Color, emath::GuiRounding, *};

impl Icon {
    /// A 14-point grid keeps small toolbar symbols legible without an icon font.
    pub fn paint(self, ui: &Ui, center: Pos2, ink: Color) {
        let p = ui.painter();
        let c = center.round_to_pixel_center(p.pixels_per_point());
        let pt = |x, y| c + vec2(x, y);
        let stroke = Stroke::new(1.45_f32, ink);
        let line = |points: &[(f32, f32)]| {
            p.add(Shape::line(
                points.iter().map(|&(x, y)| pt(x, y)).collect(),
                stroke,
            ));
        };
        let boxed = |x, y, w, h| {
            p.rect_stroke(
                Rect::from_min_size(pt(x, y), vec2(w, h)),
                1.,
                stroke,
                StrokeKind::Middle,
            );
        };
        match self {
            Icon::Up | Icon::Down | Icon::Upload | Icon::Download => {
                let up = matches!(self, Icon::Up | Icon::Upload);
                let tray = matches!(self, Icon::Upload | Icon::Download);
                let dy = if up { 1. } else { -1. };
                let tip = if up {
                    -5.
                } else if tray {
                    2.
                } else {
                    5.
                };
                let end = if tray && up { 2. } else { dy * 5. };
                line(&[(-4., tip + dy * 4.), (0., tip), (4., tip + dy * 4.)]);
                line(&[(0., tip), (0., end)]);
                if tray {
                    line(&[(-6., 2.), (-6., 5.), (6., 5.), (6., 2.)]);
                }
            }
            Icon::Next | Icon::Back => {
                let d = if matches!(self, Icon::Next) { 1. } else { -1. };
                line(&[(d, -4.), (d * 5., 0.), (d, 4.)]);
                line(&[(-d * 5., 0.), (d * 5., 0.)]);
            }
            Icon::Play => {
                p.add(Shape::convex_polygon(
                    vec![pt(-3., -5.), pt(5., 0.), pt(-3., 5.)],
                    ink,
                    Stroke::NONE,
                ));
            }
            Icon::Check => line(&[(-4.5, 0.), (-1.5, 3.), (4.5, -3.5)]),
            Icon::Plus => {
                line(&[(-5., 0.), (5., 0.)]);
                line(&[(0., -5.), (0., 5.)]);
            }
            Icon::Close => {
                line(&[(-4., -4.), (4., 4.)]);
                line(&[(-4., 4.), (4., -4.)]);
            }
            Icon::Save => {
                line(&[
                    (-5., -5.),
                    (3., -5.),
                    (5., -3.),
                    (5., 5.),
                    (-5., 5.),
                    (-5., -5.),
                ]);
                line(&[(-2., -5.), (-2., -2.), (2., -2.), (2., -5.)]);
                line(&[(-3., 5.), (-3., 1.), (3., 1.), (3., 5.)]);
            }
            Icon::Folder => {
                line(&[
                    (-6., -2.),
                    (-6., -5.),
                    (-2., -5.),
                    (0., -3.),
                    (5., -3.),
                    (5., -1.),
                ]);
                line(&[(-6., -1.), (6., -1.), (5., 5.), (-5., 5.), (-6., -1.)]);
            }
            Icon::Trash => {
                line(&[(-4., -2.), (-3., 5.), (3., 5.), (4., -2.)]);
                line(&[(-5., -4.), (5., -4.)]);
                line(&[(-1., -6.), (1., -6.)]);
            }
            Icon::Refresh => {
                let path = (0..=16)
                    .map(|i| {
                        let a = (i as f32) * 0.32 + 0.42;
                        pt(a.cos() * 5., a.sin() * 5.)
                    })
                    .collect();
                p.add(Shape::line(path, stroke));
                line(&[(5., -6.), (5., -2.), (1., -2.)]);
            }
            Icon::Copy => {
                boxed(-2., -2., 7., 8.);
                line(&[(-4., 2.), (-5., 2.), (-5., -5.), (2., -5.), (2., -4.)]);
            }
            Icon::Lock => {
                boxed(-4.5, -1., 9., 7.);
                line(&[
                    (-3., -1.),
                    (-3., -4.),
                    (-1., -6.),
                    (1., -6.),
                    (3., -4.),
                    (3., -1.),
                ]);
                line(&[(0., 2.), (0., 3.)]);
            }
            Icon::Key => {
                p.circle_stroke(pt(3., -3.), 3., stroke);
                line(&[(1., -1.), (-5., 5.), (-2., 5.)]);
                line(&[(-2., 2.), (-1., 3.)]);
            }
            Icon::Terminal => {
                line(&[(-5., -4.), (-1., 0.), (-5., 4.)]);
                line(&[(0., 4.), (5., 4.)]);
            }
            Icon::Sun => {
                p.circle_stroke(c, 3., stroke);
                for i in 0..8 {
                    let u = Vec2::angled(std::f32::consts::FRAC_PI_4 * i as f32);
                    p.line_segment([c + u * 5., c + u * 6.], stroke);
                }
            }
            Icon::Moon => {
                line(&[
                    (0., -5.),
                    (-3., -4.),
                    (-5., -1.),
                    (-5., 2.),
                    (-3., 5.),
                    (1., 6.),
                    (4., 4.),
                    (5., 2.),
                    (2., 2.),
                    (-1., 0.),
                    (-1., -3.),
                    (0., -5.),
                ]);
            }
            Icon::Windows => {
                boxed(-6., -5., 12., 10.);
                line(&[(-6., -2.), (6., -2.)]);
            }
        }
    }
}
