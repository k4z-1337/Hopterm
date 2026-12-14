//! A single docked monitor for the focused SSH tab.
mod details;
#[cfg(test)]
mod visibility;
use crate::{
    chrome::bold,
    session::{State, Tab},
    style::{accent, color, line, muted},
};
pub use details::Selection;
use egui::{Color32 as C, *};
use hopterm_ssh::{Command, Metrics};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const HISTORY: Duration = Duration::from_secs(60);
const STALE: Duration = Duration::from_secs(10);
const PALETTE: [u32; 4] = [0x65f2ac, 0x73c1ff, 0xc1a1ff, 0xffca69];

impl crate::App {
    /// The compact strip still shows readings. In a split or grid only the
    /// focused pane owns it. Unfocused windows can still be visible.
    pub(super) fn sync_monitoring(&mut self, ctx: &Context) {
        let visible = !self.quit
            && ctx.input(|i| {
                let view = i.viewport();
                view.minimized != Some(true) && view.inner_rect.is_none_or(|r| r.is_positive())
            });
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.set_monitor_visible(visible && index == self.active);
        }
    }
}

impl Tab {
    fn set_monitor_visible(&mut self, visible: bool) {
        let enabled = visible && self.monitor && self.supports_monitor();
        if enabled == self.monitor_started.is_some() {
            return;
        }
        self.monitor_started = enabled.then(Instant::now);
        self.seen = None;
        self.send(Command::Monitor(enabled));
    }

    pub(super) fn record_metrics(&mut self, sample: Metrics) {
        // A queued response may outlive a pause or a fast switch away and back.
        let (Some(requested), Some(started), Some(at)) = (
            self.monitor_started,
            sample.collector_started,
            sample.sampled_at,
        ) else {
            return;
        };
        if started < requested || at < started {
            return;
        }
        if self.samples.len() >= 60 {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.seen = Some(at);
    }

    pub(super) fn fresh_metrics(&self) -> bool {
        self.state == State::Live
            && self.monitor
            && self.seen.is_some_and(|at| at.elapsed() < STALE)
    }
}

pub(crate) fn size(mut amount: f64, decimal: bool) -> String {
    let mut unit = "B";
    for next in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if amount < 1024. {
            break;
        }
        amount /= 1024.;
        unit = next;
    }
    if (decimal || amount.fract() != 0.) && amount < 100. && unit != "B" {
        format!("{amount:.1} {unit}")
    } else {
        format!("{amount:.0} {unit}")
    }
}

fn unit(mut amount: f64) -> (f64, &'static str) {
    let mut unit = "B";
    for next in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if amount < 1024. {
            break;
        }
        amount /= 1024.;
        unit = next;
    }
    (amount, unit)
}

fn number(amount: f64, unit: &str) -> String {
    if amount < 100. && unit != "B" && (amount * 10.).round() % 10. != 0. {
        format!("{amount:.1}")
    } else {
        format!("{amount:.0}")
    }
}

/// "664 / 935 GiB", or "512 MiB / 16 GiB" when the units differ.
pub(crate) fn used_of(used: f64, total: f64) -> String {
    let (t, total_unit) = unit(total);
    let (u, used_unit) = unit(used.clamp(0., total.max(0.)));
    if used_unit == total_unit {
        format!(
            "{} / {} {total_unit}",
            number(u, used_unit),
            number(t, total_unit)
        )
    } else {
        format!(
            "{} {used_unit} / {} {total_unit}",
            number(u, used_unit),
            number(t, total_unit)
        )
    }
}

struct Reading<'a> {
    label: &'a str,
    value: String,
    extra: String,
    /// Shown instead of `extra` when the meter is too narrow.
    short: String,
}
fn readings(m: &Metrics) -> [Reading<'_>; 4] {
    let unknown = || "—".to_owned();
    let rate = |v: Option<f64>| v.map_or_else(unknown, |n| format!("{}/s", size(n, false)));
    let percent = |used: f64, total: f64| format!("{:.0}%", used * 100. / total);
    let ram = m.used_kib.zip(m.total_kib.filter(|t| *t > 0));
    let disk = m.disk.zip(m.disk_total_kib);
    [
        Reading {
            label: "CPU",
            value: m.cpu.map_or_else(unknown, |n| format!("{n:.0}%")),
            extra: String::new(),
            short: String::new(),
        },
        Reading {
            label: "RAM",
            value: ram.map_or_else(
                || {
                    m.used_kib
                        .map_or_else(unknown, |n| size(n as f64 * 1024., true))
                },
                |(u, t)| percent(u as f64, t as f64),
            ),
            extra: ram.map_or_else(String::new, |(u, t)| {
                used_of(u as f64 * 1024., t as f64 * 1024.)
            }),
            short: m.total_kib.map_or_else(String::new, |n| {
                format!("of {}", size(n as f64 * 1024., false))
            }),
        },
        Reading {
            label: "Disk /",
            value: m.disk.map_or_else(unknown, |n| format!("{n}%")),
            // Prefer the exact used blocks. Older samples only carried the
            // whole percent, so derive the amount from it as a fallback.
            extra: disk.map_or_else(String::new, |(pct, t)| {
                let total = t as f64 * 1024.;
                let used = m
                    .disk_used_kib
                    .map_or_else(|| total * pct.min(100) as f64 / 100., |u| u as f64 * 1024.);
                used_of(used, total)
            }),
            short: m.disk_total_kib.map_or_else(String::new, |n| {
                format!("of {}", size(n as f64 * 1024., false))
            }),
        },
        Reading {
            label: m.interface.as_deref().unwrap_or("Network"),
            value: format!("↓ {}", rate(m.rx)),
            extra: format!("↑ {}", rate(m.tx)),
            short: String::new(),
        },
    ]
}

// Use observation times so gaps and slow probes cannot extend the chart past
// one minute. During startup, scale to the available observations.
fn history(samples: &VecDeque<Metrics>) -> Vec<(f32, &Metrics)> {
    let Some(end) = samples.back().and_then(|m| m.sampled_at) else {
        return Vec::new();
    };
    let mut out = samples
        .iter()
        .rev()
        .filter_map(|m| Some((end.checked_duration_since(m.sampled_at?)?, m)))
        .take_while(|(age, _)| *age <= HISTORY)
        .map(|(age, m)| (age.as_secs_f32(), m))
        .collect::<Vec<_>>();
    out.reverse();
    out
}

fn trace(
    p: &Painter,
    area: Rect,
    samples: &[(f32, &Metrics)],
    measure: impl Fn(&Metrics) -> Option<f64>,
    max: f64,
    ink: C,
    rate: bool,
) {
    let span = samples.first().map_or(1., |s| s.0.max(0.01));
    let x = |age: f32| area.right() - area.width() * age / span;
    let mut points = Vec::with_capacity(samples.len());
    let finish = |points: &mut Vec<Pos2>| {
        if let [point] = points[..] {
            p.circle_filled(point, 1.6, ink);
        } else if points.len() > 1 {
            let mut mesh = Mesh::default();
            for (i, point) in points.iter().enumerate() {
                mesh.colored_vertex(*point, ink.linear_multiply(0.23));
                mesh.colored_vertex(pos2(point.x, area.bottom()), ink.linear_multiply(0.008));
                if i > 0 {
                    let j = (2 * i) as u32;
                    mesh.add_triangle(j - 2, j - 1, j);
                    mesh.add_triangle(j - 1, j + 1, j);
                }
            }
            p.add(Shape::mesh(mesh));
            p.add(Shape::line(
                std::mem::take(points),
                Stroke::new(1.55_f32, ink),
            ));
        }
        points.clear();
    };
    for (i, &(age, m)) in samples.iter().enumerate() {
        if i > 0 && samples[i - 1].0 - age > 5. {
            finish(&mut points);
        }
        let Some(n) = measure(m).filter(|n| n.is_finite()) else {
            finish(&mut points);
            continue;
        };
        let y = area.bottom() - 1.5 - (area.height() - 3.) * (n / max).clamp(0., 1.) as f32;
        // The first valid rate covers the entire interval since the baseline.
        if rate && i == 1 && points.is_empty() && span - age <= 5. {
            points.push(pos2(x(span), y));
        }
        points.push(pos2(x(age), y));
    }
    finish(&mut points);
}

fn plot(ui: &Ui, r: Rect, index: usize, samples: &[(f32, &Metrics)], last: &Metrics, active: bool) {
    let p = ui.painter();
    let dark = ui.visuals().dark_mode;
    let ink = color(PALETTE[index]).gamma_multiply(if active { 1. } else { 0.60 });
    if !dark {
        p.rect_filled(r.expand(1.), 2., C::WHITE);
    }
    p.rect_filled(r, 2., color(if dark { 0x0d151f } else { 0x101923 }));
    let area = r.shrink(1.);
    let body = p.with_clip_rect(area);
    if index == 2 {
        for i in 0..40 {
            let start = area.min
                + vec2(
                    area.width() * (4. + i as f32 * 7.35) / 300.,
                    area.height() / 6.,
                );
            let filled = last.disk.is_some_and(|used| used as f64 > i as f64 * 2.5);
            let bar = Rect::from_min_size(start, vec2(area.width() / 60., area.height() * 2. / 3.));
            body.rect_filled(bar, 0., if filled { ink } else { color(0x263b50) });
        }
    } else {
        let grid = Stroke::new(0.78_f32, color(0x274052));
        for i in 1..10 {
            body.vline(
                area.left() + area.width() * i as f32 / 10.,
                area.y_range(),
                grid,
            );
        }
        for i in 1..4 {
            body.hline(
                area.x_range(),
                area.top() + area.height() * i as f32 / 4.,
                grid,
            );
        }
        match index {
            0 => trace(&body, area, samples, |m| m.cpu, 100., ink, true),
            1 => trace(
                &body,
                area,
                samples,
                |m| Some(m.used_kib? as f64 * 100. / m.total_kib.filter(|n| *n > 0)? as f64),
                100.,
                ink,
                false,
            ),
            _ => {
                let max = samples
                    .iter()
                    .flat_map(|(_, m)| details::rates(m, last.interface.as_deref()))
                    .flatten()
                    .fold(1_f64, f64::max)
                    * 1.2;

                trace(
                    &body,
                    area,
                    samples,
                    |m| details::rates(m, last.interface.as_deref())[1],
                    max,
                    ink.gamma_multiply(0.48),
                    true,
                );
                trace(
                    &body,
                    area,
                    samples,
                    |m| details::rates(m, last.interface.as_deref())[0],
                    max,
                    ink,
                    true,
                );
            }
        }
    }
    p.rect_stroke(
        r,
        2.,
        Stroke::new(1.0_f32, color(if dark { 0x364255 } else { 0x354655 })),
        StrokeKind::Inside,
    );
}

fn label(ui: &Ui, r: Rect, item: &Reading<'_>, index: usize) {
    let p = ui.painter().with_clip_rect(r);
    let small = r.width() < 163.;
    let y = r.center().y;
    let ink = ui.visuals().text_color();
    let name = p.layout_no_wrap(
        item.label.into(),
        bold(if small { 11.5 } else { 12.5 }),
        muted(ui),
    );
    let main = p.layout_no_wrap(
        item.value.clone(),
        FontId::monospace(if small { 11.5 } else { 13. }),
        ink,
    );
    let font = FontId::monospace(if small || index == 3 { 11. } else { 12. });
    let room = r.width() - main.size().x;
    let need = 5. + if index == 3 { 0. } else { name.size().x + 4. };
    let mut extra = p.layout_no_wrap(item.extra.clone(), font.clone(), muted(ui));
    if room < extra.size().x + need && !item.short.is_empty() {
        extra = p.layout_no_wrap(item.short.clone(), font, muted(ui));
    }
    let mut start = r.right() - main.size().x;
    if !item.extra.is_empty() && room >= extra.size().x + need {
        p.galley(
            pos2(r.right() - extra.size().x, y - extra.size().y / 2.),
            extra.clone(),
            muted(ui),
        );
        start -= extra.size().x + 5.;
    }
    p.galley(pos2(start, y - main.size().y / 2.), main, ink);
    if start - r.left() >= name.size().x + 3. {
        p.galley(pos2(r.left(), y - name.size().y / 2.), name, muted(ui));
    }
}

fn button(ui: &Ui, center: Pos2, kind: &str, help: &str) -> bool {
    let r = Rect::from_center_size(center, vec2(31., 28.));
    let response = ui
        .interact(r, ui.id().with(kind), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(help);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), help));
    let p = ui.painter();
    let center = hopterm_ui::face(ui, r, &response, hopterm_ui::Face::Toolbar, true).center();
    let stroke = Stroke::new(1.3_f32, muted(ui));
    match kind {
        "details" => {
            for (x, y) in [(-2.5, -3.), (2.5, 3.)] {
                p.hline((center.x - 6.)..=(center.x + 6.), center.y + y, stroke);
                p.circle_filled(center + vec2(x, y), 2.3, stroke.color);
            }
        }
        "pause" => {
            for x in [-2.5, 2.5] {
                p.vline(center.x + x, (center.y - 5.)..=(center.y + 5.), stroke);
            }
        }
        "play" => {
            p.add(Shape::convex_polygon(
                vec![
                    center + vec2(-3., -5.),
                    center + vec2(5., 0.),
                    center + vec2(-3., 5.),
                ],
                stroke.color,
                Stroke::NONE,
            ));
        }
        _ => {
            let dy = if kind == "expand" { -2. } else { 2. };
            p.add(Shape::line(
                vec![
                    center + vec2(-4., -dy),
                    center + vec2(0., dy),
                    center + vec2(4., -dy),
                ],
                stroke,
            ));
        }
    };
    response.clicked()
}

pub fn show(ui: &mut Ui, t: &mut Tab, collapsed: &mut bool) -> bool {
    let (panel, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let p = ui.painter();
    if ui.visuals().dark_mode {
        crate::chrome::panel(p, panel, ui.visuals().panel_fill);
    } else {
        crate::chrome::gradient(p, panel, color(0xf2f5f9), color(0xe7ecf2), false);
        p.hline(
            panel.x_range(),
            panel.top() + 1.5,
            Stroke::new(1.0_f32, C::WHITE),
        );
    }
    p.hline(
        panel.x_range(),
        panel.top() + 0.5,
        Stroke::new(1.0_f32, line(ui)),
    );
    let y = panel.top() + 17.5;
    let x = panel.left() + 21.;
    let age = t.seen.map(|i| i.elapsed());
    let live = t.state == State::Live;
    let active = t.fresh_metrics();
    if active && let Some(elapsed) = age {
        ui.ctx().request_repaint_after(STALE - elapsed);
    }
    let status = if !live {
        "Offline"
    } else if !t.monitor {
        "Paused"
    } else if active {
        "Last 60 s"
    } else {
        "Waiting for stats"
    };
    let pulse = [
        (0., 0.),
        (4., 0.),
        (7., -6.),
        (10., 6.),
        (12., 0.),
        (15., 0.),
    ]
    .map(|(dx, dy)| pos2(x + dx, y + dy));
    p.add(Shape::line(
        pulse.to_vec(),
        Stroke::new(1.25_f32, if active { accent(ui) } else { muted(ui) }),
    ));
    let right = panel.right();
    let toggle = if *collapsed {
        button(ui, pos2(right - 30., y), "expand", "Show live resources")
    } else {
        button(
            ui,
            pos2(right - 30., y),
            "collapse",
            "Collapse live resources",
        )
    };
    let pause = if t.monitor {
        button(ui, pos2(right - 69., y), "pause", "Pause monitoring")
    } else {
        button(ui, pos2(right - 69., y), "play", "Resume monitoring")
    };
    if pause && live {
        t.monitor = !t.monitor;
    }
    let mut details = button(
        ui,
        pos2(right - 108., y),
        "details",
        "Resource details and CSV export",
    );
    let hit = Rect::from_min_max(panel.min, pos2(right - 127., panel.top() + 34.));
    let title = ui
        .interact(hit, ui.id().with("resource-title"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let data = t
        .samples
        .back()
        .map(|m| t.resources.project(m))
        .unwrap_or_default();
    let mut rows = readings(&data);
    if let Some(path) = t.resources.mount.as_deref() {
        rows[2].label = path;
    }
    let ink = ui.visuals().text_color();
    if *collapsed {
        let text = if active {
            t.name.clone()
        } else {
            format!("{} · {status}", t.name)
        };
        let mut cursor = p
            .with_clip_rect(hit)
            .text(pos2(x + 24., y), Align2::LEFT_CENTER, text, bold(12.5), ink)
            .right();
        for item in &rows {
            let text = format!("{}  {}", item.label, item.value);
            let g = p.layout_no_wrap(text, FontId::proportional(12.5), muted(ui));
            if cursor + 22. + g.size().x > hit.right() {
                break;
            }
            cursor += 22.;
            p.galley(pos2(cursor, y - g.size().y / 2.), g.clone(), muted(ui));
            cursor += g.size().x;
        }
    } else {
        let text = p.text(
            pos2(x + 25., y),
            Align2::LEFT_CENTER,
            "Live resources",
            bold(13.),
            ink,
        );
        let end = p.text(
            pos2(right - 132., y),
            Align2::RIGHT_CENTER,
            status,
            FontId::proportional(12.),
            muted(ui),
        );
        if end.left() > text.right() + 25. {
            p.with_clip_rect(Rect::from_min_max(
                hit.min,
                pos2(end.left() - 9., hit.bottom()),
            ))
            .text(
                pos2(text.right() + 14., y),
                Align2::LEFT_CENTER,
                &t.name,
                FontId::proportional(13.),
                muted(ui),
            );
        }
        let samples = history(&t.samples);
        let compact = panel.width() < 640.;
        let columns = if compact { 2 } else { 4 };
        let width = panel.width() / columns as f32;
        let inset = if width >= 225. {
            17.
        } else if width >= 190. {
            12.
        } else {
            8.
        };
        let top = panel.top() + 35.;
        let height =
            (panel.bottom() - top - if compact { 4. } else { 11. }) / if compact { 2. } else { 1. };
        for (i, item) in rows.iter().enumerate() {
            let col = i % columns;
            let left = panel.left() + width * col as f32;
            let cell = Rect::from_min_size(
                pos2(left, top + height * (i / columns) as f32),
                vec2(width, height),
            );
            if col != 0 {
                p.vline(left, cell.y_range(), Stroke::new(1.0_f32, line(ui)));
                if !ui.visuals().dark_mode {
                    p.vline(left + 1., cell.y_range(), Stroke::new(1.0_f32, C::WHITE));
                }
            }
            let pad = cell.shrink2(vec2(inset, 0.));
            let head = if compact { 16. } else { 19. };
            label(
                ui,
                Rect::from_min_size(pad.min, vec2(pad.width(), head)),
                item,
                i,
            );
            let area = Rect::from_min_max(
                pad.min + vec2(0., if compact { 17. } else { 24. }),
                pad.max - vec2(0., if compact { 2. } else { 0. }),
            );
            if area.height() > 5. && area.width() > 5. {
                plot(ui, area, i, &samples, &data, active);
            }
            details |= ui
                .interact(cell, ui.id().with(("metric", i)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "{}  {} {}\nClick for details and CSV export",
                    item.label, item.value, item.extra
                ))
                .clicked();
        }
    }
    if toggle || title.clicked() {
        *collapsed = !*collapsed;
    }
    details
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_uses_one_minute_of_real_observation_times() {
        let now = Instant::now();
        let samples = [0, 2, 42, 62]
            .into_iter()
            .map(|n| Metrics {
                sampled_at: Some(now + Duration::from_secs(n)),
                ..Default::default()
            })
            .collect();
        let points = history(&samples);
        assert_eq!(
            points.iter().map(|s| s.0).collect::<Vec<_>>(),
            [60., 20., 0.]
        );
    }

    #[test]
    fn absent_readings_stay_unknown_and_units_come_from_the_server() {
        let sample = Metrics {
            disk_total_kib: Some(80 * 1024 * 1024),
            total_kib: Some(8 * 1024 * 1024),
            used_kib: Some(3 * 1024 * 1024),
            ..Default::default()
        };
        let rows = readings(&sample);
        assert_eq!(rows[0].value, "—");
        assert_eq!(rows[1].value, "38%");
        assert_eq!(rows[1].extra, "3 / 8 GiB");
        assert_eq!(rows[1].short, "of 8 GiB");
        assert_eq!(rows[2].value, "—");
        assert_eq!(rows[2].extra, "");
        assert_eq!(rows[2].short, "of 80 GiB");
        assert_eq!(rows[3].value, "↓ —");
        let disk = Metrics {
            disk: Some(71),
            disk_total_kib: Some(935 * 1024 * 1024),
            used_kib: Some(512 * 1024),
            ..Default::default()
        };
        let rows = readings(&disk);
        assert_eq!(rows[1].value, "512 MiB");
        assert_eq!(rows[1].extra, "");
        assert_eq!(rows[2].value, "71%");
        assert_eq!(rows[2].extra, "664 / 935 GiB");
        // A 935 GiB disk at 70.6% shows 660 GiB, not the 664 GiB that the
        // rounded-up 71% would suggest.
        let exact = Metrics {
            disk_used_kib: Some(660 * 1024 * 1024),
            ..disk
        };
        assert_eq!(readings(&exact)[2].extra, "660 / 935 GiB");
    }

    #[test]
    fn used_and_total_share_a_unit_unless_magnitudes_differ() {
        const GIB: f64 = 1024. * 1024. * 1024.;
        assert_eq!(used_of(664. * GIB, 935. * GIB), "664 / 935 GiB");
        assert_eq!(used_of(0.5 * GIB, 16. * GIB), "512 MiB / 16 GiB");
        assert_eq!(used_of(7.8 * GIB, 15.6 * GIB), "7.8 / 15.6 GiB");
        assert_eq!(used_of(1.5 * 1024. * GIB, 2. * 1024. * GIB), "1.5 / 2 TiB");
        assert_eq!(used_of(0., 8. * GIB), "0 B / 8 GiB");
        // A full or over-reported disk never shows more than the total.
        assert_eq!(used_of(9. * GIB, 8. * GIB), "8 / 8 GiB");
    }
}
