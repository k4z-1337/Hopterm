use super::*;
use alacritty_terminal::{index::Line, vte::ansi::Color};
use egui::{
    Context, Event as UiEvent, ImeEvent, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2,
};

fn inputs(events: Vec<TerminalEvent>) -> Vec<u8> {
    events
        .into_iter()
        .filter_map(|e| {
            if let TerminalEvent::Input(data) = e {
                Some(data)
            } else {
                None
            }
        })
        .flatten()
        .collect()
}

#[test]
fn fragmented_utf8_ansi_and_device_replies() {
    let mut term = Terminal::new(40, 5);
    for byte in "\x1b[38;5;208mCafé 🌱\x1b[0m\r\nOK\x1b[6n".bytes() {
        term.feed(&[byte]);
    }
    assert_eq!(term.visible_text().trim(), "Café 🌱\nOK");
    assert_eq!(term.term.grid()[Line(0)][Column(0)].fg, Color::Indexed(208));
    assert_eq!(inputs(term.drain_events()), b"\x1b[2;3R");
    term.feed(b"\x1b[?1049hhello\x1b[?1049l");
    assert_eq!(term.visible_text().trim(), "Café 🌱\nOK");
}

#[test]
fn handles_cwd_with_or_without_host_and_discards_stale_hints() {
    let mut term = Terminal::new(40, 5);
    for b in b"before\x1b]7;file:///srv/two%20words\x1b\\after" {
        term.feed(&[*b]);
    }
    assert!(
        matches!(term.drain_events().as_slice(), [TerminalEvent::Cwd{host, path}] if host.is_empty() && path == "/srv/two words")
    );
    term.feed(b"\x1b]7;file://Build/tmp\x07\x1b]7;file://Build/tmp/%C3%A9\x07");
    assert!(
        matches!(term.drain_events().as_slice(), [TerminalEvent::Cwd{host, path}] if host == "build" && path == "/tmp/é")
    );
    assert_eq!(term.visible_text().trim(), "beforeafter");
}

#[test]
fn clipboard_requests_are_opt_in_write_only_and_do_not_replace_a_preview() {
    let mut t = Terminal::new(40, 5);
    let request = b"\x1b]52;c;SGVsbG8=\x07";
    t.feed(request);
    assert!(t.clipboard_offer().is_none());
    t.allow_clipboard_requests(true);
    for bad in ["c;?", "c;", "c;invalid%", "c;AA==", "c;4oCu", "p;SGVsbG8="] {
        t.feed(format!("\x1b]52;{bad}\x07").as_bytes());
        assert!(t.clipboard_offer().is_none());
    }
    t.feed(b"\x1b]52;c;");
    t.feed(&[b'A'; 6000]);
    t.feed(b"\x07");
    assert!(t.clipboard_offer().is_none());
    for b in request {
        t.feed(&[*b]);
    }
    assert!(t.announce_offer());
    assert!(!t.announce_offer());
    t.feed(b"\x1b]52;;V29ybGQ\x1b\\");
    assert_eq!(t.clipboard_offer(), Some("Hello"));
    t.discard_offer();
    t.feed(b"\x1b]52;;V29ybGQ\x1b\\");
    assert_eq!(t.clipboard_offer(), Some("World"));
    t.allow_clipboard_requests(false);
    assert!(t.clipboard_offer().is_none());
    assert!(t.drain_events().is_empty());
}

#[test]
fn rejects_malformed_unsafe_and_unbounded_osc() {
    let mut term = Terminal::new(40, 5);
    for path in [
        "https://site/",
        "file://box/../x",
        "file://box/a%00",
        "file://evil@box/",
        "file://host/%zz",
        "file:///bad%1b",
    ] {
        term.feed(format!("\x1b]7;{path}\x07").as_bytes());
    }
    term.feed(b"\x1b]52;c;SGVsbG8=\x07\x1b]52;c;?\x07");
    term.feed(b"\x1b]7;file:///long");
    term.feed(&[b'a'; 16384]);
    term.feed(b"\x07recovered");
    assert!(term.drain_events().is_empty());
    assert_eq!(term.visible_text().trim(), "recovered");
}

#[test]
fn paste_requires_review_and_never_injects_escape_sequences() {
    let mut term = Terminal::new(40, 5);
    term.feed(b"\x1b[?2004h");
    term.paste("hello");
    assert_eq!(inputs(term.drain_events()), b"\x1b[200~hello\x1b[201~");
    term.paste("one\r\ntwo\n");
    assert!(matches!(term.review.take(), Some(input::Review::Confirm(text)) if text == "one\ntwo"));
    for text in ["\x1b[201~malicious", "\u{202e}text", &"x".repeat(65537)] {
        term.paste(text);
        assert!(matches!(term.review.take(), Some(input::Review::Reject(_))));
    }
    assert!(term.drain_events().is_empty());
}

#[test]
fn scrollback_preserves_history_until_typing() {
    let mut term = Terminal::new(20, 2);
    term.feed(b"old\r\nnew\r\nlatest");
    assert_eq!(term.visible_text(), "new\nlatest");
    term.term.scroll_display(Scroll::Top);
    assert_eq!(term.visible_text(), "old\nnew");
    term.paste("x");
    assert_eq!(term.visible_text(), "new\nlatest");
}

fn frame(
    ctx: &Context,
    terminal: &mut Terminal,
    events: Vec<UiEvent>,
    enabled: bool,
) -> Vec<TerminalEvent> {
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 320.0))),
        events,
        ..RawInput::default()
    };
    let mut output = Vec::new();
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            if !enabled {
                ui.disable();
            }
            output.extend(terminal.show(ui));
        });
    });
    output
}

fn key(key: Key, modifiers: Modifiers) -> UiEvent {
    UiEvent::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn widget_resizes_routes_keys_and_blocks_input_behind_a_modal() {
    let ctx = Context::default();
    let mut terminal = Terminal::new(4, 2);
    terminal.request_focus();
    let events = frame(&ctx, &mut terminal, vec![], true);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TerminalEvent::Resize{cols,rows} if *cols>10 && *rows>3))
    );
    terminal.feed(b"\x1b[?1h");
    let events = vec![
        UiEvent::Text("echo".into()),
        UiEvent::Ime(ImeEvent::Commit("é".into())),
        key(Key::ArrowLeft, Modifiers::NONE),
        key(Key::A, Modifiers::CTRL),
        key(Key::Enter, Modifiers::NONE),
    ];
    assert_eq!(
        inputs(frame(&ctx, &mut terminal, events, true)),
        "echoé\x1bOD\x01\r".as_bytes()
    );
    let events = vec![
        UiEvent::Text("hidden".into()),
        UiEvent::Paste("hidden".into()),
        key(Key::Enter, Modifiers::NONE),
    ];
    assert!(inputs(frame(&ctx, &mut terminal, events, false)).is_empty());
}

#[test]
fn search_selects_literal_scrollback_matches_without_sending_to_the_shell() {
    let ctx = Context::default();
    let mut term = Terminal::new(80, 24);
    term.request_focus();
    frame(&ctx, &mut term, vec![], true);
    term.feed(b"[a.1] first\r\n[aX1] not literal\r\n");
    for i in 0..40 {
        if i == 20 {
            term.feed(b"[a.1] middle\r\n");
        }
        term.feed(b"row\r\n");
    }
    term.feed(b"[a.1] second");
    let run = |t: &mut Terminal, events| {
        assert!(inputs(frame(&ctx, t, events, true)).is_empty());
    };
    run(
        &mut term,
        vec![key(Key::F, Modifiers::CTRL | Modifiers::SHIFT)],
    );
    assert!(term.search.is_some());
    run(&mut term, vec![]);
    run(&mut term, vec![UiEvent::Text("[a.1]".into())]);
    run(&mut term, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(term.selected_text().as_deref(), Some("[a.1]"));
    assert!(term.visible_text().contains("second"));
    run(&mut term, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(term.visible_text().contains("middle"));
    run(&mut term, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(term.visible_text().contains("first"));
    run(&mut term, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(term.visible_text().contains("second"));
    run(&mut term, vec![key(Key::Enter, Modifiers::SHIFT)]);
    assert!(term.visible_text().contains("first"));
    run(&mut term, vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(term.search.is_none());
    assert_eq!(
        inputs(frame(
            &ctx,
            &mut term,
            vec![UiEvent::Text("x".into())],
            true
        )),
        b"x"
    );
}

#[test]
fn pointer_drag_selects_visible_cells() {
    let ctx = Context::default();
    let mut term = Terminal::new(80, 24);
    term.feed(b"hello, world");
    frame(&ctx, &mut term, vec![], true);
    let start = pos2(9., 15.);
    let end = start + vec2(term.cell.x * 5., 0.);
    let button = |pos, pressed| UiEvent::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    frame(
        &ctx,
        &mut term,
        vec![UiEvent::PointerMoved(start), button(start, true)],
        true,
    );
    frame(&ctx, &mut term, vec![UiEvent::PointerMoved(end)], true);
    frame(&ctx, &mut term, vec![button(end, false)], true);
    assert_eq!(term.selected_text().as_deref(), Some("hello"));
    assert!(inputs(frame(&ctx, &mut term, vec![UiEvent::Copy], true)).is_empty());
}
