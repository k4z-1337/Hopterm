//! Explicit, opt-in desktop checks. The SSH route accepts only the disposable
//! loopback fixture, using its pinned host key and random one-run password.
use crate::{
    App,
    model::{Address, Method, Profile, decode},
    session::{State, Tab},
};
use egui::{Context, Event, ViewportCommand};
use hopterm_ssh::Auth;
use hopterm_terminal::TerminalEvent;
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq)]
enum Step {
    LocalPrompt,
    LocalOutput,
    Connected,
    Follow,
    Paused,
    CatchUp,
    OtherMonitor,
    Upload,
    Download,
    Demo,
    Light,
    Capture,
    Readback,
    Listening,
    ReadyCopy,
    Copying,
    Disconnect,
    Reconnecting,
    Done,
}

pub struct Smoke {
    dir: PathBuf,
    step: Step,
    started: Instant,
    page: usize,
    frames: u8,
}

/// A scripted window must not send desktop keystrokes, clipboard contents
/// or dropped files to its local shells or change the tab under test.
/// Preserve viewport close requests, focus notifications and GPU readback.
pub fn isolate_input(input: &mut egui::RawInput) {
    input
        .events
        .retain(|event| matches!(event, Event::Screenshot { .. } | Event::WindowFocused(_)));
    input.modifiers = egui::Modifiers::NONE;
    input.hovered_files.clear();
    input.dropped_files.clear();
}

impl Smoke {
    pub fn from_args() -> Option<Self> {
        let mut args = env::args_os().skip(1);
        let step = match args.next()?.to_str()? {
            "--smoke-test" => Step::LocalPrompt,
            "--smoke-ssh" => Step::Connected,
            _ => return None,
        };
        let dir = PathBuf::from(args.next().expect("Specify a new smoke directory"));
        assert!(args.next().is_none(), "Expected one new smoke directory");
        fs::create_dir(&dir).expect("Smoke checks require a new directory in an existing parent");
        // The Windows GUI binary has no console. Leave a source location for
        // failed smoke runs without serializing panic payloads, paths or credentials.
        let report = dir.join("panic-location.txt");
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            if let Some(location) = panic.location()
                && let Some(name) = Path::new(location.file()).file_name()
            {
                use std::io::Write;
                if let Ok(mut file) = fs::File::create_new(&report) {
                    let _ = writeln!(file, "{}:{}", name.to_string_lossy(), location.line());
                }
            }
            previous(panic);
        }));
        Some(Self {
            dir,
            step,
            started: Instant::now(),
            page: 0,
            frames: 0,
        })
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    pub fn start(&mut self, app: &mut App, ctx: &Context) {
        assert!(
            app.tabs.is_empty(),
            "Smoke checks require an empty workspace"
        );
        ctx.set_pixels_per_point(1.);
        ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1280., 784.)));
        app.files = self.step == Step::Connected;
        if app.files {
            for id in 1..=2 {
                app.add(fixture(id));
            }
        } else {
            app.local(ctx);
            app.local(ctx);
        }
        app.active = 0;
        app.split = Some(1);
        app.tabs[0].terminal.request_focus();
        self.started = Instant::now();
    }

    pub fn update(&mut self, app: &mut App, ctx: &Context) {
        if self.step == Step::Done {
            return;
        }
        assert!(
            self.started.elapsed() < Duration::from_secs(35),
            "Smoke timeout at {:?}",
            self.step
        );
        if matches!(self.step, Step::Disconnect | Step::Reconnecting) {
            self.check_reconnect(app, ctx);
            return;
        }
        assert_eq!(app.active, usize::from(self.step == Step::OtherMonitor));
        if app.tabs.len() == 2 {
            assert_eq!(app.split, Some(1 - app.active));
        }
        let [first, second, ..] = &mut app.tabs[..] else {
            panic!("Expected two smoke sessions")
        };
        for tab in [&*first, &*second] {
            assert!(
                !matches!(tab.state, State::Closed | State::Verify),
                "Smoke session unavailable at {:?}",
                self.step
            );
            assert!(
                tab.error.is_none() && tab.files.error.is_none(),
                "Smoke session error at {:?}",
                self.step
            );
        }
        // Keep pumping SSH, repaint and screenshot events without a busy loop.
        ctx.request_repaint_after(Duration::from_millis(25));
        match self.step {
            Step::LocalPrompt if prompt(first) && prompt(second) => {
                for (tab, n) in [(first, 7), (second, 13)] {
                    // Reset to the terminal's default colors and clear first. A
                    // console host can apply its own registry colors to cells,
                    // which would hide HopTerm's background from the color check.
                    #[cfg(windows)]
                    let command = format!(
                        "Write-Host -NoNewline ([char]27 + '[0m' + [char]27 + '[2J' + [char]27 + '[3J' + [char]27 + '[H'); Write-Output ('HOPTERM_' + (37 * {n}))\r"
                    );
                    #[cfg(unix)]
                    let command = format!("printf 'HOPTERM_%d\\n' \"$((37 * {n}))\"\r");
                    input(tab, &command);
                }
                self.step = Step::LocalOutput;
            }
            Step::LocalOutput => {
                let a = first.terminal.visible_text();
                let b = second.terminal.visible_text();
                if a.contains("HOPTERM_259") && b.contains("HOPTERM_481") {
                    assert!(!a.contains("HOPTERM_481") && !b.contains("HOPTERM_259"));
                    self.step = Step::Capture;
                }
            }
            Step::Connected if folder(first, "/srv/app") && folder(second, "/srv/app") => {
                assert!(first.files.following() && second.files.following());
                input(first, "cd logs\rpwd\r");
                input(second, "cd public\rpwd\r");
                self.step = Step::Follow;
            }
            Step::Follow if folder(first, "/srv/app/logs") && folder(second, "/srv/app/public") => {
                assert!(first.files.entries.iter().any(|e| e.name == "test.txt"));
                first.toggle_follow(false);
                input(first, "cd ..\rpwd\rls\r");
                self.step = Step::Paused;
            }
            Step::Paused if first.terminal.visible_text().contains("server.log") => {
                assert!(!first.files.following() && folder(first, "/srv/app/logs"));
                assert!(second.files.following() && folder(second, "/srv/app/public"));
                first.toggle_follow(true);
                self.step = Step::CatchUp;
            }
            Step::CatchUp if folder(first, "/srv/app") && measured(first) => {
                assert!(first.files.following() && folder(second, "/srv/app/public"));
                assert!(first.files.entries.iter().any(|e| e.name == "server.log"));
                assert!(second.samples.is_empty());
                app.select(1);
                self.step = Step::OtherMonitor;
            }
            Step::OtherMonitor if measured(second) => {
                assert!(measured(first) && !first.fresh_metrics());
                // Exercise the desktop upload review, not just the SFTP library.
                use hopterm_transfers::{Focus, Gesture};
                let src = self.dir.join("sample.txt");
                fs::write(&src, b"HopTerm file smoke test\n").unwrap();
                let review = || crate::files::Review {
                    tab: first.id,
                    pending: first
                        .files
                        .explorer
                        .as_ref()
                        .unwrap()
                        .begin(Gesture::Drop(Some("logs")), Focus::Files)
                        .unwrap(),
                    paths: vec![src.clone()],
                };
                assert!(review().submit(second, false, &Default::default()).is_err());
                review().submit(first, false, &Default::default()).unwrap();
                app.select(0);
                self.step = Step::Upload;
            }
            Step::Upload if first.files.jobs[0].done => {
                let job = &first.files.jobs[0];
                assert!(job.error.is_none());
                assert_eq!(job.remote, "/srv/app/logs/sample.txt");
                assert!(second.files.jobs.is_empty());
                second.transfer(
                    crate::session::Direction::Download,
                    self.dir.join("roundtrip.txt"),
                    job.remote.clone(),
                );
                self.step = Step::Download;
            }
            Step::Download if second.files.jobs[0].done => {
                assert!(second.files.jobs[0].error.is_none());
                assert_eq!(
                    fs::read(self.dir.join("roundtrip.txt")).unwrap(),
                    b"HopTerm file smoke test\n"
                );
                first.files.jobs.clear();
                app.toggle_split(ctx);
                app.local(ctx);
                app.select(0);
                self.step = Step::Demo;
            }
            Step::Demo
                if first.fresh_metrics()
                    && first.samples.back().is_some_and(|m| m.cpu.is_some())
                    && first.samples.len()
                        >= if env::var_os("HOPTERM_SCREENSHOT_HISTORY").is_some() {
                            12
                        } else {
                            3
                        } =>
            {
                input(first, "clear\rls -lh\rtail -n 3 logs/access.log\ruptime\r");
                self.step = Step::Capture;
            }
            Step::Light if folder(first, "/srv/app/logs") => {
                first.toggle_follow(false);
                first.files.selected = Some("access.log".into());
                first.files.selection.insert("access.log".into());
                input(first, "cd ..\r");
                self.step = Step::Capture;
            }
            Step::Listening if first.tunnels.smoke_ready() => {
                assert!(matches!(app.dialog,Some(crate::Dialog::Tunnels(id)) if id==first.id));
                self.step = Step::Capture;
            }
            Step::ReadyCopy if folder(first, "/srv/app") && folder(second, "/srv/app/public") => {
                let source = first.id;
                let name = "compose.yaml".to_owned();
                first.files.selected = Some(name.clone());
                first.files.selection.clear();
                first.files.selection.insert(name.clone());
                let review = crate::relay::Review::new(app, source, vec![name])
                    .expect("Review between two pinned tabs");
                app.dialog = Some(crate::Dialog::Relay(Box::new(review)));
                self.step = Step::Capture;
            }
            Step::Copying if first.files.jobs.last().is_some_and(|job| job.done) => {
                let job = first.files.jobs.last().unwrap();
                assert!(job.error.is_none());
                assert!(job.direction == crate::session::Direction::Relay);
                assert_eq!(job.destination.as_ref().unwrap().tab, second.id);
                if second
                    .files
                    .entries
                    .iter()
                    .any(|e| e.name == "compose.yaml" && e.size == 13)
                {
                    input(second, "exit\r");
                    self.step = Step::Disconnect;
                }
            }
            Step::Capture if self.frames < 12 => {
                // A desktop shell may apply its own window placement after the first frame.
                if self.page == 0 && self.frames == 3 {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1280., 784.)));
                }
                self.frames += 1;
            }
            Step::Capture => {
                // A minimized Windows surface can have zero width. Do not ask
                // the renderer for readback until there is a drawable viewport.
                // The same overall timeout and non-blank image assertion apply.
                if ctx.input(|i| {
                    let viewport = i.viewport();
                    viewport.minimized == Some(true)
                        || viewport.inner_rect.is_some_and(|r| !r.is_positive())
                }) {
                    return;
                }
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
                self.step = Step::Readback;
            }
            Step::Readback => {
                let image = ctx.input(|i| {
                    i.events.iter().find_map(|event| match event {
                        Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                if let Some(image) = image {
                    let name = [
                        "desktop.png",
                        "light.png",
                        "split.png",
                        "editor.png",
                        "settings.png",
                        "backup.png",
                        "commands.png",
                        "tunnels.png",
                        "resume.png",
                        "copy-to-server.png",
                        "changelog.png",
                    ][self.page];
                    #[cfg(windows)]
                    if first.profile.is_none() && self.page == 0 {
                        check_desktop_colors(&image);
                    }
                    screenshot(&self.dir, name, &image);
                    self.frames = 0;
                    self.page += 1;
                    self.step = Step::Capture;
                    if first.profile.is_none() && self.page == 1 {
                        self.page = 10;
                    }
                    match self.page {
                        1 => {
                            crate::style::style(ctx, crate::Theme::Paper);
                            input(first, "cd logs\r");
                            self.step = Step::Light;
                        }
                        2 => {
                            crate::style::style(ctx, crate::Theme::Midnight);
                            first.toggle_follow(true);
                            app.toggle_split(ctx);
                        }
                        3 => app.run(crate::actions::CommandId::New, ctx),
                        4 => app.run(crate::actions::CommandId::Settings, ctx),
                        5 => {
                            // Match the disposable server key already pinned by the fixture.
                            let addr = &first.profile.as_ref().unwrap().address;
                            app.work
                                .trust
                                .insert(addr.endpoint(), first.key.clone().unwrap());
                            app.run(crate::actions::CommandId::Backups, ctx);
                        }
                        6 => app.run(crate::actions::CommandId::Commands, ctx),
                        7 => {
                            let port = first.profile.as_ref().unwrap().address.port;
                            let cmd = first.tunnels.smoke_start(port);
                            first.send(cmd);
                            self.step = Step::Listening;
                            app.run(crate::actions::CommandId::Tunnels, ctx);
                        }
                        8 => app.preview_layout(),
                        9 => {
                            app.work.hosts.clear();
                            app.recovery = Default::default();
                            app.dialog = None;
                            let addr = &second.profile.as_ref().unwrap().address;
                            app.work
                                .trust
                                .insert(addr.endpoint(), second.key.clone().unwrap());
                            self.step = Step::ReadyCopy;
                        }
                        10 if first.profile.is_none() => {
                            app.run(crate::actions::CommandId::Changelog, ctx)
                        }
                        _ if first.profile.is_some() => {
                            let Some(crate::Dialog::Relay(review)) = app.dialog.take() else {
                                panic!("Expected server copy review")
                            };
                            review.submit(app).expect("Copy approval");
                            self.step = Step::Copying;
                        }
                        _ => {
                            self.step = Step::Done;
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn check_reconnect(&mut self, app: &mut App, ctx: &Context) {
        ctx.request_repaint_after(Duration::from_millis(30));
        assert!(
            app.tabs[0].state == State::Live,
            "Other connection unexpectedly lost"
        );
        match self.step {
            Step::Disconnect if app.tabs[1].state == State::Closed => {
                app.reconnect(1, ctx);
                let Some(crate::Dialog::Editor(mut e)) = app.dialog.take() else {
                    panic!("Reconnect should ask again for an unsaved password")
                };
                e.pass = crate::Secret::new(env::var("HOPTERM_TEST_PASSWORD").unwrap());
                assert!(!e.save);
                app.connect(&mut e).expect("Reconnect request");
                self.step = Step::Reconnecting;
            }
            Step::Reconnecting if folder(&app.tabs[1], "/srv/app") => {
                assert_eq!(app.tabs.len(), 3);
                assert_eq!(app.active, 1);
                assert_eq!(app.split, Some(0));
                assert_eq!(app.tabs[1].files.jobs.len(), 1);
                assert!(app.tabs[1].id > 3);
                self.step = Step::Done;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            _ => {}
        }
    }
}

pub(super) fn fixture(id: u64) -> Tab {
    let fingerprint =
        env::var("HOPTERM_TEST_FINGERPRINT").expect("Missing SSH fixture fingerprint");
    decode(&fingerprint).expect("Invalid SSH fixture fingerprint");
    let port = env::var("HOPTERM_TEST_PORT")
        .expect("Missing SSH fixture port")
        .parse::<u16>()
        .expect("Invalid SSH fixture port");
    let password = env::var("HOPTERM_TEST_PASSWORD").expect("Missing SSH fixture password");
    assert!(
        port > 0 && password.len() >= 24,
        "Invalid loopback fixture settings"
    );
    let profile = Profile {
        address: Address {
            name: if id == 1 { "atlas-01" } else { "relay-dev" }.into(),
            host: "127.0.0.1".into(),
            port,
            user: "mira".into(),
            method: Method::Password,
            monitor: true,
            bash: true,
            ..Default::default()
        },
        ..Default::default()
    };
    Tab::ssh(
        id,
        profile,
        Some(fingerprint),
        Auth::Password(password),
        None,
        None,
    )
}

fn input(tab: &mut Tab, command: &str) {
    tab.handle(TerminalEvent::Input(command.as_bytes().to_vec()));
}

fn prompt(tab: &Tab) -> bool {
    tab.state == State::Live && !tab.terminal.visible_text().trim().is_empty()
}

fn folder(tab: &Tab, path: &str) -> bool {
    tab.files.path == path && tab.files.listing.is_none()
}

fn measured(tab: &Tab) -> bool {
    tab.samples.iter().any(|m| {
        m.cpu == Some(25.)
            && m.disk == Some(40)
            && m.used_kib == Some(3_145_728)
            && m.total_kib == Some(8_388_608)
            && m.rx == Some(1024.)
            && m.tx == Some(256.)
    })
}

/// Exercise the native clear and the three large fills on the actual
/// swapchain. A PNG header alone does not catch missing or swapped colors.
#[cfg(windows)]
fn check_desktop_colors(image: &egui::ColorImage) {
    // One assertion per color, so the reported source line alone says which
    // fill is missing when CI cannot publish the panic message.
    let found = |[r, g, b]: [u8; 3]| {
        image
            .pixels
            .iter()
            .filter(|c| c.r().abs_diff(r) <= 2 && c.g().abs_diff(g) <= 2 && c.b().abs_diff(b) <= 2)
            .take(1024)
            .count()
            == 1024
    };
    if !found([12, 17, 26]) {
        // CI reports only the panic location. Name the color that most often
        // replaced the terminal background by the line that panics.
        let mut counts = std::collections::HashMap::new();
        for c in &image.pixels {
            *counts.entry([c.r(), c.g(), c.b()]).or_insert(0usize) += 1;
        }
        let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 2);
        let top = counts
            .into_iter()
            .filter(|(c, _)| !near(*c, [25, 31, 41]) && !near(*c, [16, 21, 29]))
            .max_by_key(|(_, n)| *n)
            .map(|(c, _)| c)
            .unwrap_or_default();
        if near(top, [1, 36, 86]) {
            panic!("Terminal shows the Windows PowerShell console blue");
        } else if near(top, [32, 38, 50]) {
            panic!("Terminal shows palette color 0");
        } else if near(top, [0, 0, 0]) || near(top, [12, 12, 12]) {
            panic!("Terminal shows black");
        } else if top.iter().all(|&v| v > 200) {
            panic!("Terminal shows a light background");
        }
        panic!("Missing terminal background 12, 17, 26; most common {top:?}");
    }
    assert!(found([25, 31, 41]), "Missing panel fill 25, 31, 41");
    assert!(found([16, 21, 29]), "Missing window background 16, 21, 29");
}

fn screenshot(dir: &Path, name: &str, image: &egui::ColorImage) {
    assert!(
        image.pixels.windows(2).any(|p| p[0] != p[1]),
        "Blank desktop screenshot"
    );
    let rgba: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    let file = fs::File::create_new(dir.join(name)).expect("Create smoke screenshot");
    PngEncoder::new(file)
        .write_image(
            &rgba,
            image.width() as u32,
            image.height() as u32,
            ExtendedColorType::Rgba8,
        )
        .expect("Write smoke screenshot");
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, PointerButton, RawInput, ViewportEvent, ViewportId, pos2};

    #[test]
    fn smoke_input_keeps_window_events_and_discards_unrelated_desktop_input() {
        let mut input = RawInput {
            modifiers: Modifiers::CTRL,
            events: vec![
                Event::WindowFocused(true),
                Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::CTRL,
                },
                Event::PointerButton {
                    pos: pos2(800., 200.),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::Paste("test".into()),
                Event::Text("test".into()),
                Event::Screenshot {
                    viewport_id: ViewportId::ROOT,
                    user_data: Default::default(),
                    image: std::sync::Arc::new(egui::ColorImage::filled(
                        [1, 1],
                        egui::Color32::BLACK,
                    )),
                },
            ],
            hovered_files: vec![Default::default()],
            dropped_files: vec![Default::default()],
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        isolate_input(&mut input);
        assert!(input.viewport().close_requested());
        assert!(matches!(
            input.events.as_slice(),
            [Event::WindowFocused(true), Event::Screenshot { .. }]
        ));
        assert!(input.modifiers.is_none());
        assert!(input.hovered_files.is_empty() && input.dropped_files.is_empty());
    }
}
