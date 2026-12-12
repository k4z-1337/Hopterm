//! Drive the real egui frame without opening a native window or an OS clipboard.
use super::*;
use egui::{Event as Input, Key, Modifiers, PointerButton, RawInput, Rect, pos2, vec2};

struct Harness {
    ctx: Context,
    app: App,
    dir: tempfile::TempDir,
    clock: f64,
    dimensions: [f32; 2],
}
impl Harness {
    fn new() -> Self {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::open(&ctx, Some(dir.path().to_owned()));
        assert!(app.fatal.is_none());
        for id in 1..=2 {
            let mut t = Tab::empty(id, format!("test-{id}"));
            t.state = State::Live;
            let mut p = Profile::default();
            p.address.host = "test.invalid".into();
            p.address.user = "test".into();
            p.address.name = t.name.clone();
            t.profile = Some(p);
            app.add(t);
        }
        app.select(0);
        let mut h = Self {
            ctx,
            app,
            dir,
            clock: 0.,
            dimensions: [1280., 784.],
        };
        h.draw(vec![]);
        h.draw(vec![]);
        h
    }
    fn draw(&mut self, events: Vec<Input>) {
        self.clock += 0.1;
        let frame = eframe::Frame::_new_kittest();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                pos2(0., 0.),
                vec2(self.dimensions[0], self.dimensions[1]),
            )),
            time: Some(self.clock),
            events,
            focused: true,
            ..Default::default()
        };
        let output = self.ctx.run(input, |ctx| {
            self.app.window(ctx, &frame);
            self.app.dialogs(ctx);
        });
        assert!(!output.shapes.is_empty());
    }
    fn click(&mut self, x: f32, y: f32) {
        let pos = pos2(x, y);
        self.draw(vec![Input::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.draw(vec![Input::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.draw(vec![]);
    }
    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.draw(vec![Input::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
        self.draw(vec![]);
    }
}
#[test]
fn tabs_panes_and_pickers_route_focus() {
    let mut h = Harness::new();
    assert!(h.app.tabs[0].terminal.has_focus());
    h.click(560., 90.);
    assert_eq!(h.app.active, 1);
    h.click(1255., 87.);
    assert_eq!(h.app.split, Some(0));
    h.click(400., 240.);
    assert_eq!(h.app.active, 0);
    assert_eq!(h.app.split, Some(1));
    assert!(h.app.tabs[0].terminal.has_focus());
    assert!(!h.app.tabs[1].terminal.has_focus());
    h.click(1100., 48.);
    assert!(matches!(h.app.dialog, Some(Dialog::Picker(_))));
    assert!(h.app.tabs.iter().all(|t| !t.terminal.has_focus()));
    h.key(Key::Escape, Modifiers::NONE);
    assert!(h.app.dialog.is_none());
    h.click(611., 300.);
    h.key(Key::K, Modifiers::COMMAND);
    assert!(matches!(h.app.dialog, Some(Dialog::Picker(_))));
    h.key(Key::Escape, Modifiers::NONE);
    h.click(1257., 87.);
    assert!(h.app.split.is_none());
    h.key(Key::N, Modifiers::COMMAND | Modifiers::SHIFT);
    assert!(matches!(h.app.dialog, Some(Dialog::Editor(_))));
}
#[test]
fn menu_theme_sidebar_and_bottom_controls_are_live() {
    let mut h = Harness::new();
    h.click(1235., 49.);
    assert!(h.app.work.settings.theme == Theme::Paper);
    let bytes = std::fs::read(h.dir.path().join("workspace.json")).unwrap();
    let saved: Workspace = serde_json::from_slice(&bytes).unwrap();
    assert!(saved.settings.theme == Theme::Paper);
    h.click(93., 125.);
    assert!(!h.app.files);
    h.click(222., 125.);
    assert!(h.app.files);
    h.click(285., 87.);
    assert!(!h.app.sidebar);
    h.click(20., 88.);
    assert!(h.app.sidebar);
    h.click(79., 757.);
    assert!(matches!(h.app.dialog, Some(Dialog::Settings)));
    h.key(Key::Escape, Modifiers::NONE);
    assert!(h.app.dialog.is_none());
    h.click(85., 728.);
    assert!(matches!(h.app.dialog, Some(Dialog::Backup(_))));
}
#[test]
fn session_menu_opens_ssh_and_minimum_size_layout_paints() {
    let mut h = Harness::new();
    h.click(39., 51.);
    assert!(egui::Popup::is_any_open(&h.ctx));
    h.click(89., 115.);
    assert!(matches!(h.app.dialog, Some(Dialog::Editor(_))));
    h.dimensions = [860., 560.];
    h.draw(vec![]);
    h.key(Key::Escape, Modifiers::NONE);
    h.app.toggle_split(&h.ctx);
    h.draw(vec![]);
    assert!(h.app.tabs[0].terminal.has_focus());
}
