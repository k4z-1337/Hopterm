use super::*;
use crate::model::{Credential, Method};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use tempfile::TempDir;

fn setup() -> (TempDir, Context, App) {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::open(&ctx, Some(dir.path().to_owned()));
    app.add(Tab::empty(1, "Local".into()));
    for (name, group) in [("beta", "Build"), ("alpha", "Build"), ("other", "build")] {
        let mut p = Profile::default();
        p.address.name = name.into();
        p.address.group = group.into();
        p.address.host = format!("{name}.invalid");
        p.address.user = "test".into();
        // No saved or supplied login. This fails before a connection can start.
        p.address.method = Method::Password;
        app.work.hosts.push(p);
    }
    (dir, ctx, app)
}

#[test]
fn move_rolls_back_and_preserves_credentials_and_group_case() {
    let (dir, ctx, mut app) = setup();
    let original = app.work.hosts[1].id;
    let login = Uuid::new_v4();
    app.work.hosts[1].credential = Some(Credential {
        id: login,
        fingerprint: format!("SHA256:{}", "A".repeat(43)),
        sealed: None,
    });
    let mut review = Review::new(&app, "Build".into(), "alpha", Task::Move);
    assert_eq!(review.rows.len(), 2);
    assert_eq!(review.rows[0].id, original);
    assert!(review.rows[0].checked && !review.rows[1].checked);
    review.destination = Some("bad\u{202e}".into());
    assert!(review.apply(&mut app).is_err());
    review.destination = Some(" New ".into());
    let workspace = dir.path().join("workspace.json");
    std::fs::create_dir(&workspace).unwrap();
    assert!(review.apply(&mut app).is_err());
    assert_eq!(app.work.hosts[1].address.group, "Build");
    std::fs::remove_dir(&workspace).unwrap();
    review.apply(&mut app).unwrap();
    assert_eq!(app.store.as_ref().unwrap().generation(), 1);
    drop(app);
    let app = App::open(&ctx, Some(dir.path().to_owned()));
    assert_eq!(app.work.hosts[0].address.group, "Build");
    assert_eq!(app.work.hosts[1].address.group, "New");
    assert_eq!(app.work.hosts[2].address.group, "build");
    assert_eq!(app.work.hosts[1].id, original);
    assert_eq!(app.work.hosts[1].credential.as_ref().unwrap().id, login);
}

#[test]
fn stale_or_oversized_group_never_starts_a_partial_launch() {
    let (_dir, _ctx, mut app) = setup();
    let group = Review::new(&app, "Build".into(), "", Task::Open);
    app.work.hosts[1].address.host = "changed.invalid".into();
    assert_eq!(group.apply(&mut app), Err(CHANGED));
    assert_eq!(app.tabs.len(), 1);
    for i in 0..TAB_LIMIT {
        let mut p = app.work.hosts[1].clone();
        p.id = Uuid::new_v4();
        p.address.name = format!("extra {i}");
        app.work.hosts.push(p);
    }
    let group = Review::new(&app, "Build".into(), "", Task::Open);
    assert!(group.apply(&mut app).is_err());
    assert_eq!(app.tabs.len(), 1);
}

fn draw(app: &mut App, ctx: &Context, events: Vec<Event>) -> Vec<(String, Rect)> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 650.))),
        events,
        focused: true,
        ..Default::default()
    };
    ctx.run(input, |ctx| {
        app.window(ctx, &eframe::Frame::_new_kittest());
        app.dialogs(ctx);
    })
    .shapes
    .into_iter()
    .filter_map(|s| {
        let egui::Shape::Text(t) = s.shape else {
            return None;
        };
        let rect = Rect::from_min_size(t.pos, t.galley.size());
        s.clip_rect
            .expand(1.)
            .contains_rect(rect)
            .then(|| (t.galley.text().to_owned(), rect))
    })
    .collect()
}

fn click(app: &mut App, ctx: &Context, label: &str, button: PointerButton) {
    for _ in 0..4 {
        draw(app, ctx, vec![]);
    }
    let visible = draw(app, ctx, vec![]);
    let pos = visible
        .iter()
        .rev()
        .find(|(l, _)| l == label)
        .unwrap_or_else(|| panic!("Control {label} not visible in {visible:?}"))
        .1
        .center();
    draw(app, ctx, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        draw(
            app,
            ctx,
            vec![Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

#[test]
fn group_context_menu_requires_confirmation_then_opens_only_checked_hosts() {
    let (_dir, ctx, mut app) = setup();
    click(&mut app, &ctx, "Build", PointerButton::Secondary);
    click(
        &mut app,
        &ctx,
        "Open group in tabs…",
        PointerButton::Primary,
    );
    assert!(matches!(app.dialog, Some(Dialog::Group(_))));
    assert_eq!(app.tabs.len(), 1);
    click(
        &mut app,
        &ctx,
        "beta   ·   test@beta.invalid:22",
        PointerButton::Primary,
    );
    click(&mut app, &ctx, "Open tabs", PointerButton::Primary);
    assert!(app.dialog.is_none());
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(
        app.tabs[1].profile.as_ref().unwrap().id,
        app.work.hosts[1].id
    );
    assert!(app.tabs[1].state == State::Closed);
    assert!(app.tabs[1].error.as_ref().unwrap().contains("Reconnect"));
    assert!(app.work.trust.is_empty());
    assert_eq!(app.store.as_ref().unwrap().generation(), 0);
}
