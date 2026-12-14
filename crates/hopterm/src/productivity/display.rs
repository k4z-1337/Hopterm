//! The editor holds a draft. Only Apply replaces the compiled matchers.
use super::message;
use crate::{App, model::Result, style::*};
use egui::{ComboBox, RichText, ScrollArea, TextEdit, Ui};
use hopterm_terminal::{Highlight, Tint};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MAX_RULES: usize = 8;
const PALETTE: [(Tint, &str); 4] = [
    (Tint::Amber, "Amber"),
    (Tint::Red, "Red"),
    (Tint::Green, "Green"),
    (Tint::Blue, "Blue"),
];

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preferences {
    rules: Vec<Rule>,
    pub linked: bool,
    /// Smart colors are on unless this is set. HopTerm 1.6.5 wrote it here,
    /// which 1.6.4 rejects. It is still read but now saved only in
    /// terminal-colors.json, so terminal-tools.json stays readable.
    #[serde(default, skip_serializing)]
    pub(super) plain: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    pattern: String,
    regex: bool,
    case: bool,
    color: usize,
}

impl Preferences {
    pub fn smart_colors(&self) -> bool {
        !self.plain
    }

    pub fn set_smart_colors(&mut self, on: bool) {
        self.plain = !on;
    }

    pub fn compile(&self) -> Result<Arc<[Highlight]>> {
        if self.rules.len() > MAX_RULES {
            return Err("Choose up to eight highlight rules.");
        }
        self.rules
            .iter()
            .map(|rule| {
                let tint = PALETTE.get(rule.color).ok_or("Unknown highlight color.")?.0;
                Highlight::new(&rule.pattern, rule.regex, rule.case, tint)
            })
            .collect()
    }

    pub(super) fn preset(&mut self) {
        self.rules.extend(
            [
                (r"\b(error|failed|fatal)\b", 1),
                (r"\b(warn|warning)\b", 0),
                (r"\b(ok|success|passed)\b", 2),
            ]
            .map(|(pattern, color)| Rule {
                pattern: pattern.into(),
                regex: true,
                case: false,
                color,
            }),
        );
    }
}

pub struct Editor {
    draft: Preferences,
    error: Option<&'static str>,
}

impl Editor {
    pub(super) fn new(settings: &Preferences) -> Self {
        Self {
            draft: settings.clone(),
            error: None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        ui.heading("Highlight & scrolling");
        ui.checkbox(
            &mut self.draft.linked,
            "Scroll visible terminal panes together",
        );
        ui.weak("Mirrors the wheel and Shift+Page Up or Down across split panes.");
        rule(ui);
        let mut smart = !self.draft.plain;
        ui.checkbox(&mut smart, "Smart colors");
        self.draft.plain = !smart;
        ui.weak(
            "Colors errors, warnings, success words, links, IP addresses and times in plain \
             output. Text a program already colored and full-screen apps stay unchanged.",
        );
        rule(ui);
        ui.strong("Highlight terminal output");
        ui.weak(
            "Rules apply to all tabs. The first matching color wins. Case matches capitalization.",
        );
        let mut remove = None;
        ScrollArea::vertical()
            .id_salt("highlight-rules")
            .max_height(210.)
            .show(ui, |ui| {
                for (i, row) in self.draft.rules.iter_mut().enumerate() {
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut row.pattern)
                                    .hint_text("Word or pattern")
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(228.)
                                    .char_limit(128),
                            );
                            ui.checkbox(&mut row.regex, "Regex");
                            ui.checkbox(&mut row.case, "Case");
                            let sample = |i: usize, dark| {
                                let (tint, name) = PALETTE[i];
                                let (bg, fg) = tint.colors(dark);
                                RichText::new(format!("  {name}  "))
                                    .color(fg)
                                    .background_color(bg)
                            };
                            let dark = ui.visuals().dark_mode;
                            ComboBox::from_id_salt("color")
                                .width(100.)
                                .selected_text(sample(row.color, dark))
                                .show_ui(ui, |ui| {
                                    for index in 0..PALETTE.len() {
                                        ui.selectable_value(
                                            &mut row.color,
                                            index,
                                            sample(index, dark),
                                        );
                                    }
                                });
                            if action_button(ui, "Remove", Icon::Close).clicked() {
                                remove = Some(i);
                            }
                        })
                    });
                }
            });
        if let Some(i) = remove {
            self.draft.rules.remove(i);
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.draft.rules.len() < MAX_RULES,
                    ActionButton::new("Add rule").with_icon(Icon::Plus),
                )
                .clicked()
            {
                self.draft.rules.push(Rule::default());
            }
            if self.draft.rules.is_empty() {
                if ui
                    .add(ActionButton::new("Use errors, warnings and success"))
                    .clicked()
                {
                    self.draft.preset();
                }
            } else {
                ui.weak(format!("{} of {MAX_RULES} rules", self.draft.rules.len()));
            }
        });
        message(ui, self.error);
        ui.horizontal(|ui| {
            if ui.add(ActionButton::new("Cancel")).clicked() {
                return true;
            }
            if confirm(ui, "Apply", Icon::Check).clicked() {
                let mut next = app.productivity.library.clone();
                next.display = self.draft.clone();
                match app.productivity.commit(next) {
                    Ok(()) => {
                        let smart = app.productivity.library.display.smart_colors();
                        for tab in &mut app.tabs {
                            tab.terminal.set_highlights(&app.productivity.rules);
                            tab.terminal.set_smart_colors(smart);
                        }
                        ui.ctx().request_repaint();
                        return true;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            false
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use crate::productivity::Tools;

    #[test]
    fn invalid_regex_does_not_replace_saved_display_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut tools = Tools::open(Some(dir.path()));
        let mut library = tools.library.clone();
        library.display.preset();
        library.display.linked = true;
        tools.commit(library.clone()).unwrap();
        library.display.rules[0].pattern = "(".into();
        assert!(tools.commit(library).is_err());
        let tools = Tools::open(Some(dir.path()));
        assert!(tools.library.display.linked);
        assert_eq!(tools.rules.len(), 3);
    }

    #[test]
    fn smart_colors_default_on_and_stay_readable_by_older_versions() {
        let dir = tempfile::tempdir().unwrap();
        let mut tools = Tools::open(Some(dir.path()));
        assert!(tools.library.display.smart_colors());
        let library = tools.library.clone();
        tools.commit(library.clone()).unwrap();
        let saved = std::fs::read_to_string(dir.path().join("terminal-tools.json")).unwrap();
        assert!(!saved.contains("plain"), "{saved}");
        let mut library = library;
        library.display.plain = true;
        tools.commit(library).unwrap();
        let saved = std::fs::read_to_string(dir.path().join("terminal-tools.json")).unwrap();
        assert!(!saved.contains("plain"), "{saved}");
        let mut tools = Tools::open(Some(dir.path()));
        assert!(!tools.library.display.smart_colors());
        tools.save_smart_colors(true).unwrap();
        assert!(!dir.path().join("terminal-colors.json").exists());
        assert!(Tools::open(Some(dir.path())).smart_colors());
    }

    #[test]
    fn a_smart_colors_choice_saved_by_1_6_5_moves_out_of_the_shared_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("terminal-tools.json");
        let old = r#"{"macros":[],"display":{"rules":[],"linked":false,"plain":true}}"#;
        std::fs::write(&path, old).unwrap();
        let tools = Tools::open(Some(dir.path()));
        assert!(!tools.smart_colors());
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("plain"), "{saved}");
        assert!(!Tools::open(Some(dir.path())).smart_colors());
    }
}
