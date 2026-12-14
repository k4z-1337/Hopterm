//! Drive the real egui frame without opening a native window or an OS clipboard.
use super::*;
use egui::{Event as Input, Key, Modifiers, PointerButton, RawInput, Rect, pos2, vec2};

#[test]
fn plain_terminal_uses_the_frame_clear_instead_of_painting_over_it() {
    let mut h = Harness::new();
    h.app.tabs[0].profile = None;
    h.app.sidebar = false;
    let frame = eframe::Frame::_new_kittest();
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1280., 784.))),
        focused: true,
        ..Default::default()
    };
    for theme in [Theme::Midnight, Theme::Paper, Theme::Classic] {
        style::style(&h.ctx, theme);
        let graphics = h.ctx.run(input.clone(), |ctx| h.app.window(ctx, &frame));
        let clear = eframe::App::clear_color(&h.app, &h.ctx.style().visuals);
        let bg = appearance::Look::legacy(theme)
            .theme()
            .terminal
            .background_color();
        assert_eq!(clear, bg.to_normalized_gamma_f32());
        let center = pos2(640., 392.);
        for shape in graphics.shapes {
            if let egui::Shape::Rect(r) = shape.shape {
                assert!(
                    r.fill == egui::Color32::TRANSPARENT
                        || !r.rect.contains(center)
                        || !shape.clip_rect.contains(center),
                    "overdraw at {center:?}"
                );
            }
        }
    }
}

struct Harness {
    ctx: Context,
    app: App,
    dir: tempfile::TempDir,
    clock: f64,
    dimensions: [f32; 2],
    visible: Vec<(String, Rect)>,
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
            visible: Vec::new(),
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
        self.visible.clear();
        for shape in output.shapes {
            if let egui::Shape::Text(t) = shape.shape {
                let rect = Rect::from_min_size(t.pos, t.galley.size());
                if shape.clip_rect.expand(1.).contains_rect(rect) {
                    self.visible.push((t.galley.text().to_owned(), rect));
                }
            }
        }
    }

    fn button(&mut self, label: &str) -> Rect {
        // A modal can take a sizing pass before its child controls appear.
        for _ in 0..4 {
            self.draw(vec![]);
        }
        self.visible
            .iter()
            .rev()
            .find(|(l, _)| l == label)
            .unwrap_or_else(|| panic!("Missing or clipped control {label}"))
            .1
    }

    fn activate(&mut self, label: &str) {
        let pos = self.button(label).center();
        self.click(pos.x, pos.y);
    }
    fn click(&mut self, x: f32, y: f32) {
        self.click_by(x, y, PointerButton::Primary);
    }
    fn click_by(&mut self, x: f32, y: f32, button: PointerButton) {
        let pos = pos2(x, y);
        self.draw(vec![Input::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.draw(vec![Input::PointerButton {
                pos,
                button,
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
fn terminal_right_click_routes_to_the_clicked_split_pane() {
    let mut h = Harness::new();
    h.app.toggle_split(&h.ctx);
    h.draw(vec![]);
    h.app.tabs[0].terminal.feed(b"left output");
    h.app.tabs[1].terminal.feed(b"right output");
    assert_eq!(h.app.visible_tabs(), [0, 1]);
    assert_eq!(h.app.active, 0);

    // Start on the active pane. The menu must stay interactive across frames.
    h.click_by(420., 230., PointerButton::Secondary);
    assert!(h.app.tabs[0].terminal.context_menu_open(&h.ctx));
    for label in ["Copy", "Paste", "Copy screen", "Find…"] {
        h.button(label);
    }
    h.activate("Select all");
    assert!(!egui::Popup::is_any_open(&h.ctx));
    let left = h.app.tabs[0].terminal.selected_text().unwrap();
    assert_eq!(left.trim_end(), "left output");
    assert!(h.app.tabs[1].terminal.selected_text().is_none());

    // One right-click activates the other pane and opens its menu, even
    // though the terminal widget was disabled on the previous frame.
    h.click_by(990., 230., PointerButton::Secondary);
    assert_eq!(h.app.active, 1);
    assert_eq!(h.app.visible_tabs(), [0, 1]);
    assert!(h.app.tabs[1].terminal.context_menu_open(&h.ctx));
    assert!(!h.app.tabs[0].terminal.context_menu_open(&h.ctx));
    h.activate("Select all");
    let right = h.app.tabs[1].terminal.selected_text().unwrap();
    assert_eq!(right.trim_end(), "right output");
    assert_eq!(h.app.tabs[0].terminal.selected_text(), Some(left));

    h.click_by(990., 230., PointerButton::Secondary);
    h.activate("Paste");
    assert!(h.app.tabs[1].terminal.has_focus());
    assert!(!h.app.tabs[0].terminal.has_focus());
    // Simulate eframe's response to RequestPaste without touching the OS clipboard.
    h.draw(vec![Input::Paste("one\ntwo".into())]);
    h.button("Paste into terminal");
    h.activate("Cancel");
    assert_eq!(h.app.tabs[1].terminal.selected_text(), Some(right));
}

#[test]
fn terminal_menu_reclaims_focus_from_files_and_dismisses_with_escape() {
    let mut h = Harness::new();
    h.key(Key::F6, Modifiers::NONE);
    assert!(h.app.files_focus);
    h.click_by(420., 230., PointerButton::Secondary);
    assert!(!h.app.files_focus);
    assert!(h.app.tabs[0].terminal.context_menu_open(&h.ctx));
    h.key(Key::Escape, Modifiers::NONE);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert!(h.app.tabs[0].terminal.has_focus());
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
    assert!(matches!(h.app.dialog, Some(Dialog::Sync(_))));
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

#[test]
fn focus_and_reverse_tab_shortcuts_target_the_selected_pane() {
    let mut h = Harness::new();
    h.key(Key::F6, Modifiers::NONE);
    assert!(h.app.files && h.app.sidebar && h.app.files_focus);
    assert!(!h.app.tabs[0].terminal.has_focus());
    h.key(Key::F6, Modifiers::NONE);
    assert!(!h.app.files_focus && h.app.tabs[0].terminal.has_focus());
    h.app.add(Tab::empty(3, "third".into()));
    h.key(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT);
    assert_eq!(h.app.active, 1);
    h.key(Key::Tab, Modifiers::CTRL);
    assert_eq!(h.app.active, 2);
}

#[test]
fn failed_workspace_write_cannot_accept_a_new_host_or_switch_theme() {
    let mut h = Harness::new();
    // A directory in place of the file fails atomically even as administrator.
    std::fs::create_dir(h.dir.path().join("workspace.json")).unwrap();
    let hash = format!("SHA256:{}", "A".repeat(43));
    let t = &mut h.app.tabs[0];
    t.challenge = Some(("ssh-ed25519".into(), hash));
    h.app.authenticate(0, true);
    assert!(h.app.work.trust.is_empty() && h.app.tabs[0].key.is_none());
    assert!(h.app.notice.as_ref().unwrap().0.contains("cancelled"));
    h.app.run(actions::CommandId::Theme, &h.ctx);
    assert!(h.app.work.settings.theme == Theme::Midnight);
    assert!(h.app.fatal.is_none());
}

#[test]
fn duplicating_or_reconnecting_an_old_tab_cannot_overwrite_an_edited_profile() {
    let mut h = Harness::new();
    let p = h.app.tabs[0].profile.as_mut().unwrap();
    p.address.method = Method::Password;
    p.credential = Some(Credential {
        id: uuid::Uuid::new_v4(),
        fingerprint: format!("SHA256:{}", "A".repeat(43)),
        sealed: None,
    });
    let old_id = p.id;
    let mut edited = p.clone();
    edited.address.host = "new.invalid".into();
    edited.credential = None;
    h.app.work.hosts.push(edited);
    h.app.run(actions::CommandId::Duplicate, &h.ctx);
    let Some(Dialog::Editor(e)) = h.app.dialog.take() else {
        panic!("missing editor")
    };
    assert!(!e.save && e.profile.credential.is_none() && e.profile.id != old_id);
    assert_eq!(h.app.work.hosts[0].address.host, "new.invalid");
    h.app.work.hosts.clear();
    h.app.tabs[0].state = State::Closed;
    h.app.reconnect(0, &h.ctx);
    let Some(Dialog::Editor(e)) = h.app.dialog.take() else {
        panic!("missing editor")
    };
    assert!(!e.save && e.profile.credential.is_none() && e.profile.id != old_id);
    assert!(h.app.work.hosts.is_empty());
}

#[test]
fn resume_idle_and_clock_rollback_discard_secrets_before_input() {
    let mut h = Harness::new();
    let now = SystemTime::now();
    for gap in [now + Duration::from_secs(20), now - Duration::from_secs(1)] {
        h.app.last_frame = now;
        h.app.dialog = Some(Dialog::Backup(Box::default()));
        h.app.guard_secrets(true, true, gap);
        assert!(h.app.dialog.is_none());
    }
    let mut editor = Editor::new(Profile::default());
    editor.pass = Secret::new("disposable".into());
    h.app.dialog = Some(Dialog::Editor(Box::new(editor)));
    h.app.last_activity = Instant::now() - hopterm_vault::IDLE_LIMIT;
    h.app.guard_secrets(true, true, now);
    let Some(Dialog::Editor(e)) = &h.app.dialog else {
        panic!("editor closed")
    };
    assert!(e.pass.is_empty());
}

#[test]
fn a_late_connection_cannot_replace_a_newer_saved_login() {
    let mut h = Harness::new();
    let t = &mut h.app.tabs[0];
    let p = t.profile.as_mut().unwrap();
    p.address.method = Method::Password;
    let editor = Editor::new(p.clone());
    let key = format!("SHA256:{}", "A".repeat(43));
    h.app.work.trust.insert(p.address.endpoint(), key.clone());
    let mut newer = p.clone();
    let current = uuid::Uuid::new_v4();
    newer.credential = Some(Credential {
        id: current,
        fingerprint: key.clone(),
        sealed: None,
    });
    h.app.work.hosts.push(newer);
    t.key = Some(key);
    t.pending = Some(PendingPassword {
        value: Secret::new("sample".into()),
        save: Remember::Vault,
        previous: None,
    });
    assert!(editor.check_login(&h.app.work).is_err());
    h.app.authenticated(0);
    assert!(
        h.app
            .notice
            .as_ref()
            .unwrap()
            .0
            .contains("login or host identity changed")
    );
    assert_eq!(h.app.work.hosts[0].credential.as_ref().unwrap().id, current);
}

#[test]
fn modal_growth_keeps_controls_visible_and_theme_choices_clickable() {
    use actions::CommandId as Cmd;
    for size in [[860., 560.], [1280., 784.]] {
        let mut h = Harness::new();
        h.dimensions = size;
        h.app.run(Cmd::Transfers, &h.ctx);
        h.activate("Close");
        assert!(h.app.dialog.is_none());
        h.app.run(Cmd::Settings, &h.ctx);
        h.activate("Appearance");
        for (label, theme) in [
            ("Classic blue", Theme::Classic),
            ("Light", Theme::Paper),
            ("Dark", Theme::Midnight),
        ] {
            h.activate(label);
            assert!(h.app.work.settings.theme == theme);
        }
        h.activate("Done");
        assert!(h.app.dialog.is_none());
        h.app.run(Cmd::New, &h.ctx);
        h.activate("Key file");
        h.button("Browse…");
        h.activate("Generate…");
        h.activate("Generate key");
        h.button("Choose a new private key file first.");
        h.activate("Cancel");
        h.activate("Interactive");
        assert!(
            matches!(&h.app.dialog,Some(Dialog::Editor(e)) if e.profile.address.method == Method::Interactive)
        );
        h.activate("Password");
        h.activate("System keychain");
        assert!(
            matches!(&h.app.dialog,Some(Dialog::Editor(e)) if e.remember==session::Remember::System)
        );
        h.activate("SSH agent");
        h.activate("Cancel");
        assert!(h.app.dialog.is_none());
    }
}

#[test]
fn menu_item_is_inert_when_reconnect_is_unavailable() {
    let mut h = Harness::new();
    h.click(39., 51.);
    let label = h.button("New SSH connection…");
    let shortcut = h.button(if cfg!(target_os = "macos") {
        "Cmd+Shift+N"
    } else {
        "Ctrl+Shift+N"
    });
    assert!(shortcut.right() - label.left() < 340.);
    assert!(shortcut.left() > label.right());
    h.activate("Reconnect");
    assert!(h.app.dialog.is_none() && h.app.tabs.len() == 2);
}

#[test]
fn sync_connection_and_manual_backup_are_reachable_at_minimum_size() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.run(actions::CommandId::Backups, &h.ctx);
    h.button("Server");
    h.button("Port");
    h.activate("MySQL");
    h.button("3306");
    h.activate("MongoDB");
    h.button("27017");
    h.activate("PostgreSQL");
    h.button("5432");
    h.activate("Manual backup…");
    assert!(matches!(h.app.dialog, Some(Dialog::Backup(_))));
}

#[cfg(windows)]
#[test]
fn settings_and_installer_commands_share_the_same_per_user_menu() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.run(actions::CommandId::Settings, &h.ctx);
    assert_eq!(explorer::installed(), Ok(false));
    h.activate("Open in HopTerm");
    assert_eq!(explorer::installed(), Ok(true));
    h.activate("Open in HopTerm");
    assert_eq!(explorer::installed(), Ok(false));
    h.activate("Done");
    assert_eq!(
        startup::explorer_command(&["--install-context-menu".into(), "extra".into()]),
        Some(2)
    );
    assert_eq!(explorer::installed(), Ok(false));
    assert_eq!(
        startup::explorer_command(&["--install-context-menu".into()]),
        Some(0)
    );
    assert_eq!(explorer::installed(), Ok(true));
    assert_eq!(
        startup::explorer_command(&["--remove-context-menu".into()]),
        Some(0)
    );
    assert_eq!(explorer::installed(), Ok(false));
}

#[test]
fn open_here_reuses_window_without_replacing_ssh_tabs() {
    let mut h = Harness::new();
    let dir = h.dir.path().to_owned();
    let folder = dir.join("Project & files");
    std::fs::create_dir(&folder).unwrap();
    h.app.listener = Some(startup::Listener::new(dir.clone(), h.ctx.clone()).unwrap());
    let target = folder.clone();
    let sender = std::thread::spawn(move || {
        startup::Startup::open(Some(dir), Some(target))
            .unwrap()
            .is_none()
    });
    let start = Instant::now();
    while !sender.is_finished() && start.elapsed() < Duration::from_secs(5) {
        h.app.poll_launches(&h.ctx);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(sender.join().unwrap());
    assert_eq!(h.app.tabs.len(), 3);
    assert!(h.app.tabs[..2].iter().all(|t| t.profile.is_some()));
    assert_eq!(h.app.active, 2);
    let local = &h.app.tabs[2];
    assert!(local.profile.is_none() && local.state == State::Live);
    assert_eq!(local.name, "Project & files");
    assert_eq!(local.start_folder.as_ref(), Some(&folder));
    h.app.run(actions::CommandId::Duplicate, &h.ctx);
    assert_eq!(h.app.tabs.len(), 4);
    assert_eq!(h.app.tabs[3].start_folder.as_ref(), Some(&folder));
    assert!(h.app.tabs[3].state == State::Live);
}

#[test]
fn tunnels_are_bound_to_the_selected_tab_at_minimum_size() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.tabs[0].key = Some("verified".into());
    let key = h.app.tabs[0].profile.as_ref().unwrap().address.endpoint();
    h.app.work.trust.insert(key, "verified".into());
    h.app.run(actions::CommandId::Tunnels, &h.ctx);
    h.button("SSH tunnels");
    h.activate("Remote");
    h.button("Server port");
    h.button("Allow this server to reach the local service");
    h.activate("Local");
    h.button("Local port");
    h.activate("Common ports");
    h.activate("PostgreSQL    5432");
    h.activate("Start tunnel");
    assert_eq!(h.app.tabs[0].tunnels.count(), 1);
    assert_eq!(h.app.tabs[1].tunnels.count(), 0);
    h.app.tabs[0]
        .tunnels
        .event(1, hopterm_ssh::TunnelState::Listening(41372));
    h.button("Listening");
    h.button("Copy address");
    h.activate("Stop");
    h.button("Stopping…");
    h.app.tabs[0]
        .tunnels
        .event(1, hopterm_ssh::TunnelState::Stopped);
    h.activate("Done");
    assert!(h.app.dialog.is_none());
    h.app.run(actions::CommandId::Import, &h.ctx);
    h.button("Choose CSV…");
    h.activate("Cancel");
    assert!(h.app.dialog.is_none());
}

#[test]
fn saving_a_tunnel_preset_requires_explicit_open_and_survives_stop() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    let p = h.app.tabs[0].profile.clone().unwrap();
    let hash = format!("SHA256:{}", "A".repeat(43));
    h.app.tabs[0].key = Some(hash.clone());
    h.app.work.trust.insert(p.address.endpoint(), hash);
    h.app.work.hosts.push(p);
    h.app.run(actions::CommandId::Tunnels, &h.ctx);
    h.activate("Common ports");
    h.activate("PostgreSQL    5432");
    h.activate("Save preset");
    h.button("Saved local tunnels");
    assert_eq!(h.app.work.hosts[0].presets.len(), 1);
    assert_eq!(h.app.tabs[0].tunnels.count(), 0);
    h.activate("Done");
    h.app.run(actions::CommandId::Tunnels, &h.ctx);
    h.activate("Open");
    assert_eq!(h.app.tabs[0].tunnels.count(), 1);
    assert_eq!(h.app.tabs[1].tunnels.count(), 0);
    h.app.tabs[0]
        .tunnels
        .event(1, hopterm_ssh::TunnelState::Listening(41225));
    h.activate("Stop");
    h.button("Stopping…");
    h.app.tabs[0]
        .tunnels
        .event(1, hopterm_ssh::TunnelState::Stopped);
    h.activate("Open");
    assert_eq!(h.app.tabs[0].tunnels.count(), 1);
    h.app.tabs[0]
        .tunnels
        .event(2, hopterm_ssh::TunnelState::Stopped);
    h.activate("Forget");
    assert!(h.app.work.hosts[0].presets.is_empty());
    assert_eq!(h.app.tabs[0].tunnels.count(), 0);
}

fn arrange_resume(h: &mut Harness) {
    h.app.tabs[0].shell_id = Some(uuid::Uuid::new_v4());
    for (n, tab) in h.app.tabs.iter_mut().enumerate() {
        let p = tab.profile.as_mut().unwrap();
        p.address.method = Method::Password;
        p.address.host = format!("sample-{n}.invalid");
        let hash = format!("SHA256:{}", "A".repeat(43));
        tab.key = Some(hash.clone());
        h.app.work.trust.insert(p.address.endpoint(), hash);
        h.app.work.hosts.push(p.clone());
    }
    h.app.files = true;
    h.app.split = Some(1);
    h.app.other_first = true;
    h.app.tabs[0].restore_folder = Some("/home/test/logs".into());
    h.app.persist().unwrap();
    h.app.enable_layout().unwrap();
}

fn reopen_resume(h: &mut Harness) {
    let old = std::mem::replace(&mut h.app, App::open(&h.ctx, None));
    drop(old);
    h.app = App::open(&h.ctx, Some(h.dir.path().to_owned()));
    assert!(h.app.fatal.is_none());
    h.app.offer_layout(&h.ctx, None);
}

#[test]
fn reopening_preserves_split_and_requires_auth_without_replaying_or_starting_tunnels() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    arrange_resume(&mut h);
    let token = h.app.tabs[0].shell_id;
    let bytes = std::fs::read_to_string(h.dir.path().join("resume-v1.json")).unwrap();
    assert!(!bytes.contains("credential") && !bytes.contains("password"));
    reopen_resume(&mut h);
    assert!(matches!(h.app.dialog, Some(Dialog::Resume)));
    assert!(h.app.tabs.iter().all(|t| t.profile.is_none()));
    h.button("Check & reattach");
    h.button("Fresh SSH login");
    h.activate("Resume workspace");
    assert!(h.app.dialog.is_none());
    assert_eq!(
        (h.app.active, h.app.split, h.app.other_first),
        (0, Some(1), true)
    );
    assert_eq!(h.app.tabs.len(), 2);
    assert!(
        h.app
            .tabs
            .iter()
            .all(|t| t.state == State::Closed && t.tunnels.count() == 0)
    );
    assert!(
        h.app
            .tabs
            .iter()
            .all(|t| t.terminal.visible_text().trim().is_empty())
    );
    assert_eq!(h.app.tabs[0].shell_id, token);
    assert_eq!(
        h.app.tabs[0].pinned_folder().as_deref(),
        Some("/home/test/logs")
    );
    h.app.request_close(0, &h.ctx);
    assert!(matches!(h.app.dialog, Some(Dialog::Close(0))));
    h.activate("Cancel");
    h.app.reconnect(0, &h.ctx);
    assert!(matches!(h.app.dialog, Some(Dialog::Editor(_))));
}

#[test]
fn later_preserves_the_file_and_fresh_requires_confirmation_for_tmux() {
    let mut h = Harness::new();
    arrange_resume(&mut h);
    let filename = h.dir.path().join("resume-v1.json");
    let before = std::fs::read(&filename).unwrap();
    reopen_resume(&mut h);
    h.activate("Later");
    assert!(h.app.dialog.is_none());
    h.app.remember_layout(&h.ctx, true);
    assert_eq!(std::fs::read(&filename).unwrap(), before);
    h.app.run(actions::CommandId::Resume, &h.ctx);
    h.activate("Start fresh");
    assert_eq!(std::fs::read(&filename).unwrap(), before);
    h.activate("Forget layout");
    assert!(h.app.dialog.is_none());
    assert_ne!(std::fs::read(&filename).unwrap(), before);
    reopen_resume(&mut h);
    assert!(h.app.dialog.is_none());
}

#[test]
fn changed_key_skips_old_session_and_missing_password_leaves_recovery_off() {
    let mut h = Harness::new();
    let mut editor = Editor::new(h.app.tabs[0].profile.clone().unwrap());
    editor.profile.address.method = Method::Password;
    editor.keep_shell = true;
    assert!(h.app.connect(&mut editor).is_err());
    assert!(!h.app.recovery.enabled());
    arrange_resume(&mut h);
    h.app.work.trust.remove("[sample-0.invalid]:22");
    h.app.persist().unwrap();
    reopen_resume(&mut h);
    h.button("Unavailable");
    h.activate("Resume workspace");
    assert_eq!(h.app.tabs.len(), 1);
    assert_eq!(h.app.tabs[0].name, "test-2");
    assert_eq!(h.app.tabs[0].shell_id, None);
    assert!(h.app.split.is_none());
}

#[test]
fn tab_close_uses_the_right_edge_for_every_title() {
    for name in [
        "Local",
        "a",
        "a-very-long-production-tab-that-must-truncate",
    ] {
        let mut h = Harness::new();
        h.app.tabs[0].name = name.into();
        h.app.tabs[0].profile = None;
        // Use the second label as a landmark to avoid platform-specific titlebar heights.
        let next = h.button("test-2");
        let right = next.left() - 30. - 3.;
        h.click(right - 90., next.center().y);
        assert!(h.app.dialog.is_none());
        h.click(right - 18., next.center().y);
        assert!(matches!(h.app.dialog, Some(Dialog::Close(0))), "{name}");
    }
}

#[test]
fn hover_close_targets_the_inactive_tab_without_selecting_it() {
    let mut h = Harness::new();
    let second = h.button("test-2");
    h.click(second.left() - 30. + 195. - 18., second.center().y);
    assert!(matches!(h.app.dialog, Some(Dialog::Close(1))));
    assert_eq!(h.app.active, 0);
}

fn saved_row() -> (Harness, Rect, uuid::Uuid) {
    let mut h = Harness::new();
    let mut p = Profile::default();
    p.address.host = "unit.test".into();
    p.address.user = "fixture".into();
    p.address.method = Method::Password;
    p.address.name = "Build host".into();
    let id = p.id;
    h.app.work.hosts.push(p);
    h.app.run(actions::CommandId::Hosts, &h.ctx);
    let rect = h.button("Build host");
    (h, rect, id)
}

#[test]
fn saved_host_single_click_selects_and_double_click_opens_login() {
    let (mut h, rect, id) = saved_row();
    let pos = rect.center();
    h.draw(vec![Input::PointerMoved(pos)]);
    for n in 0..2 {
        for pressed in [true, false] {
            h.draw(vec![Input::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert_eq!(h.app.selected_host, Some(id));
        if n == 0 {
            assert!(h.app.dialog.is_none());
        }
    }
    let Some(Dialog::Editor(e)) = &h.app.dialog else {
        panic!("Missing login");
    };
    assert_eq!(e.profile.id, id);
    assert_eq!(h.app.tabs.len(), 2);
}

#[test]
fn saved_host_right_click_and_more_offer_safe_actions() {
    for more in [false, true] {
        let (mut h, rect, id) = saved_row();
        let pos = if more {
            pos2(275., rect.center().y)
        } else {
            rect.center()
        };
        let button = if more {
            PointerButton::Primary
        } else {
            PointerButton::Secondary
        };
        h.draw(vec![Input::PointerMoved(pos)]);
        for pressed in [true, false] {
            h.draw(vec![Input::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert_eq!(h.app.selected_host, Some(id));
        assert!(h.app.dialog.is_none());
        h.button("Connect in new tab");
        h.button("Copy address");
        h.button("Remove host…");
        h.activate("Duplicate host…");
        let Some(Dialog::Editor(e)) = &h.app.dialog else {
            panic!("missing duplicate editor");
        };
        assert_ne!(e.profile.id, id);
        assert!(e.profile.credential.is_none() && e.profile.key.as_os_str().is_empty());
        assert_eq!(h.app.work.hosts.len(), 1);
    }
}

#[test]
fn four_panes_keep_their_position_when_focus_changes() {
    let mut h = Harness::new();
    for n in 3..=5 {
        h.app.add(Tab::empty(n, format!("pane {n}")));
    }
    h.app.select(0);
    h.app.four_panes(&h.ctx);
    assert_eq!(h.app.visible_tabs(), [0, 1, 2, 3]);
    h.click(1100., 530.);
    assert_eq!(h.app.active, 3);
    assert_eq!(h.app.visible_tabs(), [0, 1, 2, 3]);
    h.app.select(4);
    assert_eq!(h.app.visible_tabs(), [0, 1, 2, 4]);
    h.app.close_tab(1, &h.ctx);
    assert_eq!(h.app.visible_tabs(), [0, 2, 1, 3]);
    h.app.stack_panes(&h.ctx);
    assert!(h.app.stacked && h.app.split.is_some());
    assert_eq!(h.app.visible_tabs().len(), 2);
}

#[test]
#[ignore = "requires HOPTERM_TEST_PYTHON with AsyncSSH"]
fn saved_login_survives_pty_denial_and_reconnects_on_unlock() {
    use std::{
        io::{BufRead, BufReader},
        path::Path,
        process::{Command, Stdio},
    };
    let mut h = Harness::new();
    let pw = uuid::Uuid::new_v4().to_string();
    let mut server = Command::new(std::env::var_os("HOPTERM_TEST_PYTHON").unwrap())
        .args(["-u", "-W", "ignore"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-smoke.py"))
        .env("HOPTERM_TEST_PASSWORD", &pw)
        .env("HOPTERM_TEST_SFTP_FAULT", "window-first,deny-first-pty")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ready: serde_json::Value = serde_json::from_str(&line).unwrap();

    let mut p = Profile::default();
    p.address.host = "127.0.0.1".into();
    p.address.port = ready["port"].as_u64().unwrap() as u16;
    p.address.user = "mira".into();
    p.address.method = Method::Password;
    h.app.work.trust.insert(
        p.address.endpoint(),
        ready["fingerprint"].as_str().unwrap().into(),
    );
    let v = Vault::create("vault888".into()).unwrap();
    h.app
        .store
        .as_ref()
        .unwrap()
        .save_vault(&mut h.app.work, &v)
        .unwrap();
    h.app.vault = Some(v);
    // An existing 1.0.0 profile can have a trusted key and an initialized
    // vault even though the password was lost after the terminal was denied.
    h.app.lock();
    p.address.normalize().unwrap();
    h.app.save_profile(p.clone()).unwrap();
    h.app.open_profile(p);
    h.button("Vault");
    h.draw(vec![Input::Text(pw.clone())]);
    assert!(matches!(h.app.dialog.as_ref(),Some(Dialog::Editor(e)) if !e.pass.is_empty()));
    h.activate("Vault");
    h.activate("Connect & save");
    assert!(matches!(h.app.dialog, Some(Dialog::Master(_))));
    h.button("Unlock");
    h.draw(vec![Input::Text("vault888".into())]);
    h.activate("Unlock");
    let until = |h: &mut Harness, state: State| {
        let start = Instant::now();
        while h.app.active == 0 || h.app.tabs[h.app.active].state != state {
            let _ = h.ctx.run(
                RawInput {
                    focused: true,
                    ..Default::default()
                },
                |ctx| h.app.poll(ctx),
            );
            h.draw(vec![]);
            assert!(
                start.elapsed() < Duration::from_secs(25),
                "connection timed out, {:?}",
                h.app.tabs[h.app.active].error
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    until(&mut h, State::Closed);
    assert!(
        h.app.tabs[h.app.active]
            .error
            .as_ref()
            .unwrap()
            .contains("(PTY)")
    );
    let cred = h.app.work.hosts[0].credential.as_ref().unwrap();
    assert!(cred.sealed.is_some());
    let id = cred.id;
    assert!(
        !std::fs::read_to_string(h.dir.path().join("workspace.json"))
            .unwrap()
            .contains(&pw)
    );

    let Harness { dir, app, .. } = h;
    drop(app);
    let ctx = Context::default();
    let mut app = App::open(&ctx, Some(dir.path().to_owned()));
    app.add(Tab::empty(1, "Local".into()));
    assert!(!app.unlocked);
    app.open_profile(app.work.hosts[0].clone());
    assert!(matches!(app.dialog, Some(Dialog::Master(_))));
    let mut h = Harness {
        ctx,
        dir,
        app,
        clock: 10.,
        dimensions: [860., 560.],
        visible: vec![],
    };
    h.button("Unlock");
    h.draw(vec![Input::Text("vault888".into())]);
    h.activate("Unlock");
    until(&mut h, State::Live);
    assert!(h.app.dialog.is_none());
    assert_eq!(h.app.work.hosts[0].credential.as_ref().unwrap().id, id);
    h.app.open_profile(h.app.work.hosts[0].clone());
    assert_eq!(h.app.tabs.len(), 3);
    until(&mut h, State::Live);
    assert!(h.app.dialog.is_none());
    h.app.work.keep_vault_on_switch = true;
    h.app.guard_secrets(false, false, SystemTime::now());
    assert!(h.app.unlocked);
    h.app
        .guard_secrets(true, true, SystemTime::now() + Duration::from_secs(16));
    assert!(!h.app.unlocked);
    drop(h);
    drop(server.stdin.take());
    server.wait().unwrap();
}

#[test]
fn installed_shell_picker_and_named_workspaces_at_minimum_size() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.run(actions::CommandId::Clients, &h.ctx);
    #[cfg(windows)]
    h.activate("Command Prompt");
    #[cfg(unix)]
    h.activate("Bash");
    h.activate("Open tab");
    assert!(h.app.dialog.is_none());
    assert!(h.app.tabs[2].program.is_some() && h.app.tabs[2].state == State::Live);
    h.app.duplicate(2, &h.ctx);
    assert!(h.app.tabs[3].program.is_some() && h.app.tabs[3].state == State::Live);
    h.app.run(actions::CommandId::Collections, &h.ctx);
    h.activate("Close");
    assert!(h.app.dialog.is_none());
}

#[test]
fn keyboard_sftp_and_edit_actions_use_selected_host() {
    let (mut h, r, id) = saved_row();
    h.click(r.center().x, r.center().y);
    h.draw(vec![Input::Key {
        key: Key::F2,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(matches!(h.app.dialog.as_ref(),Some(Dialog::Editor(e)) if e.profile.id==id));
    h.activate("Cancel");
    for _ in 0..4 {
        h.draw(vec![]);
    }
    let pos = r.center();
    h.draw(vec![Input::PointerMoved(pos)]);
    for pressed in [true, false] {
        h.draw(vec![Input::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
    h.activate("Open SFTP only");
    assert!(
        matches!(h.app.dialog.as_ref(),Some(Dialog::Editor(e)) if e.files_only && e.profile.id==id)
    );
}

#[test]
fn update_settings_and_offline_changelog_are_usable_at_minimum_size() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.dialog = Some(Dialog::Settings);
    h.activate("Automatically update from GitHub");
    let file = h.dir.path().join("updates.json");
    let stored =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(stored()["disabled"], true);
    h.activate("Updates…");
    h.button("Software updates");
    h.button("Check now");
    h.activate("Automatically update from GitHub");
    assert_eq!(stored()["disabled"], false);
    h.activate("Done");
    h.activate("Help");
    h.activate("What’s new");
    h.button(&format!("What’s new in {}", env!("CARGO_PKG_VERSION")));
    h.button("Full release notes and downloads");
    h.activate("Done");
    assert!(h.app.dialog.is_none());
}

#[test]
fn rename_host_is_immediate_in_matching_tabs_and_preserves_locked_credentials() {
    let (mut h, r, id) = saved_row();
    let mut vault = Vault::create("test-passphrase".into()).unwrap();
    let p = &mut h.app.work.hosts[0];
    let endpoint = p.address.target();
    let entry = Credential::store(
        &p.address,
        format!("SHA256:{}", "A".repeat(43)),
        "fake pass",
        Some(&mut vault),
    )
    .unwrap();
    let credential_id = entry.id;
    p.credential = Some(entry);
    for (i, tab) in h.app.tabs.iter_mut().enumerate() {
        tab.profile = Some(p.clone());
        tab.name = p.address.name.clone();
        tab.files_only = i == 1;
    }
    h.app
        .store
        .as_ref()
        .unwrap()
        .save_vault(&mut h.app.work, &vault)
        .unwrap();
    h.app.vault = Some(vault);
    h.app.lock();
    h.click_by(r.center().x, r.center().y, PointerButton::Secondary);
    h.activate("Rename host…");
    h.button("Rename");
    h.draw(vec![Input::Text("  Montréal lab  ".into())]);
    h.key(Key::Enter, Modifiers::NONE);
    assert!(h.app.dialog.is_none() && !h.app.unlocked);
    assert_eq!(h.app.tabs[0].name, "Montréal lab");
    assert_eq!(h.app.tabs[1].name, "SFTP · Montréal lab");
    assert_eq!(h.app.tabs[0].title(), endpoint);
    assert_eq!(h.app.tabs.len(), 2);
    assert!(h.app.tabs.iter().all(|tab| tab.state == State::Live));
    assert_eq!(h.app.work.hosts[0].id, id);
    assert_eq!(
        h.app.work.hosts[0].credential.as_ref().unwrap().id,
        credential_id
    );
    let Harness { app, dir, .. } = h;
    drop(app);
    let (_, mut w) = Store::open(dir.path()).unwrap();
    let p = w.hosts.pop().unwrap();
    assert_eq!(p.address.name, "Montréal lab");
    let mut vault = Vault::from_header(w.header.as_ref().unwrap()).unwrap();
    vault.unlock("test-passphrase".into()).unwrap();
    assert_eq!(
        p.credential
            .unwrap()
            .read(&p.address, &mut Some(vault))
            .unwrap()
            .as_str(),
        "fake pass"
    );
}

#[test]
fn rename_preserves_stale_routes_handles_cancel_and_resets_to_address() {
    let (mut h, r, _) = saved_row();
    let mut stale = h.app.work.hosts[0].clone();
    stale.address.port = 2022;
    h.app.tabs[0].profile = Some(stale);
    for commit in [false, true] {
        h.click(275., r.center().y);
        h.activate("Rename host…");
        h.button("Rename");
        h.draw(vec![Input::Text("   ".into())]);
        h.activate(if commit { "Rename" } else { "Cancel" });
        assert_eq!(
            h.app.work.hosts[0].address.name,
            if commit { "unit.test" } else { "Build host" }
        );
        assert_eq!(h.app.tabs[0].name, "test-1");
    }
}

#[test]
fn vault_session_choice_survives_restart_but_the_unlocked_key_does_not() {
    let mut h = Harness::new();
    let vault = Vault::create("sample-passphrase".into()).unwrap();
    h.app
        .store
        .as_ref()
        .unwrap()
        .save_vault(&mut h.app.work, &vault)
        .unwrap();
    h.app.vault = Some(vault);
    h.app.unlocked = true;
    assert_eq!(h.app.work.vault_lock(), VaultLock::Switch);
    h.app.dialog = Some(Dialog::Settings);
    h.activate("Security");
    h.activate("Once per session");
    assert_eq!(h.app.work.vault_lock(), VaultLock::Session);
    h.app.last_activity = Instant::now() - hopterm_vault::IDLE_LIMIT * 2;
    h.app.guard_secrets(false, false, SystemTime::now());
    assert!(h.app.unlocked && h.app.vault.as_mut().unwrap().is_unlocked());
    h.activate("Lock vault");
    assert!(!h.app.unlocked && !h.app.vault.as_mut().unwrap().is_unlocked());
    h.activate("No master password…");
    assert!(matches!(h.app.dialog, Some(Dialog::NoMaster(_))));
    h.button("Current master password");
    h.draw(vec![Input::Text("disposable".into())]);
    h.button("Remove master key");
    h.activate("Cancel");
    assert!(h.app.work.header.is_some());
    let Harness { ctx, app, dir, .. } = h;
    drop(app);
    let mut reopened = App::open(&ctx, Some(dir.path().to_owned()));
    assert_eq!(reopened.work.vault_lock(), VaultLock::Session);
    assert!(!reopened.unlocked && !reopened.vault.as_mut().unwrap().is_unlocked());
}

#[test]
fn new_host_editor_offers_a_name_next_to_the_address() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    let mut p = Profile::default();
    p.address.user = "fixture".into();
    p.address.host = "test.invalid".into();
    p.address.normalize().unwrap();
    h.app.dialog = Some(Dialog::Editor(Box::new(Editor::new(p))));
    h.activate("Optional · defaults to address");
    h.draw(vec![Input::Text("Lab NAS".into())]);
    h.activate("Save only");
    assert!(h.app.dialog.is_none());
    assert_eq!(h.app.work.hosts[0].address.host, "test.invalid");
    assert_eq!(h.app.work.hosts[0].address.name, "Lab NAS");
}

#[test]
fn removing_master_password_keeps_login_across_restart_and_leaves_live_auth_alone() {
    let (mut h, _, _) = saved_row();
    let mut vault = Vault::create("sample-passphrase".into()).unwrap();
    let p = &mut h.app.work.hosts[0];
    p.address.host = "sync-keychain.invalid".into();
    let credential = Credential::store(
        &p.address,
        format!("SHA256:{}", "A".repeat(43)),
        "fixture password",
        Some(&mut vault),
    )
    .unwrap();
    let id = credential.id;
    p.credential = Some(credential);
    h.app.tabs[0].profile = Some(p.clone());
    h.app
        .store
        .as_ref()
        .unwrap()
        .save_vault(&mut h.app.work, &vault)
        .unwrap();
    h.app.vault = Some(vault);
    h.app.lock();
    h.app.dialog = Some(Dialog::Settings);
    h.activate("Security");
    h.activate("No master password…");
    h.button("Current master password");
    h.draw(vec![Input::Text("sample-passphrase".into())]);
    h.activate("Move to keychain");
    let end = Instant::now() + std::time::Duration::from_secs(35);
    while matches!(h.app.dialog, Some(Dialog::NoMaster(_))) && Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(25));
        h.draw(vec![]);
    }
    assert!(matches!(h.app.dialog, Some(Dialog::Settings)));
    assert!(h.app.vault.is_none() && h.app.work.header.is_none());
    assert_eq!(
        h.app.tabs[0]
            .profile
            .as_ref()
            .unwrap()
            .credential
            .as_ref()
            .unwrap()
            .id,
        id
    );
    h.button("Set up master key");
    let Harness { app, dir, .. } = h;
    drop(app);
    let (_, w) = Store::open(dir.path()).unwrap();
    assert!(w.header.is_none());
    let p = &w.hosts[0];
    let login = p.credential.as_ref().unwrap();
    assert!(login.sealed.is_none());
    assert_ne!(login.id, id);
    assert_eq!(
        login.read(&p.address, &mut None).unwrap().as_str(),
        "fixture password"
    );
    login.delete(&p.address).unwrap();
}

#[test]
fn socks5_is_manual_and_stoppable_at_minimum_size() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    let p = h.app.tabs[0].profile.clone().unwrap();
    let hash = format!("SHA256:{}", "A".repeat(43));
    h.app.tabs[0].key = Some(hash.clone());
    h.app.work.trust.insert(p.address.endpoint(), hash);
    h.app.work.hosts.push(p);
    h.app.run(actions::CommandId::Tunnels, &h.ctx);
    h.activate("SOCKS5");
    for label in [
        "Local port",
        "Proxy address",
        "127.0.0.1",
        "Chosen by the connecting app",
    ] {
        h.button(label);
    }
    assert!(
        !h.visible
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "Common ports" | "Save preset" | "Service port"))
    );
    let consent = "Allow local apps to use this SSH session";
    h.activate(consent);
    h.activate("Done");
    h.app.dialog = Some(Dialog::Tunnels(h.app.tabs[0].id));
    h.activate("Start tunnel");
    assert_eq!(h.app.tabs[0].tunnels.count(), 0);
    h.activate(consent);
    h.activate("Start tunnel");
    assert_eq!(h.app.tabs[0].tunnels.count(), 1);
    assert_eq!(h.app.tabs[1].tunnels.count(), 0);
    h.app.tabs[0]
        .tunnels
        .event(1, hopterm_ssh::TunnelState::Listening(41372));
    h.button("SOCKS5  127.0.0.1:41372");
    h.button("Copy address");
    h.activate("Stop");
    h.button("Stopping…");
    h.app.tabs[0]
        .tunnels
        .event(1, hopterm_ssh::TunnelState::Stopped);
    assert_eq!(h.app.tabs[0].tunnels.count(), 0);
    assert!(h.app.work.hosts[0].presets.is_empty());
}

fn queue_download(h: &mut Harness, name: &str) -> std::path::PathBuf {
    use crate::session::Direction;
    let tab = &mut h.app.tabs[0];
    tab.pinned_at_connect = true;
    let fingerprint = format!("SHA256:{}", "A".repeat(43));
    tab.key = Some(fingerprint.clone());
    h.app.work.trust.insert(
        tab.profile.as_ref().unwrap().address.endpoint(),
        fingerprint,
    );
    tab.files.path = "/var".into();
    tab.files.entries.push(hopterm_ssh::Entry {
        name: name.into(),
        is_dir: false,
        is_link: false,
        size: 1234,
        modified: Some(31),
    });
    let dst = h.dir.path().join(name);
    tab.transfer(Direction::Download, dst.clone(), format!("/var/{name}"));
    dst
}

fn click_during_update(h: &mut Harness, pos: egui::Pos2, update: impl FnOnce(&mut App)) {
    let pointer = |pressed| Input::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.draw(vec![Input::PointerMoved(pos)]);
    h.draw(vec![pointer(true)]);
    update(&mut h.app);
    h.draw(vec![pointer(false)]);
    h.draw(vec![]);
}

#[test]
fn recovery_banner_cannot_redirect_cancel_to_another_transfer() {
    let mut h = Harness::new();
    for name in ["first.log", "second.log", "third.log"] {
        queue_download(&mut h, name);
    }
    h.app.dialog = Some(Dialog::Transfers);
    h.button("Cancel");
    let mut buttons: Vec<_> = h
        .visible
        .iter()
        .filter(|(label, _)| label == "Cancel")
        .map(|(_, rect)| rect.center())
        .collect();
    buttons.sort_by(|a, b| a.y.total_cmp(&b.y));
    assert_eq!(buttons.len(), 3);
    click_during_update(&mut h, buttons[1], |app| {
        let failed = &mut app.tabs[0].files.jobs[0];
        failed.done = true;
        failed.error = Some("Interrupted".into());
    });
    h.button("Resume transfers (1)…");
    assert!(h.app.tabs[0].files.jobs.iter().all(|j| !j.cancelling));
    h.activate("Cancel");
    let jobs = &h.app.tabs[0].files.jobs;
    assert_eq!(jobs.iter().filter(|j| j.cancelling).count(), 1);
}

#[test]
fn connect_click_cannot_resume_a_transfer_when_the_session_becomes_ready() {
    let mut h = Harness::new();
    queue_download(&mut h, "empty-prefix.log");
    h.app.tabs[0].files.jobs[0].done = true;
    h.app.tabs[0].state = State::Connecting;
    h.app.offer_recovery();
    let pos = h.button("Connect…").center();
    click_during_update(&mut h, pos, |app| app.tabs[0].state = State::Live);
    assert_eq!(h.app.interrupted().len(), 1);
    h.activate("Resume on tab #1");
    assert!(h.app.interrupted().is_empty());
}

#[test]
fn download_pause_review_and_local_preference_at_minimum_size() {
    use crate::session::Direction;
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.dialog = Some(Dialog::Transfers);
    let option = "Offer to resume interrupted file downloads";
    h.activate(option);
    assert!(h.app.work.disable_download_recovery);
    assert!(h.app.tabs.iter().all(|tab| !tab.recover_downloads));
    h.activate(option);
    assert!(h.app.tabs.iter().all(|tab| tab.recover_downloads));
    let dst = queue_download(&mut h, "example.log");
    h.activate("Pause");
    let j = &mut h.app.tabs[0].files.jobs[0];
    assert!(j.cancelling && j.token.is_some());
    j.done = true;
    j.error = Some(hopterm_ssh::TRANSFER_PAUSED.into());
    h.app
        .journal
        .as_ref()
        .unwrap()
        .download_checkpoint(j.token.unwrap(), 50, [7; 32])
        .unwrap();
    h.activate("Resume…");
    h.button("Resume transfers");
    h.button("From   /var/example.log");
    h.button(&format!("To       {}", dst.display()));
    h.activate("Later");
    assert!(!dst.exists());
    let entry = h.app.interrupted().pop().unwrap();
    std::fs::write(&dst, b"keep").unwrap();
    assert!(h.app.resume_transfer(&entry, false).is_err());
    assert_eq!(std::fs::read(&dst).unwrap(), b"keep");
    std::fs::remove_file(&dst).unwrap();
    h.app.offer_recovery();
    h.activate("Recheck saved bytes on server");
    h.button("Reads the saved portion over SSH again and stops if the contents differ.");
    h.activate("Resume on tab #1");
    assert!(matches!(h.app.dialog, Some(Dialog::Transfers)));
    assert!(h.app.interrupted().is_empty());
    let job = h.app.tabs[0].files.jobs.last().unwrap();
    assert!(job.direction == Direction::Download && job.token == Some(entry.token));
    assert!(job.checking_partial && !job.done);
    h.activate(option);
    let Harness { app, dir, .. } = h;
    drop(app);
    let (_, work) = Store::open(dir.path()).unwrap();
    assert!(work.disable_download_recovery);
}

#[test]
fn vpn_panel_is_one_connect_button_with_advanced_options_apart() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Open an SSH tab to your Linux server first.");
    assert!(!h.visible.iter().any(|(name, _)| name == "Connect"));
    h.activate("Done");
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    h.button("DNS 1.1.1.1 (default)");
    h.button("Full tunnel");
    // No reviews or approval checkboxes on the Connect path.
    for hidden in [
        "I reviewed and approve this change",
        "Prepare keys…",
        "Stop gateway only",
        "Remove HopTerm firewall rules from gateway",
    ] {
        assert!(
            !h.visible.iter().any(|(name, _)| name == hidden),
            "{hidden}"
        );
    }
    h.activate("Change");
    h.button("Empty uses the default.");
    h.activate("Advanced");
    for control in [
        "Set up gateway",
        "Gateway status",
        "Stop gateway only",
        "Remove HopTerm firewall rules from gateway",
        "Local status",
        "Disconnect this PC only",
        "Selected networks",
        "Use a server sudo password",
    ] {
        h.button(control);
    }
    h.button("Fingerprints appear here after the first Connect.");
    h.activate("Simple");
    h.button("Connect");
    h.activate("Done");
    assert!(h.app.dialog.is_none());
}

fn trusted_vpn_harness() -> Harness {
    let mut h = Harness::new();
    h.dimensions = [860., 760.];
    let tab = &mut h.app.tabs[0];
    let fingerprint = format!("SHA256:{}", "A".repeat(43));
    tab.key = Some(fingerprint.clone());
    tab.pinned_at_connect = true;
    tab.profile.as_mut().unwrap().address.host = "203.0.113.7".into();
    h.app.work.trust.insert(
        tab.profile.as_ref().unwrap().address.endpoint(),
        fingerprint,
    );
    h
}

fn take_vpn(h: &mut Harness) -> Box<crate::vpn::Panel> {
    let Some(crate::dialogs::Dialog::Vpn(panel)) = h.app.dialog.take() else {
        panic!("expected VPN panel")
    };
    panel
}

const READY: &[u8] = b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 - 1 0\n";
const PREPARED: &[u8] = b"prepared ufw=added apparmor=added other=none forwarding=on\n";

/// Drive Connect from the gateway check up to a started tunnel.
fn connect_until_started(panel: &mut crate::vpn::Panel, app: &App, check: &[u8], peer: u8) {
    panel.test_connect(app, false);
    assert_eq!(panel.test_stage(), Some("Check"));
    panel.test_reply(app, Ok(check));
    assert_eq!(panel.test_stage(), Some("Prepare"));
    panel.test_reply(app, Ok(PREPARED));
    assert_eq!(panel.test_stage(), Some("LocalIdentity"));
    panel.test_reply(app, Ok(&crate::vpn::Panel::test_identity(1)));
    assert_eq!(panel.test_stage(), Some("RemoteIdentity"));
    panel.test_reply(app, Ok(&crate::vpn::Panel::test_identity(peer)));
    if panel.test_asks_new_key() {
        return;
    }
    assert_eq!(panel.test_stage(), Some("GatewayStart"));
    panel.test_reply(app, Ok(b"started\n"));
    assert_eq!(panel.test_stage(), Some("ClientStart"));
    panel.test_reply(app, Ok(b"started\n"));
}

#[test]
fn vpn_connect_installs_prepares_pairs_and_verifies_in_one_go() {
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    panel.test_connect(app, false);
    assert_eq!(panel.test_stage(), Some("Check"));
    // Missing tools on the server: verify the signed package, install, prepare.
    panel.test_reply(app, Ok(b"ready ubuntu-24.04 0 0 0 1 1 0 1 0 - 0 0\n"));
    assert_eq!(panel.test_stage(), Some("Package"));
    panel.test_reply(app, Ok("a".repeat(64).as_bytes()));
    assert_eq!(panel.test_stage(), Some("Install"));
    panel.test_reply(app, Ok(b"installed\n"));
    assert_eq!(panel.test_stage(), Some("Prepare"));
    panel.test_reply(
        app,
        Ok(b"prepared ufw=added apparmor=added other=none forwarding=enabled\n"),
    );
    panel.test_reply(app, Ok(&crate::vpn::Panel::test_identity(1)));
    panel.test_reply(app, Ok(&crate::vpn::Panel::test_identity(2)));
    panel.test_reply(app, Ok(b"started\n"));
    assert!(crate::vpn::Panel::test_pairings_on_disk(app).is_empty());
    panel.test_reply(app, Ok(b"started\n"));
    // Both sides started: the pairing is saved and traffic is checked.
    assert_eq!(
        crate::vpn::Panel::test_pairings_on_disk(app),
        [crate::vpn::Panel::test_fingerprint(2)]
    );
    assert_eq!(panel.test_stage(), Some("Verify"));
    panel.test_reply(app, Ok(b"ok"));
    assert!(crate::vpn::Panel::test_connected() && !panel.test_busy());
    let (error, note) = panel.test_messages();
    assert!(error.is_empty(), "{error}");
    assert!(
        note.starts_with("Gateway prepared: Opened UDP 51820-51821"),
        "{note}"
    );
    assert!(note.contains("turned on IPv4 forwarding"));
    h.app.dialog = Some(Dialog::Vpn(panel));
    h.button("Disconnect");
    h.button(
        "Not connected"
            .replace("Not connected", "Full tunnel")
            .as_str(),
    );
    assert!(
        h.visible
            .iter()
            .any(|(t, _)| t.starts_with("Connected · handshake verified"))
    );
    // One click disconnects this PC, then the server side.
    let mut panel = take_vpn(&mut h);
    panel.test_disconnect(&h.app);
    assert_eq!(panel.test_stage(), Some("DisconnectClient"));
    panel.test_reply(&h.app, Ok(b"stopped\n"));
    assert_eq!(panel.test_stage(), Some("DisconnectGateway"));
    panel.test_reply(&h.app, Ok(b"stopped\n"));
    assert!(!crate::vpn::Panel::test_connected() && !panel.test_busy());
    assert!(panel.test_messages().1.contains("server side stopped"));
    h.app.dialog = Some(Dialog::Vpn(panel));
    h.button("Connect");
    h.activate("Done");
}

#[test]
fn vpn_connect_replaces_leftovers_and_asks_for_sudo_only_when_needed() {
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    // A session left from an earlier attempt is stopped once, then rechecked.
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(b"error active\n"));
    assert_eq!(panel.test_stage(), Some("Leftover"));
    panel.test_reply(app, Ok(b"stopped\n"));
    assert_eq!(panel.test_stage(), Some("Check"));
    panel.test_reply(app, Ok(b"error active\n"));
    assert!(!panel.test_busy());
    assert!(
        panel
            .test_messages()
            .0
            .starts_with("A VPN session is still active")
    );
    // Stopping a leftover without passwordless sudo asks for the password.
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(b"error active\n"));
    panel.test_reply(
        app,
        Err("Gateway action failed. Choose Set up gateway to check the Linux tools and sudo access."),
    );
    assert!(panel.test_asks_password());
    panel.test_password(app, "pw");
    panel.test_reply(app, Ok(b"error active\n"));
    assert_eq!(panel.test_stage(), Some("Leftover"));
    *panel = crate::vpn::Panel::open(app);
    // Set up gateway never stops a running session.
    panel.test_connect(app, true);
    panel.test_reply(app, Ok(b"error active\n"));
    assert!(!panel.test_busy() && panel.test_messages().0.contains("still active"));
    // No passwordless sudo: ask inline, then continue from the check.
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(b"ready ubuntu-24.04 1 1 1 1 1 1 0 0 - 1 0\n"));
    assert!(panel.test_asks_password() && panel.test_stage().is_none());
    h.app.dialog = Some(Dialog::Vpn(panel));
    h.button("This server needs your sudo password to set up the VPN.");
    h.button("Continue");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    panel.test_password(app, "pw");
    assert_eq!(panel.test_stage(), Some("Check"));
    panel.test_reply(app, Ok(b"ready ubuntu-24.04 1 1 1 1 1 1 0 0 - 1 0\n"));
    assert_eq!(panel.test_stage(), Some("Prepare"));
    // A wrong password asks again instead of ending Connect.
    panel.test_reply(
        app,
        Err("Gateway administrator approval failed. Check your sudo access and password."),
    );
    assert!(panel.test_asks_password());
    assert!(
        panel
            .test_messages()
            .0
            .contains("did not accept that sudo password")
    );
    // sudo limited to the HopTerm helper: skip the firewall step, warn once.
    let mut panel = crate::vpn::Panel::open(app);
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(b"ready ubuntu-24.04 1 1 1 1 1 1 0 1 - 1 0\n"));
    assert_eq!(panel.test_stage(), Some("LocalIdentity"));
    // An unreadable gateway reply ends Connect with a fixed message.
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(b"\x1b[2Jarbitrary\n"));
    assert!(!panel.test_busy());
    assert!(
        panel
            .test_messages()
            .0
            .starts_with("Unexpected gateway reply")
    );
}

#[test]
fn vpn_failed_handshakes_and_starts_roll_back_both_sides() {
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    connect_until_started(&mut panel, app, READY, 2);
    assert_eq!(panel.test_stage(), Some("Verify"));
    panel.test_reply(app, Err("No traffic through the tunnel."));
    assert_eq!(panel.test_stage(), Some("LocalStatus"));
    panel.test_reply(app, Ok(b"Waiting for handshake\n"));
    assert_eq!(panel.test_stage(), Some("UndoClient"));
    panel.test_reply(app, Ok(b"stopped\n"));
    assert_eq!(panel.test_stage(), Some("UndoGateway"));
    panel.test_reply(app, Ok(b"stopped\n"));
    assert!(!panel.test_busy() && !crate::vpn::Panel::test_connected());
    let error = panel.test_messages().0.to_owned();
    assert!(
        error.starts_with("No reply on UDP 51820-51821 from the gateway."),
        "{error}"
    );
    assert!(error.contains("OVH Network Firewall"));
    assert!(error.ends_with("so the next Connect starts fresh."));
    // A handshake without traffic names the forwarding problem instead.
    connect_until_started(&mut panel, app, READY, 2);
    panel.test_reply(app, Err("No traffic through the tunnel."));
    panel.test_reply(app, Ok(b"Connected\n"));
    panel.test_reply(app, Ok(b"stopped\n"));
    panel.test_reply(app, Err("SSH closed"));
    let error = panel.test_messages().0;
    assert!(error.starts_with("The tunnel is up, but traffic does not pass"));
    assert!(error.contains("could not undo every step"));
    // Another product's kill switch outranks HopTerm: one plain sentence.
    connect_until_started(&mut panel, app, READY, 2);
    let mut panel2 = crate::vpn::Panel::open(app);
    panel2.test_connect(app, false);
    panel2.test_reply(app, Ok(READY));
    panel2.test_reply(app, Ok(PREPARED));
    panel2.test_reply(app, Ok(&crate::vpn::Panel::test_identity(1)));
    panel2.test_reply(app, Ok(&crate::vpn::Panel::test_identity(2)));
    panel2.test_reply(app, Ok(b"started\n"));
    panel2.test_reply(
        app,
        Err("VPN setup stopped. The kill switch may still be active. Choose Disconnect before retrying. Reason: Another VPN or firewall has 3 rule(s) with a higher priority than the HopTerm kill switch that could let traffic bypass it. Disconnect or quit the other product, then retry."),
    );
    assert_eq!(panel2.test_stage(), Some("UndoClient"));
    panel2.test_reply(app, Ok(b"stopped\n"));
    panel2.test_reply(app, Ok(b"stopped\n"));
    assert!(
        panel2
            .test_messages()
            .0
            .starts_with("Another VPN or firewall (such as Mullvad)")
    );
    // A gateway start failure stops only the gateway.
    panel2.test_connect(app, false);
    panel2.test_reply(app, Ok(READY));
    panel2.test_reply(app, Ok(PREPARED));
    panel2.test_reply(app, Ok(&crate::vpn::Panel::test_identity(1)));
    panel2.test_reply(app, Ok(&crate::vpn::Panel::test_identity(2)));
    panel2.test_reply(
        app,
        Err("Gateway action failed: Could not configure the WireGuard peer."),
    );
    assert_eq!(panel2.test_stage(), Some("UndoGateway"));
    panel2.test_reply(app, Ok(b"stopped\n"));
    assert!(panel2.test_messages().0.contains("WireGuard peer"));
}

#[test]
fn vpn_selected_networks_poll_the_gateway_and_dns_override_reaches_the_plan() {
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    panel.test_set_dns(app, "9.9.9.9");
    panel.test_connect(app, false);
    assert_eq!(
        panel.test_plan().unwrap().dns,
        Some("9.9.9.9".parse().unwrap())
    );
    // Saved preferences survive reopening the panel.
    let mut panel = crate::vpn::Panel::open(app);
    panel.test_connect(app, false);
    assert_eq!(
        panel.test_plan().unwrap().dns,
        Some("9.9.9.9".parse().unwrap())
    );
    panel.test_set_networks(app, Some("10.40.0.0/16"));
    connect_until_started(&mut panel, app, READY, 2);
    let plan = panel.test_plan().unwrap();
    assert_eq!(plan.dns, None);
    assert_eq!(plan.routes, ["10.40.0.0/16".parse().unwrap()]);
    assert_eq!(panel.test_stage(), Some("Poll"));
    panel.test_reply(app, Ok(b"Waiting for handshake\n"));
    assert_eq!(panel.test_stage(), Some("Sleep"));
    panel.test_reply(app, Ok(b""));
    assert_eq!(panel.test_stage(), Some("Poll"));
    panel.test_reply(app, Ok(b"Connected\n"));
    assert!(crate::vpn::Panel::test_connected());
    // Busy default ports move to a free pair before the firewall step.
    panel.test_set_networks(app, None);
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 51820 1 0\n"));
    assert_eq!(panel.test_stage(), Some("Prepare"));
    assert_eq!(panel.test_plan().unwrap().ports().wg, 51821);
    panel.test_local_ports(false);
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(b"ready ubuntu-24.04 1 1 1 1 1 1 1 1 51820 1 0\n"));
    assert!(panel.test_messages().0.contains("Refresh Windows tools"));
}

#[test]
fn vpn_changed_gateway_key_and_stale_local_session() {
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    connect_until_started(&mut panel, app, READY, 2);
    panel.test_reply(app, Ok(b"ok"));
    // Later the gateway answers with a different key: stop and ask once.
    connect_until_started(&mut panel, app, READY, 3);
    assert!(panel.test_asks_new_key() && panel.test_stage().is_none());
    h.app.dialog = Some(Dialog::Vpn(panel));
    h.button("Trust new gateway key");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    panel.test_trust_new_key(app);
    assert_eq!(panel.test_stage(), Some("GatewayStart"));
    panel.test_reply(app, Ok(b"started\n"));
    panel.test_reply(app, Ok(b"started\n"));
    assert_eq!(
        crate::vpn::Panel::test_pairings_on_disk(app),
        [crate::vpn::Panel::test_fingerprint(3)]
    );
    // An earlier session on this PC blocks its keys: disconnect it once.
    panel.test_connect(app, false);
    panel.test_reply(app, Ok(READY));
    panel.test_reply(app, Ok(PREPARED));
    panel.test_reply(
        app,
        Err("Use the Windows account that set up the VPN and disconnect any active session first. Reason: Disconnect the existing VPN first."),
    );
    assert_eq!(panel.test_stage(), Some("LocalStop"));
    panel.test_reply(app, Ok(b"stopped\n"));
    assert_eq!(panel.test_stage(), Some("LocalIdentity"));
    panel.test_reply(app, Err("Reason: Disconnect the existing VPN first."));
    assert!(!panel.test_busy());
}

#[test]
fn vpn_setup_only_and_firewall_removal_report_what_changed() {
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    panel.test_connect(app, true);
    panel.test_reply(app, Ok(READY));
    panel.test_reply(
        app,
        Ok(b"prepared ufw=present apparmor=none other=forward-drop forwarding=on\n"),
    );
    assert!(!panel.test_busy());
    let note = panel.test_messages().1;
    assert!(
        note.starts_with("Gateway prepared: Ufw rules already in place"),
        "{note}"
    );
    assert!(note.contains("drops forwarded traffic"));
    panel.test_connect(app, true);
    panel.test_reply(app, Ok(READY));
    panel.test_reply(app, Ok(b"error UFW\n"));
    assert!(
        panel
            .test_messages()
            .0
            .contains("did not accept HopTerm's rules")
    );
}

#[cfg(windows)]
#[test]
fn windows_tools_refresh_automatically_once_per_version() {
    let mut h = trusted_vpn_harness();
    h.app.run(crate::actions::CommandId::Vpn, &h.ctx);
    h.button("Connect");
    let mut panel = take_vpn(&mut h);
    let app = &h.app;
    panel.test_probe_result(app, b"old");
    assert_eq!(panel.test_stage(), Some("ToolsStop"));
    panel.test_reply(app, Err("nothing to stop"));
    assert_eq!(panel.test_stage(), Some("ToolsInstall"));
    panel.test_reply(app, Ok(b"installed\n"));
    assert_eq!(panel.test_stage(), Some("Check"));
    assert_eq!(
        crate::vpn::Panel::test_tools_for(app).as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    // Already refreshed for this version: an old answer no longer loops.
    panel.test_probe_result(app, b"old");
    assert_eq!(panel.test_stage(), Some("Check"));
    panel.test_set_tools_for(None);
    panel.test_probe_result(app, b"missing");
    assert_eq!(panel.test_stage(), Some("ToolsInstall"));
    panel.test_reply(
        app,
        Err("Could not verify the VPN tools. No files installed."),
    );
    let error = panel.test_messages().0;
    assert!(
        error.starts_with("Couldn't install this PC's VPN tools."),
        "{error}"
    );
    // A cancelled prompt reads as such, in one sentence.
    panel.test_probe_result(app, b"missing");
    panel.test_reply(app, Err("Installation cancelled or incomplete."));
    let error = panel.test_messages().0;
    assert!(
        error.starts_with("Administrator approval was cancelled."),
        "{error}"
    );
    panel.test_probe_result(app, b"current");
    assert_eq!(panel.test_stage(), Some("Check"));
}

#[test]
fn settings_pages_are_reachable_at_minimum_size_and_remember_the_last_page() {
    let mut h = Harness::new();
    h.dimensions = [860., 560.];
    h.app.run(actions::CommandId::Settings, &h.ctx);
    for (page, probe) in [
        ("General", "Automatically update from GitHub"),
        ("Appearance", "High contrast"),
        ("Terminal", "Highlight & scrolling…"),
        ("Security", "Set up master key"),
        ("Sync & backups", "Sync & backups…"),
        ("Shortcuts", "Find in terminal"),
    ] {
        h.activate(page);
        h.button(probe);
        h.button("Done");
    }
    h.activate("Done");
    assert!(h.app.dialog.is_none());
    h.app.run(actions::CommandId::Settings, &h.ctx);
    h.button("Find in terminal");
    h.activate("Sync & backups");
    h.activate("Sync & backups…");
    assert!(matches!(h.app.dialog, Some(Dialog::Sync(_))));
    h.app.dialog = Some(Dialog::Settings);
    h.activate("Terminal");
    h.activate("Highlight & scrolling…");
    assert!(matches!(h.app.dialog, Some(Dialog::TerminalTools(_))));
}

#[test]
fn new_themes_apply_live_persist_locally_and_keep_the_workspace_readable() {
    let mut h = Harness::new();
    h.app.run(actions::CommandId::Settings, &h.ctx);
    h.activate("Appearance");
    let workspace = |h: &Harness| -> Workspace {
        serde_json::from_slice(&std::fs::read(h.dir.path().join("workspace.json")).unwrap())
            .unwrap()
    };
    h.activate("Solarized light");
    assert!(h.app.work.settings.theme == Theme::Paper);
    assert!(workspace(&h).settings.theme == Theme::Paper);
    assert!(!h.ctx.style().visuals.dark_mode);
    assert_eq!(h.ctx.style().visuals.panel_fill, style::color(0xeee8d5));
    h.activate("Polar");
    assert!(workspace(&h).settings.theme == Theme::Midnight);
    assert_eq!(h.ctx.style().visuals.panel_fill, style::color(0x2e3440));
    h.activate("Purple");
    assert_eq!(
        h.ctx.style().visuals.hyperlink_color,
        style::color(0xc2a5ff)
    );
    h.activate("Compact");
    assert!(h.ctx.style().spacing.interact_size.y < 25.);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(h.dir.path().join("appearance.json")).unwrap())
            .unwrap();
    assert_eq!(saved["theme"], "polar");
    assert_eq!(saved["accent"], "purple");
    assert_eq!(saved["density"], "compact");
    assert_eq!(saved["base"], "Midnight");
    // The theme command still flips between light and dark.
    h.activate("Done");
    h.app.run(actions::CommandId::Theme, &h.ctx);
    assert!(h.app.work.settings.theme == Theme::Paper);
    assert_eq!(h.app.appearance.look.theme().id, "light");
    h.app.run(actions::CommandId::Theme, &h.ctx);
    h.app.run(actions::CommandId::Settings, &h.ctx);
    h.activate("Polar");
    let Harness { ctx, app, dir, .. } = h;
    drop(app);
    let reopened = App::open(&ctx, Some(dir.path().to_owned()));
    assert_eq!(reopened.appearance.look.theme().id, "polar");
    assert_eq!(ctx.style().visuals.panel_fill, style::color(0x2e3440));
}

#[test]
fn smart_colors_toggle_in_settings_shares_the_highlight_preference() {
    let mut h = Harness::new();
    assert!(h.app.productivity.smart_colors());
    h.app.run(actions::CommandId::Settings, &h.ctx);
    h.activate("Terminal");
    h.activate("Color errors, warnings, links, addresses and times");
    assert!(!h.app.productivity.smart_colors());
    // Kept beside terminal-tools.json, which HopTerm 1.6.4 must still read.
    let saved = std::fs::read_to_string(h.dir.path().join("terminal-tools.json")).unwrap();
    assert!(!saved.contains("plain"), "{saved}");
    let colors = std::fs::read_to_string(h.dir.path().join("terminal-colors.json")).unwrap();
    assert_eq!(colors, r#"{"plain":true}"#);
    h.activate("Color errors, warnings, links, addresses and times");
    assert!(h.app.productivity.smart_colors());
    let Harness { ctx, app, dir, .. } = h;
    drop(app);
    assert!(
        App::open(&ctx, Some(dir.path().to_owned()))
            .productivity
            .smart_colors()
    );
}

#[test]
fn transfers_show_progress_bytes_speed_and_state() {
    use session::{Direction, Job};
    let mut h = Harness::new();
    const MIB: u64 = 1024 * 1024;
    let start = Instant::now() - std::time::Duration::from_secs(3);
    let job = |id, name: &str, bytes, total, done, error: Option<&str>| {
        let mut rate = crate::transfer_view::Rate::default();
        rate.update(0, start);
        rate.update(bytes / 2, start + std::time::Duration::from_secs(1));
        rate.update(bytes, Instant::now());
        Job {
            id,
            token: None,
            recovery_requested: false,
            cancelling: false,
            checking_partial: false,
            recovery_warning: None,
            direction: Direction::Upload,
            destination: None,
            remote: format!("/srv/{name}"),
            local: name.into(),
            bytes,
            total,
            rate,
            done,
            error: error.map(str::to_owned),
        }
    };
    h.app.tabs[0].files.jobs = vec![
        job(1, "done.bin", 3 * MIB, Some(3 * MIB), true, None),
        job(
            2,
            "failed.bin",
            MIB,
            Some(4 * MIB),
            true,
            Some("Permission denied"),
        ),
        job(3, "queued.bin", 0, Some(MIB), false, None),
        job(4, "big.iso", 512 * MIB, Some(2048 * MIB), false, None),
    ];
    h.app.dialog = Some(Dialog::Transfers);
    h.button("big.iso");
    h.button("Complete");
    h.button("Permission denied");
    h.button("Queued");
    h.button("2 files  ·  512 MiB / 2 GiB  ·  25%");
    let detail = h
        .visible
        .iter()
        .find(|(t, _)| t.starts_with("512 MiB / 2 GiB  ·  25%  ·  "))
        .map(|(t, _)| t.clone())
        .expect("detail line");
    assert!(
        detail.contains("MiB/s") && detail.ends_with(" left"),
        "{detail}"
    );
    h.activate("Close");
}

#[test]
fn existing_upload_asks_replace_and_remembers_the_choice() {
    use crate::upload_prefs::{OnExisting, UploadPrefs};
    let mut h = Harness::new();
    queue_download(&mut h, "unused.log"); // Pins and trusts the tab.
    let src = h.dir.path().join("report.txt");
    std::fs::write(&src, b"new").unwrap();
    let conflict = |h: &mut Harness| {
        let t = &mut h.app.tabs[0];
        let id = t.upload(
            src.clone(),
            "/var/report.txt".into(),
            false,
            &Default::default(),
        );
        let job = t.files.jobs.iter_mut().find(|j| j.id == id).unwrap();
        job.done = true;
        job.error = Some(hopterm_ssh::FILE_EXISTS.into());
        if let Some(token) = job.token.take() {
            h.app.journal.as_ref().unwrap().forget(token).unwrap();
        }
        h.app.tabs[0].files.conflicts.push(id);
        h.app.collect_conflicts();
        id
    };
    let id = conflict(&mut h);
    h.button("Replace existing file?");
    h.button("/var/report.txt");
    h.activate("Replace");
    assert!(h.app.dialog.is_none());
    let jobs = &mut h.app.tabs[0].files.jobs;
    assert!(!jobs.iter().any(|j| j.id == id));
    let retry = jobs.last_mut().unwrap();
    assert!(!retry.done && retry.remote == "/var/report.txt");
    assert_eq!(h.app.upload_prefs.on_existing, OnExisting::Ask);
    retry.done = true;
    if let Some(token) = retry.token.take() {
        h.app.journal.as_ref().unwrap().forget(token).unwrap();
    }

    let id = conflict(&mut h);
    h.activate("Remember my choice");
    h.activate("Skip");
    assert!(h.app.dialog.is_none());
    let skipped = |h: &Harness, id| {
        h.app.tabs[0].files.jobs.iter().any(|j| {
            j.id == id
                && j.error.as_deref() == Some("Skipped. A file with this name already exists.")
        })
    };
    assert!(skipped(&h, id));
    assert_eq!(
        UploadPrefs::open(Some(h.dir.path())).on_existing,
        OnExisting::Skip
    );

    // The remembered choice applies without asking again.
    let id = conflict(&mut h);
    assert!(h.app.dialog.is_none() && skipped(&h, id));
    h.app.dialog = Some(Dialog::Settings);
    h.activate("Ask each time");
    assert_eq!(
        UploadPrefs::open(Some(h.dir.path())).on_existing,
        OnExisting::Ask
    );
}

#[test]
fn reconnecting_resumes_interrupted_uploads_without_asking() {
    let mut h = Harness::new();
    queue_download(&mut h, "unused.log");
    h.app.tabs[0].files.jobs.clear();
    for token in h.app.interrupted().iter().map(|i| i.token) {
        h.app.journal.as_ref().unwrap().forget(token).unwrap();
    }
    let src = h.dir.path().join("big.iso");
    std::fs::write(&src, b"partial").unwrap();
    let t = &mut h.app.tabs[0];
    t.upload(src, "/var/big.iso".into(), false, &Default::default());
    let job = t.files.jobs.last_mut().unwrap();
    job.done = true;
    job.error = Some("Connection lost".into());
    assert_eq!(h.app.interrupted().len(), 1);
    h.app.resume_uploads(0);
    assert!(h.app.interrupted().is_empty());
    let job = h.app.tabs[0].files.jobs.last().unwrap();
    assert!(job.checking_partial && !job.done);
    assert!(h.app.dialog.is_none());
}
