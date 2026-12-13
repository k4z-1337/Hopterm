//! Lean drawing for Remote Desktop sessions and CPU rendering. Every frame is
//! rasterized on the CPU and then sent over the network, so translucent
//! full-window backdrops, soft shadows and hover animations cost far more
//! than they do on a local GPU. `HOPTERM_LEAN_UI=1` or `0` overrides detection.
use std::{
    ffi::OsStr,
    sync::atomic::{AtomicBool, Ordering},
};

static LEAN: AtomicBool = AtomicBool::new(false);

pub fn decide(choice: Option<&OsStr>, session: &str, cpu_adapter: bool) -> bool {
    match choice.and_then(OsStr::to_str) {
        Some("1") => true,
        Some("0") => false,
        _ => cpu_adapter || session.to_ascii_uppercase().starts_with("RDP-"),
    }
}

/// Call once before the first frame, after the renderer is known.
pub fn enable(on: bool) {
    LEAN.store(on, Ordering::Relaxed);
}

pub fn active() -> bool {
    LEAN.load(Ordering::Relaxed)
}

/// Applied after every theme change so a new theme cannot restore shadows.
pub fn apply(ctx: &egui::Context) {
    if active() {
        ctx.style_mut(trim);
    }
}

fn trim(style: &mut egui::Style) {
    style.animation_time = 0.0;
    style.visuals.window_shadow = egui::Shadow::NONE;
    style.visuals.popup_shadow = egui::Shadow::NONE;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_and_cpu_sessions_draw_lean_unless_overridden() {
        assert!(decide(None, "RDP-Tcp#0", false));
        assert!(decide(None, "rdp-tcp#3", false));
        assert!(decide(None, "Console", true));
        assert!(!decide(None, "Console", false));
        assert!(!decide(None, "", false));
        assert!(!decide(Some(OsStr::new("0")), "RDP-Tcp#0", true));
        assert!(decide(Some(OsStr::new("1")), "Console", false));
        assert!(decide(Some(OsStr::new("yes")), "RDP-Tcp#0", false));
    }

    #[test]
    fn trimmed_style_has_no_shadows_or_animation() {
        let mut style = egui::Style::default();
        trim(&mut style);
        assert_eq!(style.animation_time, 0.0);
        assert_eq!(style.visuals.window_shadow, egui::Shadow::NONE);
        assert_eq!(style.visuals.popup_shadow, egui::Shadow::NONE);
    }
}
