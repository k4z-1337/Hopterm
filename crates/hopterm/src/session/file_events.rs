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
        assert!(
            self.key(Key::A, Modifiers::CTRL | Modifiers::COMMAND)
                .is_none()
        );
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> Option<files::Request> {
        let key = |pressed| Input::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.run(RawInput {
            events: vec![key(true), key(false)],
            modifiers,
            ..Default::default()
        })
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
fn upload_save_warning_survives_throttling_until_progress_is_persisted() {
    use crate::uploads::Journal;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    let mut tab = Harness::new().tab;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("report");
    fs::write(&source, b"data").unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    tab.journal = Some(journal.clone());
    tab.recover_uploads = true;
    let id = tab.transfer(Direction::Upload, source, "/srv/app/report".into());
    let progress = |bytes| Event::Transfer {
        id,
        bytes,
        done: false,
        error: None,
    };

    // Force a real replacement failure, then restore the previous receipt.
    let db = dir.path().join("pending-uploads.json");
    let saved = dir.path().join("previous");
    fs::rename(&db, &saved).unwrap();
    fs::create_dir(&db).unwrap();
    tab.event(progress(1));
    let warning = tab.files.jobs[0].recovery_warning.unwrap();
    fs::remove_dir(&db).unwrap();
    fs::rename(saved, db).unwrap();

    journal.set_last_write_for_test(Instant::now());
    tab.event(progress(2));
    assert_eq!(tab.files.jobs[0].recovery_warning, Some(warning));
    assert_eq!(Journal::open(dir.path()).unwrap().all()[0].bytes, 0);

    journal.set_last_write_for_test(Instant::now() - Duration::from_secs(4));
    tab.event(progress(3));
    assert!(!tab.files.jobs[0].done);
    assert!(tab.files.jobs[0].recovery_warning.is_none());
    assert_eq!(Journal::open(dir.path()).unwrap().all()[0].bytes, 3);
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
fn drop_targets_the_hovered_folder() {
    let mut ui = Harness::new();
    ui.drop_over_folder()
        .submit(&mut ui.tab, false, &Default::default())
        .unwrap();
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
    assert!(
        review
            .submit(&mut ui.tab, false, &Default::default())
            .is_err()
    );
    assert!(ui.tab.files.jobs.is_empty());
}

#[test]
fn folder_replaced_with_link_during_review_is_rejected() {
    let mut ui = Harness::new();
    let review = ui.drop_over_folder();
    let mut entries = ui.tab.files.entries.clone();
    entries[0].is_link = true;
    ui.tab.files.listing = Some(Listing::Refresh);
    ui.tab.event(Event::Directory {
        path: "/srv/app".into(),
        entries,
    });
    assert!(
        review
            .submit(&mut ui.tab, false, &Default::default())
            .is_err()
    );
    assert!(ui.tab.files.jobs.is_empty());
}

#[test]
fn navigation_skips_links_and_extends_visible_ranges_without_typing_in_the_shell() {
    let mut ui = Harness::new();
    ui.tab.files.entries[1].is_link = true;
    ui.click(341., Modifiers::NONE);
    ui.key(Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(
        ui.tab.files.selection,
        ["logs", "b.txt"].map(str::to_owned).into()
    );
    assert!(ui.terminal_bytes.is_empty());
    ui.key(Key::End, Modifiers::NONE);
    assert_eq!(ui.tab.files.selected.as_deref(), Some("c.txt"));
    let Some(files::Request::Manage(Some(name))) = ui.key(Key::F2, Modifiers::NONE) else {
        panic!("expected rename")
    };
    assert_eq!(name, "c.txt");
    let Some(files::Request::Relay(names)) = ui.key(Key::S, Modifiers::COMMAND | Modifiers::SHIFT)
    else {
        panic!("expected server copy")
    };
    assert_eq!(names, ["c.txt"]);
    ui.key(Key::Home, Modifiers::NONE);
    assert_eq!(ui.tab.files.selected.as_deref(), Some("logs"));
    ui.key(Key::Escape, Modifiers::NONE);
    assert!(ui.tab.files.selection.is_empty());
    assert!(matches!(
        ui.key(Key::N, Modifiers::COMMAND),
        Some(files::Request::Manage(None))
    ));
    assert!(ui.terminal_bytes.is_empty());
}

#[test]
fn file_tools_require_a_review_and_keep_keys_out_of_the_terminal() {
    let mut ui = Harness::new();
    ui.click(341., Modifiers::NONE);
    ui.key(Key::End, Modifiers::NONE);
    for (key, modifiers, kind) in [
        (Key::F4, Modifiers::NONE, files::Kind::Edit),
        (Key::Enter, Modifiers::ALT, files::Kind::Permissions),
        (Key::Delete, Modifiers::NONE, files::Kind::Delete),
    ] {
        assert!(
            matches!(ui.key(key, modifiers), Some(files::Request::Tool(k, Some(name))) if k == kind && name == "c.txt")
        );
    }
    assert!(matches!(
        ui.key(Key::F4, Modifiers::SHIFT),
        Some(files::Request::Tool(files::Kind::Create, None))
    ));
    ui.key(Key::L, Modifiers::COMMAND);
    assert!(ui.key(Key::Delete, Modifiers::NONE).is_none());
    assert!(ui.terminal_bytes.is_empty() && ui.tab.files.jobs.is_empty());
}

#[test]
fn keyboard_path_and_filter_edits_do_not_select_files_or_leak_input() {
    let mut ui = Harness::new();
    ui.click(341., Modifiers::NONE);
    ui.key(Key::L, Modifiers::COMMAND);
    ui.run(RawInput {
        events: vec![Input::Text("/unconfirmed".into())],
        ..Default::default()
    });
    assert_eq!(ui.tab.files.edit, "/unconfirmed");
    assert!(ui.terminal_bytes.is_empty());
    ui.ctrl_a();
    assert_eq!(ui.tab.files.selection.len(), 1);
    ui.key(Key::Escape, Modifiers::NONE);
    assert_eq!(ui.tab.files.edit, "/srv/app");
    ui.key(Key::F, Modifiers::COMMAND);
    ui.run(RawInput {
        events: vec![Input::Text(".txt".into())],
        ..Default::default()
    });
    assert_eq!(ui.tab.files.search, ".txt");
    ui.key(Key::Enter, Modifiers::NONE);
    ui.ctrl_a();
    assert_eq!(ui.tab.files.selection.len(), 3);
    assert!(!ui.tab.files.selection.contains("logs"));
    ui.key(Key::Escape, Modifiers::NONE);
    assert!(ui.tab.files.search.is_empty());
    assert!(!ui.tab.files.options);
}

#[test]
fn end_key_reveals_the_last_virtualized_row_for_clicking() {
    let mut ui = Harness::new();
    let entry = ui.tab.files.entries[1].clone();
    ui.tab.files.entries = (0..100)
        .map(|i| Entry {
            name: format!("row-{i}"),
            ..entry.clone()
        })
        .collect();
    ui.click(341., Modifiers::NONE);
    ui.key(Key::End, Modifiers::NONE);
    assert_eq!(ui.tab.files.selected.as_deref(), Some("row-99"));
    ui.run(RawInput::default());
    ui.click(625., Modifiers::NONE);
    assert_eq!(ui.tab.files.selected.as_deref(), Some("row-99"));
    ui.key(Key::PageUp, Modifiers::NONE);
    assert_eq!(ui.tab.files.selected.as_deref(), Some("row-90"));
    ui.key(Key::PageDown, Modifiers::NONE);
    assert_eq!(ui.tab.files.selected.as_deref(), Some("row-99"));
}

#[test]
fn only_checkpoint_events_change_a_saved_download_offset() {
    use crate::uploads::Journal;
    use std::fs;
    let mut tab = Harness::new().tab;
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    tab.journal = Some(journal.clone());
    tab.recover_downloads = true;
    let e = &mut tab.files.entries[1];
    e.size = 100;
    e.modified = Some(7);
    let dst = dir.path().join("a.txt");
    let name = "/srv/app/a.txt";
    let id = tab.transfer(Direction::Download, dst.clone(), name.into());
    let token = tab.files.jobs[0].token.unwrap();
    let saved = || Journal::open(dir.path()).unwrap().all().pop().unwrap();
    tab.event(Event::DownloadCheckpoint {
        id,
        bytes: 16,
        digest: [1; 32],
    });
    tab.event(Event::Transfer {
        id,
        bytes: 48,
        done: false,
        error: None,
    });
    tab.checkpoint();
    let receipt = saved();
    assert_eq!(receipt.bytes, 16);
    assert_eq!(receipt.download_sha256, Some([1; 32]));
    assert_eq!(tab.files.jobs[0].bytes, 48);
    assert!(journal.download_checkpoint(token, 101, [2; 32]).is_err());
    assert_eq!(saved(), receipt);
    // A failed write cannot mix a partial hash with a newer byte offset.
    let path = dir.path().join("pending-uploads.json");
    let backup = dir.path().join("prior");
    fs::rename(&path, &backup).unwrap();
    fs::create_dir(&path).unwrap();
    tab.event(Event::DownloadCheckpoint {
        id,
        bytes: 64,
        digest: [2; 32],
    });
    assert!(tab.files.jobs[0].recovery_warning.is_some());
    assert_eq!(journal.all(), vec![receipt.clone()]);
    fs::remove_dir(&path).unwrap();
    fs::rename(&backup, &path).unwrap();
    tab.event(Event::DownloadCheckpoint {
        id,
        bytes: 80,
        digest: [3; 32],
    });
    assert!(tab.files.jobs[0].recovery_warning.is_none());
    tab.event(Event::Transfer {
        id,
        bytes: 89,
        done: true,
        error: Some("Stopped".into()),
    });
    assert_eq!(saved().bytes, 80);
    assert_eq!(saved().download_sha256, Some([3; 32]));
    tab.transfer(Direction::Download, dst, name.into());
    assert!(tab.files.jobs[1].done && tab.files.jobs[1].error.is_some());
    tab.resume(saved(), false);
    let id = tab.files.jobs[2].id;
    tab.event(Event::Transfer {
        id,
        bytes: 81,
        done: true,
        error: Some(hopterm_ssh::DOWNLOAD_REMOVED.into()),
    });
    assert!(Journal::open(dir.path()).unwrap().all().is_empty());
}

#[test]
fn untracked_downloads_do_not_create_receipts_for_temporary_or_unverifiable_files() {
    use crate::uploads::Journal;
    let mut tab = Harness::new().tab;
    let dir = tempfile::tempdir().unwrap();
    tab.journal = Some(Journal::open(dir.path()).unwrap());
    tab.recover_downloads = true;
    tab.files.entries[0].modified = Some(1); // Directory.
    tab.files.entries[1].modified = Some(1);
    tab.files.entries[2].modified = Some(1);
    tab.files.entries[2].is_link = true;
    for (name, direction) in [
        ("logs", Direction::Download),
        ("a.txt", Direction::Stage),
        ("b.txt", Direction::Download),
        ("c.txt", Direction::Download),
    ] {
        tab.transfer(direction, dir.path().join(name), tab.files.child(name));
    }
    assert!(
        tab.files
            .jobs
            .iter()
            .all(|job| !job.done && job.token.is_none())
    );
    assert!(!dir.path().join("pending-uploads.json").exists());
}

#[test]
fn redrop_resumes_an_unchanged_upload_and_an_existing_name_asks_instead_of_lingering() {
    use crate::uploads::Journal;
    use std::fs;
    let mut tab = Harness::new().tab;
    tab.pinned_at_connect = true;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("report");
    fs::write(&source, b"data").unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    tab.journal = Some(journal.clone());
    tab.recover_uploads = true;
    let remote = "/srv/app/report";
    let first = tab.upload(source.clone(), remote.into(), false, &Default::default());
    tab.event(Event::Transfer {
        id: first,
        bytes: 2,
        done: true,
        error: Some("Connection lost".into()),
    });
    let token = journal.all()[0].token;

    // Dropping the same unchanged file again continues the interrupted upload.
    let idle = [token].into_iter().collect();
    let again = tab.upload(source.clone(), remote.into(), false, &idle);
    let job = tab.files.jobs.iter().find(|j| j.id == again).unwrap();
    assert!(job.checking_partial && !job.done && job.token == Some(token));

    // An existing name is queued for Replace or Skip and leaves no record.
    tab.event(Event::Transfer {
        id: again,
        bytes: 0,
        done: true,
        error: Some(hopterm_ssh::FILE_EXISTS.into()),
    });
    assert_eq!(tab.files.conflicts, [again]);
    assert!(journal.all().is_empty());

    // A changed source never resumes a stale record; it starts over.
    let stale = tab.upload(source.clone(), remote.into(), false, &Default::default());
    tab.event(Event::Transfer {
        id: stale,
        bytes: 2,
        done: true,
        error: Some("Connection lost".into()),
    });
    let old = journal.all()[0].token;
    fs::write(&source, b"changed data").unwrap();
    let fresh = tab.upload(source, remote.into(), false, &[old].into_iter().collect());
    let job = tab.files.jobs.iter().find(|j| j.id == fresh).unwrap();
    assert!(!job.checking_partial && !job.done && job.token.is_some_and(|t| t != old));
    assert_eq!(journal.all().len(), 1);
}
