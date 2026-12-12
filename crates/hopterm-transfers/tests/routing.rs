use hopterm_transfers::{Connection, Explorer, Focus, Gesture, Offer, Rejected};
use std::path::PathBuf;

fn ssh() -> Connection {
    Connection {
        session_id: 7,
        generation: 1,
        account: "mira".into(),
        host: "atlas".into(),
        port: 22,
        host_key_sha256: [9; 32],
    }
}

fn files() -> Explorer {
    Explorer::new(ssh(), "/home/mira").unwrap()
}

fn local(relative: &str) -> PathBuf {
    let base = if cfg!(windows) { r"C:\work" } else { "/work" };
    PathBuf::from(base).join(relative)
}

fn copy() -> Offer {
    Offer::NativeFiles(vec![local("zéro byte"), local("文件")])
}

#[test]
fn default_follow_can_pin_browse_and_resume() {
    let mut panel = files();
    assert!(panel.follows_terminal());
    assert!(panel.verified_cwd(&ssh(), 1, "/app"));
    panel.set_follow(false);
    assert!(panel.verified_cwd(&ssh(), 3, "/current"));
    assert!(!panel.verified_cwd(&ssh(), 2, "/late"));
    assert_eq!(panel.destination().directory, "/app");
    panel.set_follow(true);
    assert_eq!(panel.destination().directory, "/current");
    panel.browse("/manual").unwrap();
    assert!(!panel.follows_terminal());
    assert!(panel.verified_cwd(&ssh(), 4, "/terminal"));
    assert_eq!(panel.destination().directory, "/manual");
    panel.set_follow(true);
    assert_eq!(panel.destination().directory, "/terminal");
}

#[test]
fn invalid_folders_cannot_replace_the_pin_or_last_verified_folder() {
    let mut panel = files();
    panel.verified_cwd(&ssh(), 3, "/ok");
    panel.browse("/pin").unwrap();
    for bad in [
        "", "tmp", "//host", "/a/../b", "/.", "/a//b", "/x\\y", "/x\0", "/x\n",
    ] {
        assert!(!panel.verified_cwd(&ssh(), 4, bad));
        assert_eq!(panel.browse(bad), Err(Rejected::InvalidDirectory));
    }
    assert_eq!(panel.destination().directory, "/pin");
    panel.set_follow(true);
    assert_eq!(panel.destination().directory, "/ok");
}

#[test]
fn other_connections_cannot_steer_the_explorer_or_receive_its_upload() {
    let mut panel = files();
    for other in [
        Connection {
            session_id: 8,
            ..ssh()
        },
        Connection {
            generation: 2,
            ..ssh()
        },
        Connection {
            host: "other".into(),
            ..ssh()
        },
        Connection {
            account: "other".into(),
            ..ssh()
        },
        Connection {
            port: 2222,
            ..ssh()
        },
        Connection {
            host_key_sha256: [0; 32],
            ..ssh()
        },
    ] {
        assert!(!panel.verified_cwd(&other, 1, "/foreign"));
        let pending = panel.begin(Gesture::Chooser, Focus::Other).unwrap();
        let current = Explorer::new(other, "/home/mira").unwrap();
        assert_eq!(
            pending.finish(&current, Focus::Files, copy()).err(),
            Some(Rejected::StaleDestination)
        );
    }
}

#[test]
fn round_trip_navigation_and_tab_switch_cancel_pending_gestures() {
    let mut panel = files();
    for gesture in [Gesture::Chooser, Gesture::Drop(None), Gesture::Paste] {
        let pending = panel.begin(gesture, Focus::Files).unwrap();
        panel.browse("/elsewhere").unwrap();
        panel.browse("/home/mira").unwrap();
        assert_eq!(
            pending.finish(&panel, Focus::Files, copy()).err(),
            Some(Rejected::StaleDestination)
        );
    }
    let pending = panel.begin(Gesture::Paste, Focus::Files).unwrap();
    panel.cancel_pending();
    assert_eq!(
        pending.finish(&panel, Focus::Files, copy()).err(),
        Some(Rejected::StaleDestination)
    );
}

#[test]
fn dropped_batch_keeps_its_shown_destination_after_navigation() {
    let mut panel = files();
    panel.verified_cwd(&ssh(), 1, "/");
    let pending = panel
        .begin(Gesture::Drop(Some("public")), Focus::Terminal)
        .unwrap();
    assert_eq!(pending.destination().directory, "/public");
    let batch = pending.finish(&panel, Focus::Files, copy()).unwrap();
    panel.verified_cwd(&ssh(), 2, "/other");
    assert_eq!(batch.destination().connection, ssh());
    assert_eq!(batch.items()[0].remote, "/public/zéro byte");
    assert_eq!(batch.items()[1].remote, "/public/文件");
    assert_eq!(batch.items()[0].local, local("zéro byte"));
}

#[test]
fn paste_requires_file_list_focus_before_and_after_clipboard_read() {
    let panel = files();
    for focus in [Focus::Terminal, Focus::Other] {
        assert_eq!(
            panel.begin(Gesture::Paste, focus).err(),
            Some(Rejected::NotFocused)
        );
        let pending = panel.begin(Gesture::Paste, Focus::Files).unwrap();
        assert_eq!(
            pending.finish(&panel, focus, copy()).err(),
            Some(Rejected::NotFocused)
        );
    }
}

#[test]
fn only_native_copy_offers_can_form_a_plan() {
    let panel = files();
    for offer in [Offer::Text, Offer::UriList, Offer::MoveOnly] {
        let pending = panel.begin(Gesture::Paste, Focus::Files).unwrap();
        assert_eq!(
            pending.finish(&panel, Focus::Files, offer).err(),
            Some(Rejected::UnsupportedOffer)
        );
    }
    let pending = panel.begin(Gesture::Chooser, Focus::Other).unwrap();
    assert_eq!(
        pending
            .finish(&panel, Focus::Other, copy())
            .unwrap()
            .items()
            .len(),
        2
    );
}

#[test]
fn reject_traversal_ambiguous_names_and_bad_batches_atomically() {
    let panel = files();
    for folder in ["", ".", "..", "foo/bar", "/etc", "x\\y", "x\0"] {
        assert_eq!(
            panel.begin(Gesture::Drop(Some(folder)), Focus::Files).err(),
            Some(Rejected::InvalidName)
        );
    }
    let rejected = |paths| {
        panel
            .begin(Gesture::Chooser, Focus::Other)
            .unwrap()
            .finish(&panel, Focus::Other, Offer::NativeFiles(paths))
            .err()
    };
    assert_eq!(rejected(vec![]), Some(Rejected::EmptySelection));
    assert_eq!(
        rejected(vec![local("a/log"), local("b/log")]),
        Some(Rejected::DuplicateName)
    );
    for path in [
        local("../x"),
        local("x\0"),
        "relative".into(),
        "file:///etc/passwd".into(),
    ] {
        assert_eq!(
            rejected(vec![local("good"), path]),
            Some(Rejected::InvalidLocalPath)
        );
    }
}
