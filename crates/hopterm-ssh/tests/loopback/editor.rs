use super::*;
use hopterm_ssh::{FileAction, FileReply, FileSnapshot, MAX_TEXT_BYTES};

const APP: &str = "/srv/app";
const NAME: &str = "New file λ.txt";

fn tool(session: &Session, action: FileAction) -> Result<FileReply, &'static str> {
    let (cmd, rx) = action.request();
    session.tx.send(cmd).unwrap();
    rx.recv_timeout(Duration::from_secs(15))
        .expect("Missing editor response")
}

fn inspect(session: &Session, name: &str, read_text: bool) -> FileSnapshot {
    session.tx.send(Command::List(APP.into())).unwrap();
    let Event::Directory { entries, .. } = until(session, |e| matches!(e, Event::Directory { .. }))
    else {
        unreachable!()
    };
    let entry = entries.into_iter().find(|e| e.name == name).unwrap();
    let FileReply::Inspected(file) = tool(
        session,
        FileAction::Inspect {
            parent: APP.into(),
            entry,
            read_text,
        },
    )
    .unwrap() else {
        unreachable!()
    };
    file
}

fn create(text: &str) -> FileAction {
    FileAction::Create {
        parent: APP.into(),
        name: NAME.into(),
        text: text.to_owned().into(),
    }
}

fn save(file: &FileSnapshot, text: &str) -> FileAction {
    FileAction::Save {
        file: file.clone(),
        text: text.to_owned().into(),
    }
}

#[test]
#[ignore = "requires a disposable local AsyncSSH server"]
fn edit_save_reopen_and_detect_same_size_conflict() {
    let server = Server::with_fault(false, "editor,short-read").0;
    let session = server.pinned(false);
    let body = "αβγ\r\n".repeat(12003);
    tool(&session, create(&body)).unwrap();
    assert!(tool(&session, create("never clobber")).is_err());
    let doc = inspect(&session, NAME, true);
    assert_eq!(doc.text(), Some(body.as_str()));
    assert_eq!(doc.permissions(), 0o600);
    let modified = body.replace('α', "δ");
    tool(&session, save(&doc, &modified)).unwrap();
    assert!(tool(&session, save(&doc, "stale")).is_err());
    assert_eq!(
        inspect(&session, NAME, true).text(),
        Some(modified.as_str())
    );
    let files = list(&session, APP);
    assert!(files.iter().all(|s| !s.starts_with(".hopterm-")));
}

#[test]
#[ignore = "requires a disposable local AsyncSSH server"]
fn refused_replace_keeps_original_and_rejects_invalid_text() {
    let server = Server::with_fault(false, "editor,deny-replace").0;
    let session = server.pinned(false);
    assert!(tool(&session, create("bad\0text")).is_err());
    assert!(tool(&session, create(&"x".repeat(MAX_TEXT_BYTES + 1))).is_err());
    let doc = inspect(&session, "config.toml", true);
    assert!(tool(&session, save(&doc, "no")).is_err());
    assert_eq!(inspect(&session, "config.toml", true).text(), doc.text());
    assert!(
        list(&session, APP)
            .iter()
            .all(|s| !s.starts_with(".hopterm-"))
    );
    tool(&session, save(&doc, "updated")).unwrap();
    let saved = inspect(&session, "config.toml", true);
    assert_eq!(saved.permissions(), doc.permissions());
    assert_eq!(saved.text(), Some("updated"));
}

#[test]
#[ignore = "requires a disposable local AsyncSSH server"]
fn permission_review_is_session_bound_and_delete_is_nonrecursive() {
    let server = Server::with_fault(false, "editor").0;
    let session = server.pinned(false);
    let other = server.pinned(false);
    tool(&session, create("private")).unwrap();
    let doc = inspect(&session, NAME, false);
    assert!(tool(&other, FileAction::Delete(doc.clone())).is_err());
    assert!(
        tool(
            &session,
            FileAction::Permissions {
                file: doc.clone(),
                mode: 0o4755
            }
        )
        .is_err()
    );
    tool(
        &session,
        FileAction::Permissions {
            file: doc.clone(),
            mode: 0o640,
        },
    )
    .unwrap();
    assert!(tool(&session, FileAction::Delete(doc)).is_err());
    let updated = inspect(&session, NAME, false);
    assert_eq!(updated.permissions(), 0o640);
    tool(&session, FileAction::Delete(updated)).unwrap();
    let logs = inspect(&session, "logs", false);
    assert!(tool(&session, FileAction::Delete(logs)).is_err());
    let empty = inspect(&session, "backups", false);
    tool(&session, FileAction::Delete(empty)).unwrap();
    let files = list(&session, APP);
    assert!(files.iter().any(|s| s == "logs"));
    assert!(files.iter().all(|s| s != "backups" && s != NAME));
}
