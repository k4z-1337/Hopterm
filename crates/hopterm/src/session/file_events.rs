//! Exercise Files and the terminal without starting a shell, SSH or a native picker.
use super::{Direction, Entry, Event, Listing, Profile, State, Tab, TerminalEvent};
use crate::{chrome, files, model::Theme, style};
use egui::{
    CentralPanel, Context, DroppedFile, Event as Input, Frame, Key, Modifiers, PointerButton,
    Popup, RawInput, Rect, pos2, vec2,
};

struct Harness {
    ctx: Context,
    tab: Tab,
    files_focus: bool,
    terminal_bytes: Vec<u8>,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        let ctx = Context::default();
        style::install_fonts(&ctx);
        style::style(&ctx, Theme::Midnight);
        let mut tab = Tab::empty(1, "atlas".into());
        let mut profile = Profile::default();
        profile.address.host = "atlas.example".into();
        profile.address.user = "mira".into();
        tab.profile = Some(profile);
        tab.key = Some(format!("SHA256:{}", "A".repeat(43)));
        tab.state = State::Live;
        tab.terminal.request_focus();
        let mut ui = Self {
            ctx,
            tab,
            files_focus: false,
            terminal_bytes: vec![],
            time: 0.,
        };
        ui.directory(Listing::Home, "/srv/app");
        ui.run(RawInput::default()); // establish hit areas
        ui
    }

    fn directory(&mut self, listing: Listing, path: &str) {
        self.tab.files.listing = Some(listing);
        self.tab.event(Event::Directory {
            path: path.into(),
            entries: ["logs", "a.txt", "b.txt", "c.txt"]
                .into_iter()
                .map(|name| Entry {
                    name: name.into(),
                    is_dir: name == "logs",
                    is_link: false,
                    size: 0,
                    modified: None,
                })
                .collect(),
        });
    }

    fn run(&mut self, mut input: RawInput) -> Option<files::Request> {
        // Space clicks so egui won't turn a second click into a native file dialog.
        self.time += 0.3;
        input.time = Some(self.time);
        input.screen_rect = Some(Rect::from_min_size(pos2(0., 0.), vec2(1280., 784.)));
        let mut request = None;
        self.terminal_bytes.clear();
        let _ = self.ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                let files = Rect::from_min_size(pos2(11., 151.), vec2(284., 557.));
                let pane = Rect::from_min_size(pos2(333., 129.), vec2(680., 360.));
                let mut list = chrome::child(ui, "files", files);
                let frame = eframe::Frame::_new_kittest();
                if let Some(action) =
                    files::panel(&mut list, &mut self.tab, &frame, &mut self.files_focus)
                {
                    request = Some(action);
                }
                let mut terminal = chrome::child(ui, "terminal", pane);
                if self.files_focus {
                    terminal.disable();
                }
                for event in self.tab.terminal.show(&mut terminal) {
                    if let TerminalEvent::Input(bytes) = event {
                        self.terminal_bytes.extend(bytes);
                    }
                }
            });
        });
        request
    }

    fn click(&mut self, y: f32, modifiers: Modifiers) {
        let pos = pos2(64., y);
        for pressed in [true, false] {
            let button = Input::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            };
            let input = RawInput {
                events: vec![Input::PointerMoved(pos), button],
                modifiers,
                ..Default::default()
            };
            assert!(self.run(input).is_none());
        }
    }

    fn ctrl_a(&mut self) {
        let modifiers = Modifiers::CTRL | Modifiers::COMMAND;
        let key = |pressed| Input::Key {
            key: Key::A,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        assert!(
            self.run(RawInput {
                events: vec![key(true), key(false)],
                modifiers,
                ..Default::default()
            })
            .is_none()
        );
    }

    fn drop_over_folder(&mut self) -> files::Review {
        let path = if cfg!(windows) {
            r"C:\local\report.txt"
        } else {
            "/local/report.txt"
        };
        let input = RawInput {
            events: vec![Input::PointerMoved(pos2(64., 341.))],
            dropped_files: vec![DroppedFile {
                path: Some(path.into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let Some(files::Request::Upload(review)) = self.run(input) else {
            panic!("expected an upload review")
        };
        assert_eq!(review.pending.destination().directory, "/srv/app/logs");
        assert!(self.tab.files.jobs.is_empty());
        review
    }
}

#[test]
fn file_shortcuts_follow_keyboard_focus() {
    let mut ui = Harness::new();
    ui.ctrl_a();
    assert_eq!(ui.terminal_bytes, [1]);
    assert!(ui.tab.files.selection.is_empty());
    ui.click(341., Modifiers::NONE);
    assert!(ui.files_focus);
    ui.click(407., Modifiers::COMMAND);
    assert_eq!(ui.tab.files.selection.len(), 2);
    ui.click(341., Modifiers::SHIFT);
    assert_eq!(ui.tab.files.selection.len(), 3);
    ui.ctrl_a();
    assert_eq!(ui.tab.files.selection.len(), 4);
    assert!(ui.terminal_bytes.is_empty());
    ui.click(306., Modifiers::NONE);
    assert!(Popup::is_any_open(&ui.ctx));
}

#[test]
fn pinned_view_ignores_a_late_follow_reply_until_reenabled() {
    let mut ui = Harness::new();
    assert!(ui.tab.files.following());
    ui.click(234., Modifiers::NONE);
    assert!(!ui.tab.files.following());
    ui.directory(Listing::Follow, "/srv/next");
    assert_eq!(ui.tab.files.path, "/srv/app");
    ui.click(234., Modifiers::NONE);
    assert!(ui.tab.files.following());
    ui.directory(Listing::Follow, "/srv/next");
    assert_eq!(ui.tab.files.path, "/srv/next");
}

#[test]
fn drop_requires_review_then_targets_the_hovered_folder() {
    let mut ui = Harness::new();
    ui.drop_over_folder().submit(&mut ui.tab).unwrap();
    let [job] = ui.tab.files.jobs.as_slice() else {
        panic!("expected one transfer")
    };
    assert!(job.direction == Direction::Upload);
    assert_eq!(job.remote, "/srv/app/logs/report.txt");
}

#[test]
fn a_folder_change_invalidates_review_even_after_returning() {
    let mut ui = Harness::new();
    let review = ui.drop_over_folder();
    ui.directory(Listing::Follow, "/srv/other");
    ui.directory(Listing::Follow, "/srv/app");
    assert!(review.submit(&mut ui.tab).is_err());
    assert!(ui.tab.files.jobs.is_empty());
}
