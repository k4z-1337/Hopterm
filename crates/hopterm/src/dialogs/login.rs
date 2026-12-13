use super::*;
use crate::session::Tab;
use hopterm_ssh::{AuthQuestion, AuthRequest, Gateway};

/// Only keep the endpoint in a saved profile. The numeric tab ID is meaningful
/// for this window alone and must never select an unrelated tab after restart.
impl Editor {
    pub(crate) fn gateway(&self, tabs: &[Tab], work: &Workspace) -> Result<Option<Gateway>> {
        let Some(via) = &self.profile.address.via else {
            return Ok(None);
        };
        let mut available = tabs
            .iter()
            .filter(|t| self.jump_tab.is_none_or(|id| id == t.id) && t.title() == *via)
            .filter_map(|t| t.gateway(work));
        let hop = available
            .next()
            .ok_or("Connect the jump host first or change the route below.")?;
        if available.next().is_some() {
            return Err("Choose which open jump session to use.");
        }
        Ok(Some(hop))
    }
}

pub(super) fn route_picker(
    ui: &mut Ui,
    app: &App,
    via: &mut Option<String>,
    selected: &mut Option<u64>,
) {
    let hops: Vec<_> = app
        .tabs
        .iter()
        .filter(|t| t.gateway(&app.work).is_some())
        .collect();
    ui.horizontal(|ui| {
        ui.label("Jump host");
        let current = match (&via, &selected) {
            (Some(host), Some(id)) => format!("#{id}  {host}"),
            (Some(host), _) => host.clone(),
            _ => "Direct connection".to_owned(),
        };
        ComboBox::from_id_salt("jump-tab")
            .selected_text(current)
            .width(ui.available_width() - 1.)
            .truncate()
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(via.is_none(), "Direct connection")
                    .clicked()
                {
                    *via = None;
                    *selected = None;
                }
                for tab in &hops {
                    let target = tab.title();
                    let label = format!("#{}  {target}", tab.id);
                    if ui
                        .selectable_label(*selected == Some(tab.id), label)
                        .clicked()
                    {
                        *selected = Some(tab.id);
                        *via = Some(target);
                    }
                }
                if hops.is_empty() {
                    ui.weak("Open an SSH tab to use it as a jump host.");
                }
            });
    });
    if let Some(via) = via {
        if hops
            .iter()
            .any(|t| selected.is_none_or(|id| id == t.id) && t.title() == *via)
        {
            ui.weak("Keep the jump tab open. Your destination has its own host key and login.");
        } else {
            warn(
                ui,
                "This jump host is offline. HopTerm will not connect directly.",
            );
        }
    }
}

pub(crate) struct SignIn {
    tab: u64,
    request: Option<AuthRequest>,
    answers: Vec<Secret>,
    chosen: Option<usize>,
    show: bool,
    first: bool,
}

impl App {
    pub(crate) fn prompt_for_login(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        for t in &mut self.tabs {
            if let Some(request) = t.sign_in.take()
                && !request.expired()
            {
                let count = match request.question() {
                    AuthQuestion::Agent(_) => 0,
                    AuthQuestion::Interactive { prompts, .. } => prompts.len(),
                };
                self.dialog = Some(Dialog::SignIn(Box::new(SignIn {
                    tab: t.id,
                    request: Some(request),
                    answers: vec![Secret::default(); count],
                    chosen: None,
                    show: false,
                    first: true,
                })));
                break;
            }
        }
    }
}

impl SignIn {
    pub(crate) fn clear(&mut self) {
        self.show = false;
        self.answers.fill(Secret::default());
    }

    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App) -> Action {
        let Some(t) = app
            .tabs
            .iter()
            .find(|t| t.id == self.tab && t.state == State::Connecting)
        else {
            return Action::Close;
        };
        let Some(request) = self.request.as_ref().filter(|r| !r.expired()) else {
            return Action::Close;
        };
        let Some(p) = &t.profile else {
            return Action::Close;
        };
        if t.key.is_none() || app.work.trust.get(&p.address.endpoint()) != t.key.as_ref() {
            app.tell("Host trust changed. SSH sign-in cancelled.");
            return Action::Close;
        }
        let title = match request.question() {
            AuthQuestion::Agent(_) => "Choose an SSH key",
            AuthQuestion::Interactive { .. } => "SSH sign-in",
        };
        ui.heading(title);
        ui.strong(t.title());
        if let Some(via) = p.address.via.as_deref() {
            ui.weak(format!("Through {via}"));
        }
        rule(ui);
        let mut submit = false;
        let enabled = match request.question() {
            AuthQuestion::Agent(identities) => {
                ui.weak("Only the key you select will be offered to this host.");
                ScrollArea::vertical()
                    .id_salt(("identities", self.tab))
                    .max_height((ui.ctx().content_rect().height() - 325.).clamp(115., 300.))
                    .show(ui, |ui| {
                        for (i, id) in identities.iter().enumerate() {
                            let kind = if id.certificate { "certificate" } else { "key" };
                            let label = format!("{} {kind}   {}", id.algorithm, id.comment);
                            ui.push_id(i, |ui| {
                                ui.selectable_value(&mut self.chosen, Some(i), label);
                                if ui
                                    .add(
                                        Label::new(
                                            RichText::new(&id.fingerprint).monospace().size(12.),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .clicked()
                                {
                                    self.chosen = Some(i);
                                }
                            });
                        }
                    });
                self.chosen.is_some()
            }
            AuthQuestion::Interactive {
                round,
                title,
                instructions,
                prompts,
            } => {
                ui.weak(format!(
                    "Server request {round}  ·  Responses are used once."
                ));
                if !title.is_empty() {
                    ui.label(title);
                }
                if !instructions.is_empty() {
                    ui.label(instructions);
                }
                let mut first = self.first;
                let mut last = None;
                let mut visible = false;
                let mut valid = true;
                for (index, (prompt, answer)) in prompts.iter().zip(&mut self.answers).enumerate() {
                    if prompt.label.is_empty() {
                        continue;
                    }
                    ui.label(&prompt.label);
                    visible |= prompt.echo;
                    let field = ui
                        .push_id((self.tab, round, index), |ui| {
                            secret_field(ui, answer, "Response", self.show && prompt.echo)
                        })
                        .inner;
                    if first {
                        field.request_focus();
                        first = false;
                    }
                    valid &= answer.len() <= 4096 && !answer.contains(['\r', '\n', '\0']);
                    last = Some(field);
                }
                if visible {
                    check(
                        ui,
                        &mut self.show,
                        "Show replies marked visible by the server",
                    );
                }
                if !valid {
                    warn(ui, "Use a single line of up to 4,096 bytes per response.");
                }
                submit = valid
                    && !self.first
                    && last.is_some_and(|field| field.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Enter));
                valid
            }
        };
        self.first = false;
        rule(ui);
        ui.horizontal_wrapped(|ui| {
            let clicked = ui
                .add_enabled_ui(enabled, |ui| confirm(ui, "Continue", Icon::Lock))
                .inner
                .clicked();
            if cancel(ui) {
                return Action::Close;
            }
            if enabled && (clicked || submit) {
                let Some(request) = self.request.take() else {
                    return Action::Close;
                };
                let result = if let Some(index) = self.chosen {
                    request.choose(index)
                } else {
                    request.answer(std::mem::take(&mut self.answers))
                };
                if let Err(reason) = result {
                    app.tell(reason);
                }
                return Action::Close;
            }
            Action::Stay
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_jump_requires_a_live_verified_gateway_after_reopen() {
        let mut p = Profile::default();
        p.address.host = "internal.example".into();
        p.address.user = "ops".into();
        p.address.method = Method::Interactive;
        let legacy = serde_json::to_string(&p).unwrap();
        assert!(!legacy.contains("\"via\""));
        let direct = Editor::new(serde_json::from_str(&legacy).unwrap());
        assert!(
            direct
                .gateway(&[], &Workspace::default())
                .unwrap()
                .is_none()
        );
        p.address.via = Some("ops@bastion.example:22".into());
        p.address.normalize().unwrap();
        let reopened =
            Editor::new(serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap());
        assert!(reopened.gateway(&[], &Workspace::default()).is_err());
        p.address.via = Some("ops@internal.example:22".into());
        assert!(p.address.normalize().is_err());
        p.address.via = Some("ops\n@host.example:22".into());
        assert!(p.address.normalize().is_err());
    }
}
