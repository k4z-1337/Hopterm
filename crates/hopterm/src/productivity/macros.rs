//! Saved text and dispatch are intentionally separate. Never persist the set
//! of targets or send on load, connect, keyboard focus or workspace restore.
use super::{message, session_text};
use crate::{App, Tab, model::Result, style::*};
use egui::{ComboBox, Label, ScrollArea, TextEdit, Ui};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zeroize::Zeroize;

const MAX_MACROS: usize = 64;
const LIMIT: usize = 16 * 1024;
const CHANGED: &str = "A selected tab changed or disconnected. Review the targets again.";

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Script {
    name: String,
    text: String,
}

impl Drop for Script {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn valid_input(text: &str) -> Result<()> {
    if text.trim().is_empty() || text.len() > LIMIT || text.lines().count() > 256 {
        return Err("Enter up to 256 lines of text, no more than 16 KiB.");
    }
    if text.ends_with('\n') {
        return Err("Remove the final line break. Use the Enter option below instead.");
    }
    if text.chars().any(|c| c != '\n' && unsafe_char(c)) {
        return Err("Remove tabs, hidden controls and direction changes before sending.");
    }
    Ok(())
}

pub(super) fn check_library(items: &[Script]) -> Result<()> {
    if items.len() > MAX_MACROS {
        return Err("Save up to 64 macros.");
    }
    let mut names = BTreeSet::new();
    for item in items {
        if item.name.trim().is_empty() || item.name.len() > 80 || item.name.chars().any(unsafe_char)
        {
            return Err("Give the macro a name of up to 80 UTF-8 bytes.");
        }
        if !names.insert(item.name.trim().to_lowercase()) {
            return Err("Another macro uses that name.");
        }
        valid_input(&item.text)?;
    }
    Ok(())
}

#[derive(PartialEq, Eq, Clone)]
struct Target {
    id: u64,
    label: String,
    key: Option<String>,
}

impl Target {
    fn capture(app: &App, tab: &Tab) -> Option<Self> {
        let label = session_text(tab);
        (tab.macro_ready()
            && !label.chars().any(unsafe_char)
            && (tab.profile.is_none() || tab.trusted(&app.work)))
        .then(|| Self {
            id: tab.id,
            label,
            key: tab.key.clone(),
        })
    }

    fn locate(&self, app: &App) -> Result<usize> {
        app.tabs
            .iter()
            .position(|tab| tab.id == self.id && Self::capture(app, tab).as_ref() == Some(self))
            .ok_or(CHANGED)
    }
}

struct Review {
    targets: Vec<Target>,
    body: Script,
    enter: bool,
}

impl Review {
    fn prepare(app: &App, ids: &BTreeSet<u64>, body: &Script, enter: bool) -> Result<Self> {
        valid_input(&body.text)?;
        if ids.is_empty() || ids.len() > 64 {
            return Err("Choose between one and 64 live terminals.");
        }
        let targets: Vec<_> = app
            .tabs
            .iter()
            .filter(|t| ids.contains(&t.id))
            .filter_map(|t| Target::capture(app, t))
            .collect();
        if targets.len() != ids.len() {
            return Err(CHANGED);
        }
        Ok(Self {
            targets,
            body: body.clone(),
            enter,
        })
    }

    fn queue(&self, app: &mut App) -> Result<String> {
        let indices: Vec<_> = self
            .targets
            .iter()
            .map(|target| target.locate(app))
            .collect::<Result<_>>()?;
        let input = encode(&self.body.text, self.enter)?;
        let mut sent = 0;
        for i in indices {
            if !app.tabs[i].enqueue_macro(&input) {
                return Ok(format!(
                    "Queued {sent} of {}. Stopped at tab #{}. Check each shell before retrying.",
                    self.targets.len(),
                    app.tabs[i].id
                ));
            }
            sent += 1;
        }
        Ok(if sent == 1 {
            format!("Input queued for tab #{}.", self.targets[0].id)
        } else {
            format!("Input queued for {sent} tabs. No further typing will be shared.")
        })
    }
}

fn encode(text: &str, enter: bool) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    valid_input(text)?;
    let mut bytes = zeroize::Zeroizing::new(text.replace('\n', "\r").into_bytes());
    if enter {
        bytes.push(b'\r');
    }
    Ok(bytes)
}

#[derive(Default)]
pub struct Composer {
    draft: Script,
    selected: Option<usize>,
    enter: bool,
    targets: BTreeSet<u64>,
    review: Option<Review>,
    error: Option<&'static str>,
    saved: bool,
    deleting: bool,
    acknowledged: bool,
}

impl Composer {
    pub fn new(app: &App, tab: &Tab) -> Self {
        let mut state = Self::default();
        if Target::capture(app, tab).is_some() {
            state.targets.insert(tab.id);
        }
        state
    }

    fn select(&mut self, app: &App, index: Option<usize>) {
        self.selected = index;
        self.draft = index
            .map(|i| app.productivity.library.macros[i].clone())
            .unwrap_or_default();
        self.error = None;
        self.saved = false;
        self.enter = false;
        self.deleting = false;
    }

    fn save(&mut self, app: &mut App) -> Result<()> {
        let mut library = app.productivity.library.clone();
        self.draft.name = self.draft.name.trim().to_owned();
        let i = if let Some(i) = self.selected {
            library.macros[i] = self.draft.clone();
            i
        } else {
            library.macros.push(self.draft.clone());
            library.macros.len() - 1
        };
        app.productivity.commit(library)?;
        self.selected = Some(i);
        self.saved = true;
        Ok(())
    }

    fn editor(&mut self, ui: &mut Ui, app: &mut App) {
        let mut index = self.selected;
        ui.horizontal(|ui| {
            let macros = &app.productivity.library.macros;
            ComboBox::from_id_salt("macros")
                .width(180.)
                .selected_text(
                    self.selected
                        .map_or("New text", |i| macros[i].name.as_str()),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut index, None, "New text");
                    for (i, item) in macros.iter().enumerate() {
                        ui.selectable_value(&mut index, Some(i), &item.name);
                    }
                });
            if index != self.selected {
                self.select(app, index);
            }
            if ui
                .add(
                    TextEdit::singleline(&mut self.draft.name)
                        .hint_text("Macro name")
                        .desired_width(164.)
                        .char_limit(80),
                )
                .changed()
            {
                self.saved = false;
            }
            if action_button(ui, "Save", Icon::Save)
                .on_hover_text("Save a local plain text macro")
                .clicked()
            {
                self.error = self.save(app).err();
            }
            if self.selected.is_some() && action_button(ui, "Delete", Icon::Trash).clicked() {
                self.deleting = true;
            }
        });
        if self.deleting
            && let Some(i) = self.selected
        {
            ui.horizontal_wrapped(|ui| {
                ui.label("Delete this saved macro?");
                if ui.add(ActionButton::new("Keep")).clicked() {
                    self.deleting = false;
                }
                if danger(ui, "Delete macro").clicked() {
                    let mut library = app.productivity.library.clone();
                    library.macros.remove(i);
                    match app.productivity.commit(library) {
                        Ok(()) => self.select(app, None),
                        Err(e) => self.error = Some(e),
                    }
                }
            });
        }
        if self.saved {
            ui.colored_label(accent(ui), "Saved on this computer.");
        } else {
            ui.weak("Save stores plain text on this computer. Keep passwords out of macros.");
        }
        ScrollArea::vertical()
            .id_salt("macro-text")
            .max_height(110.)
            .show(ui, |ui| {
                if ui
                    .add(
                        TextEdit::multiline(&mut self.draft.text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("Type once for the selected tabs, or choose a saved macro")
                            .char_limit(LIMIT),
                    )
                    .changed()
                {
                    self.saved = false;
                    self.error = None;
                }
            });
        ui.checkbox(&mut self.enter, "Press Enter after the last line");
        if self.draft.text.contains('\n') {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Each line break sends Enter. Earlier lines can run immediately.",
            );
        }
    }

    fn refresh_targets(&mut self, app: &App) {
        // A reconnect replaces a tab's ID. Never transfer its selection to
        // the new session, or leave an invisible selection in the editor.
        let before = self.targets.len();
        if let Some(review) = &self.review {
            for target in &review.targets {
                if target.locate(app).is_err() {
                    self.targets.remove(&target.id);
                }
            }
        } else {
            self.targets.retain(|id| {
                app.tabs
                    .iter()
                    .any(|tab| tab.id == *id && Target::capture(app, tab).is_some())
            });
        }
        if self.targets.len() != before {
            self.acknowledged = false;
            self.error = Some(CHANGED);
        }
    }

    fn targets(&mut self, ui: &mut Ui, app: &App) {
        ui.horizontal(|ui| {
            ui.strong("Send to");
            ui.weak(format!("{} selected", self.targets.len()));
            if ui.add(ActionButton::new("Clear")).clicked() {
                self.targets.clear()
            }
        });
        ScrollArea::vertical()
            .id_salt("broadcast-targets")
            .max_height(105.)
            .show(ui, |ui| {
                for tab in app.tabs.iter().filter(|tab| !tab.files_only) {
                    let mut selected = self.targets.contains(&tab.id);
                    let ready = Target::capture(app, tab).is_some();
                    let label = session_text(tab);
                    if ui
                        .add_enabled(ready || selected, egui::Checkbox::new(&mut selected, label))
                        .changed()
                    {
                        if selected {
                            self.targets.insert(tab.id);
                        } else {
                            self.targets.remove(&tab.id);
                        }
                        self.error = None;
                    }
                }
            });
    }

    fn confirm(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let review = self.review.as_ref().unwrap();
        let n = review.targets.len();
        let expired = self.targets.len() != n;
        ui.heading(if n == 1 {
            "Review terminal input"
        } else {
            "Review broadcast"
        });
        ui.weak("Only send when these shells are waiting for a command.");
        ScrollArea::vertical()
            .id_salt("review-targets")
            .max_height(110.)
            .show(ui, |ui| {
                for target in &review.targets {
                    let text = egui::RichText::new(&target.label);
                    let text = if self.targets.contains(&target.id) {
                        text
                    } else {
                        text.strikethrough()
                    };
                    ui.add(Label::new(text).wrap());
                }
            });
        rule(ui);
        ScrollArea::vertical()
            .id_salt("review-macro")
            .max_height(160.)
            .show(ui, |ui| {
                ui.monospace(&review.body.text);
            });
        let enters = review.body.text.matches('\n').count() + usize::from(review.enter);
        if enters == 0 {
            ui.label("Text only. No Enter key will be sent.");
        } else {
            let last = if review.enter {
                "also receives Enter"
            } else {
                "stays unsubmitted"
            };
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("{enters} Enter key(s) per tab. The last line {last}."),
            );
        }
        let needs_check = n > 1 || enters > 0;
        if needs_check && !expired {
            ui.checkbox(
                &mut self.acknowledged,
                "I checked the input and the destination tabs.",
            );
        }
        message(ui, self.error);
        let mut back = false;
        let send = ui
            .horizontal(|ui| {
                back = action_button(ui, "Back", Icon::Back).clicked();
                let text = if n == 1 {
                    "Send once".into()
                } else {
                    format!("Send once to {n} tabs")
                };
                ui.add_enabled(
                    !expired && (!needs_check || self.acknowledged),
                    ActionButton::primary(&text).with_icon(Icon::Play),
                )
                .clicked()
            })
            .inner;
        if send {
            match review.queue(app) {
                Ok(text) => {
                    app.tell(text);
                    return true;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if back {
            self.review = None;
            self.error = None;
        }
        false
    }

    pub fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        self.refresh_targets(app);
        if self.review.is_some() {
            return self.confirm(ui, app);
        }
        ui.heading("Macros & broadcast");
        self.editor(ui, app);
        rule(ui);
        self.targets(ui, app);
        message(ui, self.error);
        ui.horizontal(|ui| {
            let close = ui.add(ActionButton::new("Cancel")).clicked();
            if ui
                .add_enabled(
                    !self.targets.is_empty() && !self.draft.text.trim().is_empty(),
                    ActionButton::primary("Review input…").with_icon(Icon::Next),
                )
                .clicked()
            {
                self.acknowledged = false;
                match Review::prepare(app, &self.targets, &self.draft, self.enter) {
                    Ok(review) => {
                        self.review = Some(review);
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            close
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::productivity::Tools;

    #[test]
    fn vanished_targets_expire_approval_and_cannot_become_hidden_selections() {
        let ctx = egui::Context::default();
        let app = App::open(&ctx, None);
        let mut composer = Composer {
            targets: BTreeSet::from([42]),
            review: Some(Review {
                targets: vec![Target {
                    id: 42,
                    label: "#42   Test shell".into(),
                    key: None,
                }],
                body: Script::default(),
                enter: false,
            }),
            acknowledged: true,
            ..Default::default()
        };
        composer.refresh_targets(&app);
        assert!(!composer.acknowledged);
        assert!(composer.targets.is_empty());
        assert_eq!(composer.error, Some(CHANGED));

        // A reconnect can also happen before opening the review.
        composer.review = None;
        composer.targets.insert(42);
        composer.refresh_targets(&app);
        assert!(composer.targets.is_empty());
    }

    #[track_caller]
    fn wait_until(ctx: &egui::Context, app: &mut App, ready: impl Fn(&App) -> bool) {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        loop {
            for t in &mut app.tabs {
                t.poll(ctx);
            }
            if ready(app) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    #[ignore = "requires HOPTERM_TEST_PYTHON with AsyncSSH"]
    fn broadcast_rechecks_targets_before_queuing_any_input() {
        use std::{
            io::{BufRead, BufReader},
            path::Path,
            process::{Command, Stdio},
        };
        let secret = uuid::Uuid::new_v4().to_string();
        let mut server = Command::new(std::env::var_os("HOPTERM_TEST_PYTHON").unwrap())
            .args(["-u", "-W", "ignore"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-smoke.py"))
            .env("HOPTERM_TEST_PASSWORD", &secret)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut info = String::new();
        BufReader::new(server.stdout.take().unwrap())
            .read_line(&mut info)
            .unwrap();
        let details: serde_json::Value = serde_json::from_str(&info).unwrap();
        let ctx = egui::Context::default();
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::open(&ctx, Some(temp.path().to_owned()));
        for id in 1..=3 {
            let mut profile = crate::Profile::default();
            profile.address.host = "127.0.0.1".into();
            profile.address.name = format!("session {id}");
            profile.address.user = "mira".into();
            profile.address.method = crate::model::Method::Password;
            profile.address.port = details["port"].as_u64().unwrap().try_into().unwrap();
            let key = details["fingerprint"].as_str().unwrap().to_owned();
            app.work
                .trust
                .insert(profile.address.endpoint(), key.clone());
            app.add(Tab::ssh(
                id,
                profile,
                Some(key),
                crate::Auth::Password(secret.clone()),
                None,
                None,
            ));
        }
        let wait_for = |app: &mut App, want: &str, count: usize| {
            wait_until(&ctx, app, |app| {
                app.tabs
                    .iter()
                    .filter(|t| t.terminal.visible_text().contains(want))
                    .count()
                    >= count
            });
        };
        wait_for(&mut app, "/srv/app", 3);
        let compose = |message: &str| Script {
            name: String::new(),
            text: format!("echo {message}"),
        };
        let ids = BTreeSet::from([1, 3]);
        app.tabs[2].files_only = true;
        assert!(Review::prepare(&app, &ids, &compose("blocked"), true).is_err());
        app.tabs[2].files_only = false;
        let blocked = Review::prepare(&app, &ids, &compose("stale"), true).unwrap();
        app.tabs[2].key = None;
        assert_eq!(blocked.queue(&mut app), Err(CHANGED));
        app.tabs[2].key = app.tabs[0].key.clone();
        let send = Review::prepare(&app, &ids, &compose("broadcast-ok"), true).unwrap();
        app.tabs.swap(0, 1);
        send.queue(&mut app).unwrap();
        wait_for(&mut app, "broadcast-ok", 2);
        for tab in &app.tabs {
            let text = tab.terminal.visible_text();
            assert!(!text.contains("stale"));
            assert_eq!(text.contains("broadcast-ok"), ids.contains(&tab.id));
        }
        mixed_split_reconnect(&ctx, &mut app, secret);
        drop(app);
        drop(server.stdin.take());
        assert!(server.wait().unwrap().success());
    }

    fn mixed_split_reconnect(ctx: &egui::Context, app: &mut App, secret: String) {
        // Only shell built-ins. Avoid user startup scripts and history files.
        #[cfg(windows)]
        let (path, args) = (
            std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
            vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-NoExit".into(),
                "-Command".into(),
                "Remove-Module PSReadLine -ErrorAction SilentlyContinue".into(),
            ],
        );
        #[cfg(unix)]
        let (path, args) = (
            std::path::PathBuf::from("/bin/bash"),
            vec![
                "--noprofile".into(),
                "--norc".into(),
                "+o".into(),
                "history".into(),
                "-i".into(),
            ],
        );
        let local = crate::clients::Program {
            name: "Local test".into(),
            path,
            args,
        };
        app.add(Tab::client(4, ctx, local));
        app.tabs.swap(0, 3);
        app.select(0);
        app.split = Some(1);
        let line =
            |t: &Tab, value: &str| t.terminal.visible_text().lines().any(|s| s.trim() == value);
        wait_until(ctx, app, |a| {
            !a.tabs[0].terminal.visible_text().trim().is_empty()
        });
        assert!(app.tabs[0].enqueue_macro(b"echo local-ready\r"));
        wait_until(ctx, app, |a| line(&a.tabs[0], "local-ready"));

        let mut composer = Composer::new(app, &app.tabs[0]);
        let old = app.tabs[1].id;
        composer.targets.insert(old);
        composer.draft.text = "echo expired-input".into();
        composer.review =
            Some(Review::prepare(app, &composer.targets, &composer.draft, true).unwrap());
        composer.acknowledged = true;

        // Reconnect in the same slot with the same account, key and display
        // name. A new session must never inherit the previous approval.
        let profile = app.tabs[1].profile.clone().unwrap();
        assert!(app.tabs[1].enqueue_macro(b"exit\r"));
        wait_until(ctx, app, |a| a.tabs[1].state == crate::State::Closed);
        let mut login = crate::Editor::new(profile);
        login.reconnect = Some(old);
        login.save = false;
        login.pass = crate::model::Secret::new(secret);
        app.connect(&mut login).unwrap();
        assert_ne!(app.tabs[1].id, old);
        wait_until(ctx, app, |a| {
            a.tabs[1].terminal.visible_text().contains("/srv/app")
        });
        assert_eq!(composer.review.as_ref().unwrap().queue(app), Err(CHANGED));
        composer.refresh_targets(app);
        assert!(!composer.acknowledged);
        assert_eq!(composer.targets, BTreeSet::from([4]));

        // Explicitly select the replacement and review fresh input. The local
        // shell is first in tab order and would expose a partial stale send.
        composer.targets.insert(app.tabs[1].id);
        composer.draft.text = "echo reviewed-input".into();
        let reviewed = Review::prepare(app, &composer.targets, &composer.draft, true).unwrap();
        reviewed.queue(app).unwrap();
        wait_until(ctx, app, |a| {
            a.tabs[..2].iter().all(|t| line(t, "reviewed-input"))
        });
        for t in &app.tabs {
            let text = t.terminal.visible_text();
            assert!(!text.contains("expired-input"));
            assert_eq!(
                text.contains("reviewed-input"),
                composer.targets.contains(&t.id)
            );
        }
    }

    #[test]
    fn final_enter_is_explicit_and_invisible_controls_are_rejected() {
        assert_eq!(&*encode("abc", false).unwrap(), b"abc");
        assert_eq!(&*encode("one\ntwo", true).unwrap(), b"one\rtwo\r");
        for s in [
            "",
            "cmd\n",
            "echo \u{202e}txt",
            "a\0b",
            "a\tb",
            "a\rb",
            "a\x1b[Ab",
        ] {
            assert!(encode(s, false).is_err());
        }
        assert!(encode(&"a".repeat(LIMIT + 1), true).is_err());
    }

    #[test]
    fn saved_text_contains_no_targets_or_enter_and_duplicates_do_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let mut tools = Tools::open(Some(dir.path()));
        let mut library = tools.library.clone();
        let script = Script {
            name: "Version".into(),
            text: "rustc -V".into(),
        };
        library.macros.push(script.clone());
        tools.commit(library.clone()).unwrap();
        library.macros.push(script);
        assert!(tools.commit(library).is_err());
        let tools = Tools::open(Some(dir.path()));
        assert_eq!(tools.library.macros.len(), 1);
        assert_eq!(tools.library.macros[0].text, "rustc -V");
        let raw = std::fs::read_to_string(dir.path().join("terminal-tools.json")).unwrap();
        assert!(!raw.contains("targets") && !raw.contains("enter"));
    }
}
