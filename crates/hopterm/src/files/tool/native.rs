//! Drive a real pinned loopback SSH tab and the egui modal without launching
//! a visible window, using the system clipboard or touching a user profile.
use super::super::{Kind, Tool};
use crate::{
    App, Dialog,
    model::Profile,
    session::{State, Tab},
};
use egui::{Context, Event, Key, Modifiers, RawInput};
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Fixture(Child);

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

fn frame(ctx: &Context, app: &mut App, events: Vec<Event>) {
    app.tabs[0].poll(ctx);
    assert!(app.tabs[0].state != State::Closed);
    let _ = ctx.run(
        RawInput {
            focused: true,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(860., 560.),
            )),
            events,
            ..Default::default()
        },
        |ctx| app.dialogs(ctx),
    );
}

fn pump(ctx: &Context, app: &mut App, ready: impl Fn(&App) -> bool) {
    let begin = Instant::now();
    while !ready(app) {
        assert!(
            begin.elapsed() < Duration::from_secs(12),
            "Timed out waiting for file tool"
        );
        frame(ctx, app, vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn open(ctx: &Context, app: &mut App) {
    let tool = Tool::open(app, 1, Kind::Edit, Some("config.toml".into())).unwrap();
    app.dialog = Some(Dialog::FileTool(Box::new(tool)));
    pump(
        ctx,
        app,
        |app| matches!(&app.dialog, Some(Dialog::FileTool(t)) if t.pending.is_none()),
    );
    frame(ctx, app, vec![]);
}

fn shortcut(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }
}

#[test]
#[ignore = "requires HOPTERM_TEST_PYTHON with AsyncSSH"]
fn editor_saves_through_the_modal_and_reopens_original_tab() {
    exercise_editor(false);
    exercise_editor(true);
}

fn exercise_editor(files_only: bool) {
    let password = uuid::Uuid::new_v4().to_string();
    let mut server = Fixture(
        Command::new(std::env::var_os("HOPTERM_TEST_PYTHON").unwrap())
            .args(["-u", "-W", "ignore"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-smoke.py"))
            .env("HOPTERM_TEST_PASSWORD", &password)
            .env("HOPTERM_TEST_SFTP_FAULT", "editor")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let info: serde_json::Value = serde_json::from_str(&line).unwrap();
    let key = info["fingerprint"].as_str().unwrap().to_owned();
    let mut profile = Profile::default();
    profile.address.host = "127.0.0.1".into();
    profile.address.port = u16::try_from(info["port"].as_u64().unwrap()).unwrap();
    profile.address.user = "mira".into();
    profile.address.monitor = false;
    profile.address.bash = false;
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::open(&ctx, Some(dir.path().to_path_buf()));
    app.work
        .trust
        .insert(profile.address.endpoint(), key.clone());
    let mut tab = Tab::ssh_via(
        1,
        profile,
        Some(key),
        hopterm_ssh::Auth::Password(password),
        None,
        None,
        (None, files_only),
    );
    tab.restore_folder = Some("/srv/app".into());
    app.add(tab);
    pump(&ctx, &mut app, |app| {
        app.tabs[0].files.path == "/srv/app" && app.tabs[0].files.listing.is_none()
    });
    assert_eq!(app.tabs[0].files_only, files_only);
    if files_only {
        assert!(!app.tabs[0].files.following());
    }
    open(&ctx, &mut app);
    let Some(Dialog::FileTool(tool)) = &app.dialog else {
        panic!("editor did not open")
    };
    assert_eq!(tool.editor.text.as_str(), "port = 8080\n");
    ctx.memory_mut(|m| m.request_focus(super::id("body")));
    frame(
        &ctx,
        &mut app,
        vec![
            shortcut(Key::A),
            Event::Paste("\r\n".repeat(super::MAX_TEXT_BYTES + 1)),
        ],
    );
    let Some(Dialog::FileTool(tool)) = &app.dialog else {
        unreachable!()
    };
    assert!(tool.editor.paste_rejected);
    assert_eq!(tool.editor.text.as_str(), "port = 8080\n");
    frame(
        &ctx,
        &mut app,
        vec![shortcut(Key::A), Event::Paste("port = 9090\r\n".into())],
    );
    let Some(Dialog::FileTool(tool)) = &app.dialog else {
        unreachable!()
    };
    assert!(tool.editor.dirty);
    assert_eq!(tool.editor.text.as_str(), "port = 9090\n");
    frame(&ctx, &mut app, vec![shortcut(Key::S)]);
    pump(&ctx, &mut app, |app| {
        app.dialog.is_none() && app.tabs[0].files.listing.is_none()
    });
    open(&ctx, &mut app);
    let Some(Dialog::FileTool(tool)) = &app.dialog else {
        unreachable!()
    };
    assert_eq!(tool.editor.text.as_str(), "port = 9090\n");
    assert!(!tool.editor.dirty);
}
