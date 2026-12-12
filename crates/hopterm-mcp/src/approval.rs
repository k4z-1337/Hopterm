//! A fresh desktop process gets one private pipe pair. It has no SSH path,
//! MCP transport or ability to initiate a restart on its own.
use eframe::egui;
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
        Box::new(|_| Ok(Box::new(prompt))),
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
        let q = &self.request;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(9.);
            ui.heading("Restart a user service?");
            ui.label("An MCP client requested this change. It can interrupt work or start an inactive service.");
            ui.separator();
            ui.label("SSH account and host");
            ui.monospace(format!("{} on {}  (port {})", q.user, q.host, q.port));
            ui.label("Connection alias");
            ui.monospace(&q.alias);
            ui.label("User service");
            ui.monospace(&q.unit);
            ui.separator();
            ui.label("Type the full service name to allow one restart.");
            ui.add(egui::TextEdit::singleline(&mut self.typed).char_limit(80).desired_width(f32::INFINITY));
            ui.add_space(8.);
            ui.horizontal(|ui| {
                if ui.button("Deny").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else if ui.add_enabled(self.typed == q.unit, egui::Button::new("Restart once")).clicked() {
                    self.accepted.store(true, Ordering::Release);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ui.weak(format!("Expires in {}s", remaining.as_secs() + 1));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
