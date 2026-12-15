//! The local changelog also goes at the top of the GitHub release body.
//! Treat remote Markdown as untrusted plain text. No rich links or embeds.
use super::{VERSION, github};
use crate::style::{Icon, confirm, rule};

const INSTALLED: &str = include_str!(concat!(
    "../../../../changelog/v",
    env!("CARGO_PKG_VERSION"),
    ".md"
));

/// Long enough for every bullet HopTerm has shipped so far.
const LIMIT: usize = 600;

pub(super) fn entries(body: &str) -> Vec<String> {
    body.lines()
        .map(str::trim)
        .skip_while(|s| s.is_empty() || s.starts_with('#'))
        .take_while(|s| !s.starts_with('#') && !s.starts_with("**Unsigned downloads"))
        .filter_map(|s| s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")))
        .map(|s| {
            // Markdown emphasis is shown as plain text, so drop its markers.
            let s = s.replace("**", "");
            let mut text: String = s.chars().filter(|c| !c.is_control() &&
                !matches!(*c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
                .take(LIMIT).collect();
            if s.chars().count() > LIMIT { text.push('…'); }
            text
        })
        .filter(|s|!s.trim().is_empty())
        .take(6)
        .collect()
}

pub(super) fn show(ui: &mut egui::Ui, version: &str, items: &[String]) {
    ui.strong(format!("What’s new in {version}"));
    if items.is_empty() {
        ui.weak("See the full release notes on GitHub.");
    }
    // Long notes scroll so the buttons below stay reachable at the minimum window size.
    egui::ScrollArea::vertical()
        .id_salt("release-notes")
        .max_height((ui.ctx().content_rect().height() - 330.).max(110.))
        .show(ui, |ui| {
            for line in items {
                ui.horizontal_top(|ui| {
                    ui.colored_label(crate::style::accent(ui), "•");
                    ui.add(egui::Label::new(line).wrap().selectable(true));
                });
            }
        });
    ui.hyperlink_to("Full release notes and downloads", github::page(version));
}

pub(crate) fn installed(ui: &mut egui::Ui) -> bool {
    ui.heading("HopTerm");
    rule(ui);
    show(ui, VERSION, &entries(INSTALLED));
    ui.hyperlink_to(
        "All releases",
        "https://github.com/k4z-1337/Hopterm/releases",
    );
    rule(ui);
    confirm(ui, "Done", Icon::Check).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notes_are_bounded_plain_text_and_stop_before_packaging_details() {
        assert!(!entries(INSTALLED).is_empty());
        let body =
            "## What’s new\r\n\r\n- Copy\u{202e} text\r\n* Paste\n\n## Installation\n- Other";
        assert_eq!(entries(body), ["Copy text", "Paste"]);
        assert_eq!(entries("- Choose **Connect** now"), ["Choose Connect now"]);
        let long = format!("- {}", "x".repeat(400));
        assert_eq!(entries(&long)[0].len(), 400);
        assert_eq!(entries(&"- item\n".repeat(50)).len(), 6);
        assert_eq!(
            entries(&format!("- {}", "é".repeat(700)))[0]
                .chars()
                .count(),
            601
        );
    }
}
