//! A fresh desktop process gets one private pipe pair. It has no SSH path,
//! MCP transport or ability to initiate a restart on its own.
use eframe::egui::{self, Align, Color32, Label, RichText, Stroke, Ui, vec2};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::{Read, Write},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

pub const ARG: &str = "--local-restart-approval";
pub const DEADLINE: Duration = Duration::from_secs(30);
pub const DENIED: &str = "Local approval denied, expired or desktop unavailable. Nothing sent.";
const LIMIT: u64 = 2048;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub alias: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub unit: String,
    nonce: String,
}

impl Question {
    pub fn new(alias: &str, host: &str, user: &str, port: u16, unit: &str) -> Self {
        Self {
            alias: alias.into(),
            host: host.into(),
            user: user.into(),
            port,
            unit: unit.into(),
            nonce: uuid::Uuid::new_v4().simple().to_string(),
        }
    }

    fn accepts(&self, success: bool, reply: &[u8]) -> bool {
        success && reply == self.nonce.as_bytes()
    }
}

pub async fn confirm(question: Question) -> Result<(), &'static str> {
    #[cfg(target_os = "linux")]
    if !["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|v| env::var_os(v).is_some_and(|s| !s.is_empty()))
    {
        return Err(DENIED);
    }
    let mut cmd = Command::new(env::current_exe().map_err(|_| DENIED)?);
    cmd.arg(ARG)
        .env_remove("HOPTERM_MCP_CONFIG")
        .env_remove("SSH_AUTH_SOCK")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn().map_err(|_| DENIED)?;
    let packet = serde_json::to_vec(&question).map_err(|_| DENIED)?;
    let mut input = child.stdin.take().ok_or(DENIED)?;
    input.write_all(&packet).await.map_err(|_| DENIED)?;
    drop(input);
    let mut reply = Vec::new();
    child
        .stdout
        .take()
        .ok_or(DENIED)?
        .take(33)
        .read_to_end(&mut reply)
        .await
        .map_err(|_| DENIED)?;
    let success = child.wait().await.map_err(|_| DENIED)?.success();
    question
        .accepts(success, &reply)
        .then_some(())
        .ok_or(DENIED)
}

pub fn desktop() -> Result<(), &'static str> {
    let mut packet = Vec::new();
    std::io::stdin()
        .take(LIMIT)
        .read_to_end(&mut packet)
        .map_err(|_| DENIED)?;
    let request: Question = serde_json::from_slice(&packet).map_err(|_| DENIED)?;
    let nonce = request.nonce.clone();
    let accepted = Arc::new(AtomicBool::new(false));
    let prompt = Prompt {
        request,
        typed: String::new(),
        accepted: accepted.clone(),
        start: Instant::now(),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([540., 410.])
            .with_min_inner_size([460., 380.]),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "HopTerm · Restart approval",
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            Ok(Box::new(prompt))
        }),
    )
    .map_err(|_| DENIED)?;
    if !accepted.load(Ordering::Acquire) {
        return Err(DENIED);
    }
    std::io::stdout()
        .write_all(nonce.as_bytes())
        .map_err(|_| DENIED)
}

struct Prompt {
    request: Question,
    typed: String,
    accepted: Arc<AtomicBool>,
    start: Instant,
}

const PANEL: Color32 = Color32::from_rgb(0x19, 0x1f, 0x29);
const INSET: Color32 = Color32::from_rgb(0x10, 0x15, 0x1d);
const INK: Color32 = Color32::from_rgb(0xe7, 0xec, 0xf4);
const MUTED: Color32 = Color32::from_rgb(0xb7, 0xc4, 0xd5);
const BORDER: Color32 = Color32::from_rgb(0x36, 0x42, 0x55);
const BLUE: Color32 = Color32::from_rgb(0x87, 0xbb, 0xff);

fn style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.extreme_bg_color = INSET;
    v.faint_bg_color = Color32::from_rgb(0x24, 0x2e, 0x3b);
    v.hyperlink_color = BLUE;
    v.text_edit_bg_color = Some(INSET);
    v.widgets.noninteractive.fg_stroke.color = INK;
    v.widgets.noninteractive.bg_stroke.color = BORDER;
    v.widgets.inactive.bg_stroke = Stroke::new(1_f32, BORDER);
    v.widgets.hovered.bg_stroke = Stroke::new(1_f32, BLUE);
    v.selection.stroke = Stroke::new(1_f32, BLUE);
    v.selection.bg_fill = Color32::from_rgb(0x20, 0x3f, 0x60);
    v.weak_text_color = Some(MUTED);
    ctx.set_visuals(v);
}

fn heading(ui: &mut Ui) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(24., 24.), egui::Sense::hover());
        let c = r.center();
        let stroke = Stroke::new(1.6_f32, BLUE);
        ui.painter().add(egui::Shape::closed_line(
            vec![
                c + vec2(0., -10.),
                c + vec2(8., -7.),
                c + vec2(8., 0.),
                c + vec2(6., 5.),
                c + vec2(0., 10.),
                c + vec2(-6., 5.),
                c + vec2(-8., 0.),
                c + vec2(-8., -7.),
            ],
            stroke,
        ));
        ui.painter().line_segment([c - vec2(0., 5.), c], stroke);
        ui.painter().circle_filled(c + vec2(0., 3.5), 1., BLUE);
        ui.heading(
            RichText::new("Restart a user service?")
                .size(19.)
                .color(INK),
        );
    });
    ui.label(RichText::new("An MCP client requested this restart. It can interrupt work or start an inactive service.").size(14.).color(MUTED));
}

fn detail(ui: &mut Ui, label: &str, value: &str, color: Color32) {
    ui.horizontal_top(|ui| {
        ui.add_sized(
            [100., 18.],
            Label::new(RichText::new(label).color(MUTED)).halign(Align::Min),
        );
        // Long DNS names and service names must be readable in full.
        ui.add(Label::new(RichText::new(value).monospace().size(14.).color(color)).wrap());
    });
}

impl Prompt {
    fn contents(&mut self, ui: &mut Ui, remaining: Duration) {
        let q = &self.request;
        ui.spacing_mut().item_spacing = vec2(9., 10.);
        heading(ui);
        egui::Frame::NONE
            .fill(INSET)
            .stroke(Stroke::new(1_f32, BORDER))
            .corner_radius(5)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.;
                detail(ui, "User service", &q.unit, BLUE);
                ui.separator();
                detail(ui, "Connection alias", &q.alias, INK);
                detail(ui, "SSH account", &q.user, INK);
                detail(ui, "Host", &q.host, INK);
                detail(ui, "Port", &q.port.to_string(), INK);
            });
        ui.label(RichText::new("Type the full service name to allow one restart.").size(14.));
        ui.add(
            egui::TextEdit::singleline(&mut self.typed)
                .char_limit(80)
                .font(egui::FontId::monospace(14.))
                .margin(egui::Margin::symmetric(9, 7))
                .hint_text("Service name")
                .desired_width(f32::INFINITY),
        );
        ui.separator();
        ui.horizontal(|ui| {
            if ui.add(hopterm_ui::Button::new("Deny")).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            } else if ui
                .add_enabled(
                    self.typed == q.unit,
                    hopterm_ui::Button::danger("Restart once"),
                )
                .clicked()
            {
                self.accepted.store(true, Ordering::Release);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.weak(format!("Expires in {}s", remaining.as_secs() + 1));
            });
        });
    }
}

impl eframe::App for Prompt {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let remaining = DEADLINE.saturating_sub(self.start.elapsed());
        if remaining.is_zero()
            || ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(PANEL).inner_margin(18))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.contents(ui, remaining);
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App;
    use egui::{Event, FullOutput, Pos2, RawInput, Rect};

    fn synthetic() -> Prompt {
        Prompt {
            request: Question::new("staging", "host.invalid", "demo", 22, "worker.service"),
            typed: String::new(),
            accepted: Arc::new(AtomicBool::new(false)),
            start: Instant::now(),
        }
    }

    fn draw(ctx: &egui::Context, prompt: &mut Prompt, events: Vec<Event>) -> FullOutput {
        let mut frame = eframe::Frame::_new_kittest();
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(460., 380.))),
                focused: true,
                events,
                ..Default::default()
            },
            |ctx| prompt.update(ctx, &mut frame),
        )
    }

    fn locate(output: &FullOutput, label: &str) -> Pos2 {
        output
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(text) = &s.shape
                    && text.galley.text() == label
                {
                    let rect = s.shape.visual_bounding_rect();
                    assert!(s.clip_rect.contains_rect(rect), "Clipped {label}");
                    Some(rect.center())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("Missing {label}"))
    }

    fn click(ctx: &egui::Context, prompt: &mut Prompt, pos: Pos2) {
        draw(ctx, prompt, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                ctx,
                prompt,
                vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }

    #[test]
    fn headless_restart_needs_the_exact_service_and_an_explicit_click() {
        let ctx = egui::Context::default();
        style(&ctx);
        let mut prompt = synthetic();
        let output = draw(&ctx, &mut prompt, vec![]);
        for value in [
            "staging",
            "demo",
            "host.invalid",
            "22",
            "worker.service",
            "Deny",
        ] {
            locate(&output, value);
        }
        let restart = locate(&output, "Restart once");
        click(&ctx, &mut prompt, restart);
        assert!(!prompt.accepted.load(Ordering::Acquire));
        click(&ctx, &mut prompt, locate(&output, "Service name"));
        draw(
            &ctx,
            &mut prompt,
            vec![Event::Text("worker.service".into())],
        );
        assert_eq!(prompt.typed, prompt.request.unit);
        assert!(!prompt.accepted.load(Ordering::Acquire));
        click(&ctx, &mut prompt, restart);
        assert!(prompt.accepted.load(Ordering::Acquire));
    }

    #[test]
    fn headless_long_service_name_wraps_without_truncation() {
        let ctx = egui::Context::default();
        style(&ctx);
        let mut prompt = synthetic();
        prompt.request.unit = format!("{}.service", "w".repeat(72));
        prompt.request.alias = "a".repeat(64);
        prompt.request.user = "u".repeat(64);
        prompt.request.host = vec!["h".repeat(62); 4].join(".");
        let output = draw(&ctx, &mut prompt, vec![]);
        locate(&output, &prompt.request.unit);
        locate(&output, &prompt.request.alias);
        assert!(!prompt.accepted.load(Ordering::Acquire));
    }

    #[test]
    fn headless_deny_and_expiry_keep_the_request_unapproved() {
        let ctx = egui::Context::default();
        style(&ctx);
        let mut prompt = synthetic();
        prompt.typed.clone_from(&prompt.request.unit);
        let output = draw(&ctx, &mut prompt, vec![]);
        click(&ctx, &mut prompt, locate(&output, "Deny"));
        assert!(!prompt.accepted.load(Ordering::Acquire));
        prompt.start -= DEADLINE;
        let expired = draw(&ctx, &mut prompt, vec![]);
        assert!(expired.shapes.is_empty());
        assert!(!prompt.accepted.load(Ordering::Acquire));
    }

    #[test]
    fn only_an_exact_reply_from_this_successful_child_counts() {
        let prompt = || Question::new("staging", "host.invalid", "demo", 22, "worker.service");
        let first = prompt();
        let reply = first.nonce.as_bytes();
        assert!(first.accepts(true, reply));
        assert!(!first.accepts(false, reply));
        assert!(!first.accepts(true, b"approved"));
        assert!(!first.accepts(true, b""));
        assert!(!prompt().accepts(true, reply));
    }
}
