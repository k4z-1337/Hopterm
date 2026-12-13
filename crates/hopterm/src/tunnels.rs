//! SSH forwarding ends with each session. Local presets start only on request.
mod presets;
use crate::{App, Command, State, Tab, actions::CommandId, style::*};
use egui::*;
use hopterm_ssh::{TunnelDirection as Direction, TunnelSpec, TunnelState};
pub use presets::Preset;
use presets::Saved;

#[derive(Default)]
pub struct Tunnels {
    sequence: u64,
    rows: Vec<Forward>,
    draft: Draft,
    error: Option<&'static str>,
}

struct Forward {
    id: u64,
    spec: TunnelSpec,
    listening: Option<u16>,
    warning: Option<&'static str>,
    stopping: bool,
}

struct Draft {
    direction: Direction,
    listener: String,
    host: String,
    port: String,
    consent: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            direction: Direction::Local,
            listener: String::new(),
            host: "127.0.0.1".into(),
            port: String::new(),
            consent: false,
        }
    }
}

fn port(text: &str) -> Option<u16> {
    let text = text.trim();
    if !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|v| *v > 0)
}

impl Draft {
    fn spec(&self) -> Result<TunnelSpec, &'static str> {
        let reverse = self.direction == Direction::Remote;
        let listen_port = if !reverse && self.listener.trim().is_empty() {
            0
        } else {
            port(&self.listener).ok_or("Choose a listening port from 1 to 65535.")?
        };
        if self.direction == Direction::Socks5 {
            return if self.consent {
                Ok(TunnelSpec::socks5(listen_port))
            } else {
                Err("Confirm local access before starting the SOCKS5 proxy.")
            };
        }
        let spec = TunnelSpec {
            direction: self.direction,
            listen_port,
            host: if reverse {
                "127.0.0.1"
            } else {
                self.host.trim()
            }
            .into(),
            port: port(&self.port).ok_or("Enter the destination port from 1 to 65535.")?,
        };
        spec.validate()?;
        if reverse && !self.consent {
            return Err("Confirm access to the local service before starting.");
        }
        Ok(spec)
    }

    fn direction(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (direction, label, icon) in [
                (Direction::Local, "Local", Icon::Download),
                (Direction::Remote, "Remote", Icon::Upload),
                (Direction::Socks5, "SOCKS5", Icon::Next),
            ] {
                if choice(ui, &mut self.direction, direction, label, icon).changed() {
                    self.listener.clear();
                    self.consent = false;
                }
            }
            if self.direction == Direction::Socks5 {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ComboBox::from_id_salt("ports")
                    .selected_text("Common ports")
                    .width(147.)
                    .show_ui(ui, |ui| {
                        for (name, number) in [
                            ("PostgreSQL", 5432),
                            ("MySQL", 3306),
                            ("MongoDB", 27017),
                            ("Redis", 6379),
                            ("HTTP", 80),
                            ("HTTPS", 443),
                            ("Web app", 8080),
                        ] {
                            if ui
                                .selectable_label(false, format!("{name}    {number}"))
                                .clicked()
                            {
                                self.port = number.to_string();
                                self.consent = false;
                            }
                        }
                    });
            });
        });
    }

    fn fields(&mut self, ui: &mut Ui) {
        let local = self.direction == Direction::Local;
        let proxy = self.direction == Direction::Socks5;
        ui.weak(match self.direction {
            Direction::Local => "Connect on this computer to a service the SSH server can reach.",
            Direction::Remote => "Connect on the SSH server to a service running on this computer.",
            Direction::Socks5 => {
                "Use one local proxy for multiple TCP destinations through this SSH session."
            }
        });
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(132.);
                ui.strong(if local || proxy {
                    "Local port"
                } else {
                    "Server port"
                });
                changed |= ui
                    .add(
                        TextEdit::singleline(&mut self.listener)
                            .hint_text(if local || proxy { "Auto" } else { "e.g. 8080" })
                            .desired_width(121.)
                            .char_limit(5),
                    )
                    .changed();
            });
            if proxy {
                ui.vertical(|ui| {
                    ui.set_width(152.);
                    ui.strong("Proxy address");
                    ui.monospace("127.0.0.1");
                });
                ui.vertical(|ui| {
                    ui.strong("Destination");
                    ui.label("Chosen by the connecting app");
                });
                return;
            }
            ui.add_space(2.);
            ui.vertical(|ui| {
                ui.set_width(28.);
                ui.add_space(27.);
                ui.colored_label(accent(ui), RichText::new("→").size(19.));
            });
            ui.vertical(|ui| {
                ui.set_width(253.);
                ui.strong(if local {
                    "Destination host"
                } else {
                    "This computer"
                });
                if local {
                    ui.push_id("host", |ui| {
                        changed |= ui
                            .add(
                                TextEdit::singleline(&mut self.host)
                                    .desired_width(239.)
                                    .char_limit(253),
                            )
                            .changed();
                    });
                } else {
                    ui.monospace("127.0.0.1");
                }
            });
            ui.vertical(|ui| {
                ui.set_width(118.);
                ui.strong("Service port");
                changed |= ui
                    .add(
                        TextEdit::singleline(&mut self.port)
                            .hint_text("e.g. 5432")
                            .desired_width(102.)
                            .char_limit(5),
                    )
                    .changed();
            });
        });
        if changed {
            self.consent = false;
        }
        if proxy {
            ui.colored_label(ui.visuals().warn_fg_color, "Any app or user on this computer can use the proxy without a password while it is open.");
            check(
                ui,
                &mut self.consent,
                "Allow local apps to use this SSH session",
            );
        } else if !local {
            ui.colored_label(ui.visuals().warn_fg_color, "The SSH server and its users can access this local service. Only share it with a trusted server.");
            check(
                ui,
                &mut self.consent,
                "Allow this server to reach the local service",
            );
        }
    }
}

impl Tunnels {
    pub fn smoke_start(&mut self, port: u16) -> Command {
        self.draft.port = port.to_string();
        self.start(self.draft.spec().expect("invalid fixture port"))
    }
    pub fn smoke_ready(&self) -> bool {
        self.rows.first().is_some_and(|r| r.listening.is_some())
    }
    pub fn count(&self) -> usize {
        self.rows.len()
    }

    pub fn event(&mut self, id: u64, state: TunnelState) {
        let Some(i) = self.rows.iter().position(|row| row.id == id) else {
            return;
        };
        match state {
            TunnelState::Listening(port) => self.rows[i].listening = Some(port),
            TunnelState::Warning(note) => self.rows[i].warning = Some(note),
            TunnelState::Failed(note) => {
                self.rows.remove(i);
                self.error = Some(note);
            }
            TunnelState::Stopped => {
                self.rows.remove(i);
            }
        }
    }

    fn start(&mut self, spec: TunnelSpec) -> Command {
        self.sequence += 1;
        let id = self.sequence;
        self.rows.push(Forward {
            id,
            spec: spec.clone(),
            listening: None,
            warning: None,
            stopping: false,
        });
        self.draft.consent = false;
        self.error = None;
        Command::StartTunnel { id, spec }
    }

    fn can_start(&self, spec: &TunnelSpec, trusted: bool) -> Result<(), &'static str> {
        if !trusted {
            return Err("Reconnect and verify the server key first.");
        }
        spec.validate()?;
        if self.rows.len() >= 8 {
            return Err("Stop a tunnel before adding another.");
        }
        if self.rows.iter().any(|row| &row.spec == spec) {
            return Err("This tunnel is already in use.");
        }
        if spec.listen_port != 0
            && self.rows.iter().any(|row| {
                // Fixed and dynamic local listeners share the same ports.
                (row.spec.direction == Direction::Remote) == (spec.direction == Direction::Remote)
                    && row.listening.unwrap_or(row.spec.listen_port) == spec.listen_port
            })
        {
            return Err("This listening port is in use.");
        }
        Ok(())
    }

    fn controls(&mut self, ui: &mut Ui, saved: &mut Saved<'_>) -> Option<Command> {
        let trusted = saved.key.is_some();
        let mut command = None;
        self.draft.direction(ui);
        self.draft.fields(ui);
        let draft = self.draft.spec();
        let spec = draft
            .as_ref()
            .map_err(|e| *e)
            .and_then(|s| self.can_start(s, trusted).map(|_| s));
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled_ui(spec.is_ok(), |ui| confirm(ui, "Start tunnel", Icon::Play))
                .inner
                .clicked()
                && let Ok(s) = spec
            {
                command = Some(self.start(s.clone()));
            }
            if self.draft.direction == Direction::Local {
                saved.save_button(ui, draft.as_ref().map_err(|e| *e));
            }
        });
        match spec {
            Err(_) if !trusted => {
                ui.weak("Reconnect and verify the server key first.");
            }
            Err(e)
                if self.draft.consent
                    || !self.draft.port.is_empty()
                    || !self.draft.listener.is_empty() =>
            {
                ui.weak(e);
            }
            _ => {
                ui.weak("Uses 127.0.0.1. Ends when this SSH tab disconnects.");
            }
        }
        if let Some(message) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        for row in &mut self.rows {
            rule(ui);
            ui.push_id(row.id, |ui| {
                if row.show(ui) && command.is_none() {
                    row.stopping = true;
                    command = Some(Command::StopTunnel(row.id));
                }
            });
        }
        if self.draft.direction == Direction::Local
            && let Some(spec) = saved.show(ui, self)
            && command.is_none()
        {
            command = Some(self.start(spec));
        }
        command
    }
}

impl Forward {
    fn show(&mut self, ui: &mut Ui) -> bool {
        let (side, dest) = match self.spec.direction {
            Direction::Local => ("Local", format!("{}:{}", self.spec.host, self.spec.port)),
            Direction::Remote => ("Server", format!("This computer · {}", self.spec.port)),
            Direction::Socks5 => (
                "SOCKS5",
                "Choose SOCKS5 in your app. Enable proxy DNS for remote lookup.".to_owned(),
            ),
        };
        let mut stop = false;
        ui.horizontal(|ui| {
            let ready = self.listening.is_some() && !self.stopping;
            let status = if self.stopping {
                "Stopping…"
            } else if ready {
                "Listening"
            } else {
                "Starting…"
            };
            ui.colored_label(if ready { accent(ui) } else { muted(ui) }, status);
            let port = self.listening.unwrap_or(self.spec.listen_port);
            let address = format!("127.0.0.1:{port}");
            let label = if port == 0 { "Auto" } else { &address };
            ui.strong(format!("{side}  {label}"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                stop = ui
                    .add_enabled(
                        !self.stopping,
                        ActionButton::new("Stop").with_icon(Icon::Close),
                    )
                    .clicked();
                if ui
                    .add_enabled(
                        ready,
                        ActionButton::new("Copy address").with_icon(Icon::Copy),
                    )
                    .on_hover_text("Copy the listening address and port")
                    .clicked()
                {
                    ui.ctx().copy_text(address);
                }
            });
        });
        ui.add(Label::new(RichText::new(format!("→  {dest}")).monospace()).truncate())
            .on_hover_text(dest);
        if let Some(note) = self.warning {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, note);
                if ui.link("Dismiss").clicked() {
                    self.warning = None;
                }
            });
        }
        stop
    }
}

fn endpoint(t: &Tab) -> String {
    format!("#{}   {}   ·   {}", t.id, t.name, t.title())
}

impl App {
    pub fn clear_tunnel_consent(&mut self) {
        // The panel can reopen via the menu, host list or status bar.
        for tab in &mut self.tabs {
            tab.tunnels.draft.consent = false;
        }
    }

    pub fn tunnel_target(&self) -> u64 {
        let active = &self.tabs[self.active];
        if !active.files_only && active.profile.is_some() && active.state == State::Live {
            return active.id;
        }
        self.tabs
            .iter()
            .find(|t| !t.files_only && t.profile.is_some() && t.state == State::Live)
            .map_or(0, |t| t.id)
    }

    pub fn tunnels(&mut self, ui: &mut Ui, selected: &mut u64) -> Option<CommandId> {
        ui.heading("SSH tunnels");
        let previous = *selected;
        let label = self
            .tabs
            .iter()
            .find(|t| t.id == *selected)
            .map_or_else(|| "Choose a session".into(), endpoint);
        ui.horizontal(|ui| {
            ui.strong("SSH session");
            ComboBox::from_id_salt("tunnel-tab")
                .selected_text(label)
                .width(ui.available_width() - 1.)
                .truncate()
                .show_ui(ui, |ui| {
                    for t in self
                        .tabs
                        .iter()
                        .filter(|t| !t.files_only && t.profile.is_some() && t.state == State::Live)
                    {
                        ui.selectable_value(selected, t.id, endpoint(t));
                    }
                });
        });
        rule(ui);
        if let Some(tab) = self.tabs.iter_mut().find(|t| {
            t.id == *selected && t.state == State::Live && t.profile.is_some() && !t.files_only
        }) {
            if previous != *selected {
                tab.tunnels.draft.consent = false;
            }
            let profile = tab
                .profile
                .as_ref()
                .and_then(|p| self.work.hosts.iter().position(|h| p.same_route(h)));
            let mut saved = Saved {
                items: profile.map(|i| self.work.hosts[i].presets.as_slice()),
                key: tab.key.as_deref().filter(|_| tab.trusted(&self.work)),
                edit: None,
            };
            let cmd = ui
                .push_id(tab.id, |ui| tab.tunnels.controls(ui, &mut saved))
                .inner;
            if let (Some(i), Some(edit)) = (profile, saved.edit) {
                tab.tunnels.error = self
                    .store
                    .as_ref()
                    .ok_or("Open a writable workspace to save presets.")
                    .and_then(|store| edit.apply(store, &mut self.work, i))
                    .err();
            }
            if let Some(cmd) = cmd {
                tab.send(cmd);
            }
        } else {
            ui.label(
                "Connect to a server first. The tunnel will use the same SSH login as that tab.",
            );
            if confirm(ui, "Open a session…", Icon::Terminal).clicked() {
                return Some(CommandId::Open);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_requires_a_port_and_consent_and_ignores_custom_host() {
        let mut draft = Draft {
            host: "db.internal".into(),
            port: "5432".into(),
            ..Default::default()
        };
        assert_eq!(draft.spec().unwrap().listen_port, 0);
        draft.direction = Direction::Remote;
        assert!(draft.spec().is_err());
        draft.listener = "8020".into();
        assert!(draft.spec().is_err());
        draft.consent = true;
        assert_eq!(draft.spec().unwrap().host, "127.0.0.1");
        for bad in ["0", "65536", "22:80", "-1", "+1", ""] {
            draft.port = bad.into();
            assert!(draft.spec().is_err());
        }
    }

    #[test]
    fn events_only_change_their_own_forward() {
        let mut tunnels = Tunnels::default();
        let _ = tunnels.smoke_start(1234);
        let _ = tunnels.smoke_start(5432);
        tunnels.event(1, TunnelState::Failed("Busy"));
        tunnels.event(2, TunnelState::Listening(45321));
        tunnels.event(1, TunnelState::Stopped);
        assert_eq!(tunnels.count(), 1);
        assert_eq!(tunnels.rows[0].listening, Some(45321));
        tunnels.event(2, TunnelState::Warning("Refused"));
        assert!(tunnels.smoke_ready());
        assert_eq!(tunnels.rows[0].warning, Some("Refused"));
        tunnels.event(2, TunnelState::Stopped);
        assert_eq!(tunnels.count(), 0);
    }

    #[test]
    fn socks5_requires_fresh_consent_and_shares_the_local_port_space() {
        let mut tunnels = Tunnels {
            draft: Draft {
                direction: Direction::Socks5,
                host: "old-host.invalid".into(),
                port: "1234".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(tunnels.draft.spec().is_err());
        tunnels.draft.consent = true;
        let spec = tunnels.draft.spec().unwrap();
        assert_eq!(spec, TunnelSpec::socks5(0));
        assert!(tunnels.can_start(&spec, false).is_err());
        let _ = tunnels.start(spec);
        assert!(!tunnels.draft.consent);
        tunnels.event(1, TunnelState::Listening(4444));
        let mut fixed = TunnelSpec {
            direction: Direction::Local,
            listen_port: 4444,
            host: "127.0.0.1".into(),
            port: 5432,
        };
        assert!(tunnels.can_start(&fixed, true).is_err());
        fixed.direction = Direction::Remote;
        assert!(tunnels.can_start(&fixed, true).is_ok());
        tunnels.event(1, TunnelState::Stopped);
        fixed.direction = Direction::Local;
        let _ = tunnels.start(fixed);
        tunnels.event(2, TunnelState::Listening(4444));
        assert!(tunnels.can_start(&TunnelSpec::socks5(4444), true).is_err());
    }
}
