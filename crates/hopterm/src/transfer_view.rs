//! Transfer progress: smoothed speed, time left and a plain progress bar.
//! Drawing is static (no animation) so Remote Desktop and GDI repaint little.
use crate::metrics::{size, used_of};
use crate::session::Job;
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, vec2};
use std::time::{Duration, Instant};

/// Samples closer together than this are merged into the next one.
const MIN_STEP: Duration = Duration::from_millis(250);
/// Roughly how many seconds of history the speed reflects.
const SMOOTHING: f64 = 3.;
/// Without progress for this long, the speed is no longer shown.
const STALE: Duration = Duration::from_secs(5);

/// Exponentially smoothed transfer speed in bytes per second.
#[derive(Default, Clone, Copy, Debug)]
pub struct Rate {
    at: Option<Instant>,
    bytes: u64,
    speed: Option<f64>,
}

impl Rate {
    pub fn update(&mut self, bytes: u64, now: Instant) {
        let Some(at) = self.at else {
            self.at = Some(now);
            self.bytes = bytes;
            return;
        };
        if bytes < self.bytes {
            // A restart from a checked partial or a new attempt.
            *self = Self {
                at: Some(now),
                bytes,
                speed: None,
            };
            return;
        }
        let dt = now.saturating_duration_since(at);
        if dt < MIN_STEP {
            return;
        }
        let secs = dt.as_secs_f64();
        let instant = (bytes - self.bytes) as f64 / secs;
        let alpha = 1. - (-secs / SMOOTHING).exp();
        self.speed = Some(match self.speed {
            Some(s) => s + alpha * (instant - s),
            None => instant,
        });
        self.at = Some(now);
        self.bytes = bytes;
    }

    /// Bytes per second, or `None` before two samples or after a stall.
    pub fn speed(&self, now: Instant) -> Option<f64> {
        let at = self.at?;
        (now.saturating_duration_since(at) < STALE)
            .then_some(self.speed?)
            .filter(|s| *s >= 1.)
    }
}

/// "~45s left", "~1m 20s left", "~2h 05m left".
pub fn eta(remaining: u64, speed: f64) -> Option<String> {
    if speed < 1. {
        return None;
    }
    let secs = (remaining as f64 / speed).ceil();
    if !secs.is_finite() || secs > 99. * 3600. {
        return None;
    }
    let secs = secs as u64;
    Some(match secs {
        0..=59 => format!("~{}s left", secs.max(1)),
        60..=3599 => format!("~{}m {:02}s left", secs / 60, secs % 60),
        _ => format!("~{}h {:02}m left", secs / 3600, secs % 3600 / 60),
    })
}

pub fn speed_text(speed: f64) -> String {
    format!("{}/s", size(speed, true))
}

/// Fraction done, when the total is known.
pub fn fraction(job: &Job) -> Option<f32> {
    let total = job.total.filter(|t| *t > 0)?;
    Some((job.bytes as f64 / total as f64).clamp(0., 1.) as f32)
}

/// "48.2 MiB / 1.3 GiB · 4% · 12.4 MiB/s · ~1m 20s left" while active.
pub fn detail(job: &Job, now: Instant) -> String {
    let mut parts = Vec::with_capacity(4);
    match job.total.filter(|t| *t > 0) {
        Some(total) => {
            parts.push(used_of(job.bytes as f64, total as f64));
            parts.push(format!("{:.0}%", fraction(job).unwrap_or(0.) * 100.));
        }
        None => parts.push(size(job.bytes as f64, true)),
    }
    if !job.done
        && let Some(speed) = job.rate.speed(now)
    {
        parts.push(speed_text(speed));
        if let Some(left) = job
            .total
            .and_then(|t| eta(t.saturating_sub(job.bytes), speed))
        {
            parts.push(left);
        }
    }
    parts.join("  ·  ")
}

/// A flat bar. Unknown totals show an empty track rather than an animation.
pub fn bar(ui: &mut Ui, fraction: Option<f32>, fill: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.), Sense::hover());
    if !ui.is_rect_visible(r) {
        return;
    }
    let v = ui.visuals();
    let p = ui.painter();
    p.rect_filled(r, 3., v.extreme_bg_color);
    if let Some(f) = fraction.filter(|f| *f > 0.) {
        let done = Rect::from_min_size(r.min, vec2((r.width() * f).max(6.), r.height()));
        p.rect_filled(done, 3., fill);
    }
    p.rect_stroke(
        r,
        3.,
        Stroke::new(1.0f32, v.widgets.noninteractive.bg_stroke.color),
        StrokeKind::Inside,
    );
}

/// "3 files  ·  120 MiB / 2.1 GiB  ·  6%" across active transfers.
pub fn overall<'a>(jobs: impl Iterator<Item = &'a Job>) -> Option<String> {
    let (mut count, mut bytes, mut total, mut known) = (0usize, 0u64, 0u64, true);
    for j in jobs.filter(|j| !j.done) {
        count += 1;
        bytes += j.bytes;
        match j.total {
            Some(t) => total += t,
            None => known = false,
        }
    }
    if count < 2 {
        return None;
    }
    Some(if known && total > 0 {
        format!(
            "{count} files  ·  {}  ·  {:.0}%",
            used_of(bytes as f64, total as f64),
            (bytes as f64 * 100. / total as f64).min(100.)
        )
    } else {
        format!("{count} files  ·  {}", size(bytes as f64, true))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_is_smoothed_and_ignores_bursty_samples() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut r = Rate::default();
        r.update(0, at(0));
        assert_eq!(r.speed(at(0)), None);
        r.update(1_000_000, at(1000));
        assert_eq!(r.speed(at(1000)).unwrap().round(), 1_000_000.);
        // Samples inside the merge window wait for the next one.
        r.update(9_000_000, at(1100));
        assert_eq!(r.speed(at(1100)).unwrap().round(), 1_000_000.);
        // One fast second moves the estimate only part of the way.
        r.update(5_000_000, at(2000));
        let s = r.speed(at(2000)).unwrap();
        assert!(s > 1_500_000. && s < 3_000_000., "{s}");
        // A stall hides the speed instead of showing a stale number.
        assert_eq!(r.speed(at(8000)), None);
        // A restart from a smaller offset begins again.
        r.update(10, at(9000));
        assert_eq!(r.speed(at(9000)), None);
    }

    #[test]
    fn time_left_reads_naturally() {
        assert_eq!(eta(45, 1.).as_deref(), Some("~45s left"));
        assert_eq!(eta(1, 100.).as_deref(), Some("~1s left"));
        assert_eq!(eta(80, 1.).as_deref(), Some("~1m 20s left"));
        assert_eq!(eta(7500, 1.).as_deref(), Some("~2h 05m left"));
        assert_eq!(eta(10, 0.), None);
        assert_eq!(eta(u64::MAX, 1.), None);
        assert_eq!(speed_text(12.4 * 1024. * 1024.), "12.4 MiB/s");
    }
}
