//! Per-tab monitor settings. Names come from the server and never leave this
//! process except in a CSV saved by the user.
use super::{Command, Metrics, State, Tab, readings};
use crate::{
    App, Dialog,
    productivity::{Panel, export, session_text},
    style::{ActionButton, Icon, rule},
};
use egui::{ComboBox, Label, Ui};
use std::collections::VecDeque;

#[derive(Default)]
pub struct Selection {
    pub(super) mount: Option<String>,
    interface: Option<String>,
    network: bool,
    message: Option<&'static str>,
}

pub(super) fn rates(m: &Metrics, device: Option<&str>) -> [Option<f64>; 2] {
    if m.interface.as_deref() == device {
        return [m.rx, m.tx];
    }
    let found = m
        .devices
        .iter()
        .find(|(name, _)| Some(name.as_str()) == device)
        .and_then(|(_, rates)| *rates);
    [
        found.map(|rates| rates.rx_bytes_per_second),
        found.map(|rates| rates.tx_bytes_per_second),
    ]
}

impl Selection {
    pub(super) fn project(&self, sample: &Metrics) -> Metrics {
        let mut m = sample.clone();
        if let Some(path) = &self.mount {
            let found = sample.mounts.iter().find(|disk| disk.path == *path);
            m.disk = found.and_then(|disk| disk.capacity_percent);
            m.disk_total_kib = found.and_then(|disk| disk.total_kib);
            m.disk_used_kib = found.and_then(|disk| disk.used_kib);
        }
        if let Some(device) = &self.interface {
            [m.rx, m.tx] = rates(sample, Some(device));
            m.interface = Some(device.clone());
        }
        m
    }

    fn pick(&mut self, ui: &mut Ui, m: &Metrics) {
        let volume_label = ui.label("Filesystem");
        ComboBox::from_id_salt("volume")
            .selected_text(self.mount.as_deref().unwrap_or("/   ·   Root"))
            .width(ui.available_width() - 1.)
            .truncate()
            .show_ui(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.selectable_value(&mut self.mount, None, "/   ·   Root");
                for disk in m.mounts.iter().filter(|disk| disk.path != "/") {
                    let percent = disk
                        .capacity_percent
                        .map(|n| format!("   ·   {n}%"))
                        .unwrap_or_default();
                    ui.selectable_value(
                        &mut self.mount,
                        Some(disk.path.clone()),
                        format!("{}   ·   {}{percent}", disk.path, disk.kind),
                    )
                    .on_hover_text(&disk.path);
                }
            })
            .response
            .labelled_by(volume_label.id);
        ui.checkbox(&mut self.network, "Query network volumes, including NFS")
            .on_hover_text("May wake sleeping mounts or delay readings. Applies only to this tab.");
        ui.add_space(4.);
        let interface_label = ui.label("Network interface");
        let automatic = m
            .interface
            .as_deref()
            .map(|n| format!("Automatic   ·   {n}"))
            .unwrap_or_else(|| "Automatic".to_owned());
        ComboBox::from_id_salt("interface")
            .selected_text(self.interface.as_deref().unwrap_or(&automatic))
            .width(ui.available_width() - 1.)
            .truncate()
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.interface, None, automatic);
                for (name, _) in m.devices.iter() {
                    ui.selectable_value(&mut self.interface, Some(name.clone()), name);
                }
            })
            .response
            .labelled_by(interface_label.id);
    }

    fn csv(&self, samples: &VecDeque<Metrics>) -> String {
        let mut content = String::from(
            "elapsed_ms,cpu_percent,ram_used_kib,ram_total_kib,mount,disk_percent,disk_total_kib,interface,rx_bytes_s,tx_bytes_s,handles_used,handles_max,response_ms\r\n",
        );
        let origin = samples.iter().find_map(|s| s.sampled_at);
        let mount = quoted(self.mount.as_deref().unwrap_or("/"));
        for sample in samples {
            let m = self.project(sample);
            let elapsed = m
                .sampled_at
                .zip(origin)
                .and_then(|(now, start)| now.checked_duration_since(start));
            let line = [
                decimal(elapsed.map(|d| d.as_millis())),
                decimal(m.cpu),
                decimal(m.used_kib),
                decimal(m.total_kib),
                mount.clone(),
                decimal(m.disk),
                decimal(m.disk_total_kib),
                quoted(m.interface.as_deref().unwrap_or("")),
                decimal(m.rx),
                decimal(m.tx),
                decimal(m.handles.map(|h| h.used)),
                decimal(m.handles.map(|h| h.maximum)),
                decimal(m.response_ms),
            ]
            .join(",");
            content.push_str(&line);
            content.push_str("\r\n");
        }
        content
    }
}

fn decimal(value: Option<impl ToString>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

// Quoting alone cannot prevent spreadsheet software from executing formulas.
fn quoted(value: &str) -> String {
    let escape = if value.trim_start().starts_with(['=', '+', '-', '@']) {
        "'"
    } else {
        ""
    };
    format!("\"{escape}{}\"", value.replace('"', "\"\""))
}

impl App {
    pub fn resource_details(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active)
            && !tab.files_only
            && tab.profile.is_some()
            && tab.state == State::Live
        {
            tab.resources.message = None;
            self.dialog = Some(Dialog::TerminalTools(Box::new(Panel::Resources(tab.id))));
        }
    }

    pub(crate) fn resource_panel(&mut self, ui: &mut Ui, id: u64) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id && !t.files_only) else {
            return true;
        };
        ui.heading("Resource details");
        ui.add(Label::new(session_text(tab)).truncate());
        rule(ui);
        let m = tab.samples.back().cloned().unwrap_or_default();
        let network = tab.resources.network;
        tab.resources.pick(ui, &m);
        if network != tab.resources.network {
            if tab.monitor_started.is_some() {
                tab.monitor_started = Some(std::time::Instant::now());
                tab.seen = None;
            }
            tab.send(Command::MonitorNetwork(tab.resources.network));
        }
        rule(ui);
        summary(ui, tab, &m);
        rule(ui);
        ui.weak(format!("CSV includes {} retained samples, mount and interface names. Missing values stay blank.", tab.samples.len()));
        if let Some(message) = tab.resources.message {
            ui.label(message);
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !tab.samples.is_empty(),
                    ActionButton::new("Export CSV…").with_icon(Icon::Save),
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("hopterm-resources.csv")
                    .add_filter("CSV", &["csv"])
                    .save_file()
            {
                tab.resources.message =
                    Some(match export(&path, &tab.resources.csv(&tab.samples)) {
                        Ok(()) => "CSV saved.",
                        Err(reason) => reason,
                    });
            }
            ui.add(ActionButton::new("Done")).clicked()
        })
        .inner
    }
}

fn summary(ui: &mut Ui, tab: &Tab, m: &Metrics) {
    let selected = tab.resources.project(m);
    let rows = readings(&selected);
    if tab.state != State::Live || !tab.monitor {
        ui.weak("Collection stopped. Showing the last readings.");
    } else if !tab.fresh_metrics() {
        ui.weak("Waiting for fresh samples…");
    }
    ui.monospace(format!(
        "Disk    {} {}    Network    {}  {}",
        rows[2].value, rows[2].extra, rows[3].value, rows[3].extra
    ));
    ui.monospace(m.handles.map_or_else(
        || "System file handles    —".to_owned(),
        |handles| {
            format!(
                "System file handles    {} / {}",
                handles.used, handles.maximum
            )
        },
    ));
    if tab.resources.mount.is_some() && selected.disk.is_none() {
        ui.weak("Capacity unavailable. Check network queries or choose another filesystem.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hopterm_ssh::{Mount, Rates};
    use std::time::{Duration, Instant};

    #[test]
    fn projection_does_not_fall_back_to_an_unrelated_device() {
        let mut m = Metrics {
            disk: Some(54),
            interface: Some("eth0".into()),
            rx: Some(9.0),
            tx: Some(6.0),
            ..Default::default()
        };
        let selection = Selection {
            mount: Some("/data".into()),
            interface: Some("lo".into()),
            ..Default::default()
        };
        let missing = selection.project(&m);
        assert_eq!((missing.disk, missing.rx, missing.tx), (None, None, None));
        m.mounts = [Mount {
            path: "/data".into(),
            kind: "xfs".into(),
            total_kib: Some(1000),
            capacity_percent: Some(12),
            used_kib: Some(115),
        }]
        .into();
        m.devices = [(
            "lo".into(),
            Some(Rates {
                rx_bytes_per_second: 1.,
                tx_bytes_per_second: 3.,
            }),
        )]
        .into();
        let selected = selection.project(&m);
        assert_eq!(
            (selected.disk, selected.rx, selected.tx),
            (Some(12), Some(1.), Some(3.))
        );
        assert_eq!(selected.disk_used_kib, Some(115));
        assert_eq!(m.disk, Some(54));
    }

    #[test]
    fn csv_quotes_labels_neutralizes_formulas_and_leaves_unknown_values_blank() {
        let now = Instant::now();
        let samples = [0, 2401]
            .into_iter()
            .map(|ms| Metrics {
                sampled_at: Some(now + Duration::from_millis(ms)),
                interface: Some("=2+1".into()),
                ..Default::default()
            })
            .collect();
        let selection = Selection {
            mount: Some("/data,\"x".into()),
            ..Default::default()
        };
        let text = selection.csv(&samples);
        assert_eq!(text.lines().count(), 3);
        assert_eq!(
            text.lines().last().unwrap(),
            "2401,,,,\"/data,\"\"x\",,,\"'=2+1\",,,,,"
        );
    }
}
