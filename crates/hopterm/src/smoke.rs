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
    Upload,
    Download,
    Capture,
    Readback,
    Done,
}

pub struct Smoke {
    dir: PathBuf,
    step: Step,
    started: Instant,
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
        Some(Self {
            dir,
            step,
            started: Instant::now(),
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
        assert_eq!((app.active, app.split), (0, Some(1)));
        let [first, second] = &mut app.tabs[..] else {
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
                    #[cfg(windows)]
                    let command = format!("Write-Output ('HOPTERM_' + (37 * {n}))\r");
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
            Step::CatchUp if folder(first, "/srv/app") && measured(first) && measured(second) => {
                assert!(first.files.following() && folder(second, "/srv/app/public"));
                assert!(first.files.entries.iter().any(|e| e.name == "server.log"));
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
                assert!(review().submit(second).is_err());
                review().submit(first).unwrap();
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
                self.step = Step::Capture;
            }
            Step::Capture => {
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
                    screenshot(&self.dir, &image);
                    self.step = Step::Done;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            _ => {}
        }
    }
}

fn fixture(id: u64) -> Tab {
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
            name: format!("Loopback {id}"),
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

fn screenshot(dir: &Path, image: &egui::ColorImage) {
    assert!(
        image.pixels.windows(2).any(|p| p[0] != p[1]),
        "Blank desktop screenshot"
    );
    let rgba: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    let file = fs::File::create_new(dir.join("desktop.png")).expect("Create smoke screenshot");
    PngEncoder::new(file)
        .write_image(
            &rgba,
            image.width() as u32,
            image.height() as u32,
            ExtendedColorType::Rgba8,
        )
        .expect("Write smoke screenshot");
}
