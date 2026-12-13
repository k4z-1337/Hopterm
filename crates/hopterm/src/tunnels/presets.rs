//! Manual, per-profile shortcuts. Persist only the parameters of a local
//! forward, never a listener, a reverse-forward consent flag or an auto-run bit.
use super::{Direction, TunnelSpec, Tunnels};
use crate::{
    model::{Store, Workspace, decode},
    style::*,
};
use egui::*;
use serde::{Deserialize, Serialize};

const LIMIT: usize = 16;
const VERIFY: &str = "Reconnect and verify the server key first.";

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    listen_port: u16,
    host: String,
    port: u16,
    fingerprint: String,
}

impl Preset {
    fn capture(spec: &TunnelSpec, key: &str) -> Result<Self, &'static str> {
        if spec.direction != Direction::Local {
            return Err("Only local tunnels can be saved.");
        }
        spec.validate()?;
        decode(key).map_err(|_| VERIFY)?;
        Ok(Self {
            listen_port: spec.listen_port,
            host: spec.host.clone(),
            port: spec.port,
            fingerprint: key.into(),
        })
    }

    fn spec(&self) -> TunnelSpec {
        TunnelSpec {
            direction: Direction::Local,
            listen_port: self.listen_port,
            host: self.host.clone(),
            port: self.port,
        }
    }

    pub fn valid_list(list: &[Self]) -> bool {
        list.len() <= LIMIT
            && list.iter().enumerate().all(|(i, p)| {
                decode(&p.fingerprint).is_ok()
                    && p.spec().validate().is_ok()
                    && !list[..i].contains(p)
            })
    }

    fn reopen(&self, key: Option<&str>, tunnels: &Tunnels) -> Result<TunnelSpec, &'static str> {
        if self.fingerprint != key.ok_or(VERIFY)? {
            return Err("Server key changed. Forget this preset and save a new one.");
        }
        let spec = self.spec();
        tunnels.can_start(&spec, true)?;
        Ok(spec)
    }
}

pub(super) enum Edit {
    Add(Preset),
    Forget(usize),
}

impl Edit {
    pub(super) fn apply(
        self,
        store: &Store,
        work: &mut Workspace,
        i: usize,
    ) -> Result<(), &'static str> {
        let profile = &mut work.hosts[i];
        let old = profile.presets.clone();
        match self {
            Self::Add(p) => {
                if work.trust.get(&profile.address.endpoint()) != Some(&p.fingerprint) {
                    return Err(VERIFY);
                }
                profile.presets.push(p);
            }
            Self::Forget(index) => {
                profile.presets.remove(index);
            }
        }
        if store.save(work).is_err() {
            work.hosts[i].presets = old;
            return Err("Could not save tunnel presets. Your settings are unchanged.");
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Saved<'a> {
    pub items: Option<&'a [Preset]>,
    pub key: Option<&'a str>,
    pub edit: Option<Edit>,
}

impl Saved<'_> {
    fn candidate(&self, draft: Result<&TunnelSpec, &'static str>) -> Result<Preset, &'static str> {
        let items = self.items.ok_or("Save this SSH profile first.")?;
        let new = Preset::capture(draft?, self.key.ok_or(VERIFY)?)?;
        if items.contains(&new) {
            return Err("Already saved for this SSH profile.");
        }
        if items.len() >= LIMIT {
            return Err("Forget a preset before adding another.");
        }
        Ok(new)
    }

    pub(super) fn save_button(&mut self, ui: &mut Ui, draft: Result<&TunnelSpec, &'static str>) {
        let candidate = self.candidate(draft);
        if ui
            .add_enabled(
                candidate.is_ok(),
                ActionButton::new("Save preset").with_icon(Icon::Save),
            )
            .on_hover_text(
                "Remember this local tunnel on this computer. Open it manually after connecting.",
            )
            .on_disabled_hover_text(candidate.as_ref().err().copied().unwrap_or_default())
            .clicked()
            && let Ok(p) = candidate
        {
            self.edit = Some(Edit::Add(p));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, tunnels: &Tunnels) -> Option<TunnelSpec> {
        let items = self.items.filter(|p| !p.is_empty())?;
        rule(ui);
        ui.strong("Saved local tunnels");
        let mut open = None;
        for (i, p) in items.iter().enumerate() {
            let listen = if p.listen_port == 0 {
                "Auto".to_owned()
            } else {
                p.listen_port.to_string()
            };
            let address = format!("{listen}  →  {}:{}", p.host, p.port);
            let changed = self.key.is_some_and(|key| p.fingerprint != key);
            let active = !changed
                && tunnels.rows.iter().any(|r| {
                    r.spec.direction == Direction::Local
                        && r.spec.listen_port == p.listen_port
                        && r.spec.host == p.host
                        && r.spec.port == p.port
                });
            let spec = p.reopen(self.key, tunnels);
            ui.push_id(("preset", p), |ui| {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 199.).max(100.);
                    ui.add_sized(
                        [width, 26.],
                        Label::new(RichText::new(&address).monospace()).truncate(),
                    )
                    .on_hover_text(&address);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button(ui, "Forget", Icon::Trash)
                            .on_hover_text("Remove this preset. Running tunnels stay open.")
                            .clicked()
                        {
                            self.edit = Some(Edit::Forget(i));
                        }
                        if active {
                            ui.weak("In use");
                        } else if ui
                            .add_enabled(
                                spec.is_ok(),
                                ActionButton::new("Open").with_icon(Icon::Play),
                            )
                            .on_disabled_hover_text(
                                spec.as_ref().err().copied().unwrap_or_default(),
                            )
                            .clicked()
                        {
                            open = spec.ok();
                        }
                    });
                });
                if changed {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "Server key changed. Check the destination before saving a new preset.",
                    );
                }
            });
        }
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Profile;
    use hopterm_ssh::TunnelState;

    fn key() -> String {
        format!("SHA256:{}", "A".repeat(43))
    }

    fn local() -> TunnelSpec {
        TunnelSpec {
            direction: Direction::Local,
            listen_port: 0,
            host: "db.example".into(),
            port: 5432,
        }
    }

    fn setup(dir: &std::path::Path) -> (Store, Workspace) {
        let (store, mut work) = Store::open(dir).unwrap();
        let mut p = Profile::default();
        p.address.host = "example.test".into();
        p.address.user = "guest".into();
        p.address.normalize().unwrap();
        work.trust.insert(p.address.endpoint(), key());
        work.hosts.push(p);
        (store, work)
    }

    #[test]
    fn local_presets_reopen_only_on_request_and_only_with_the_original_key() {
        let dir = tempfile::tempdir().unwrap();
        let (store, mut work) = setup(dir.path());
        let mut stale = work.hosts[0].clone();
        let preset = Preset::capture(&local(), &key()).unwrap();
        Edit::Add(preset.clone())
            .apply(&store, &mut work, 0)
            .unwrap();
        assert!(Edit::Add(preset).apply(&store, &mut work, 0).is_err());
        assert_eq!(work.hosts[0].presets.len(), 1);
        stale.address.name = "Renamed".into();
        store.save_profile(&mut work, stale.clone()).unwrap();
        drop(store);
        let (store, mut work) = Store::open(dir.path()).unwrap();
        let mut tunnels = Tunnels::default();
        let p = &work.hosts[0].presets[0];
        assert!(p.reopen(None, &tunnels).is_err());
        assert!(p.reopen(Some("changed"), &tunnels).is_err());
        let spec = p.reopen(Some(&key()), &tunnels).unwrap();
        assert_eq!(spec, local());
        assert_eq!(tunnels.count(), 0);
        let _ = tunnels.start(spec);
        tunnels.event(1, TunnelState::Listening(50000));
        assert!(p.reopen(Some(&key()), &tunnels).is_err());
        let mut other = local();
        other.listen_port = 50000;
        other.port = 80;
        assert!(tunnels.can_start(&other, true).is_err());
        tunnels.event(1, TunnelState::Stopped);
        assert!(p.reopen(Some(&key()), &tunnels).is_ok());
        stale.address.via = Some("guest@jump.test:22".into());
        store.save_profile(&mut work, stale).unwrap();
        assert!(work.hosts[0].presets.is_empty());
    }

    #[test]
    fn presets_reject_reverse_forwarding_unsafe_fields_and_bad_destinations() {
        let mut s = local();
        s.direction = Direction::Remote;
        s.listen_port = 9080;
        s.host = "127.0.0.1".into();
        assert!(s.validate().is_ok());
        assert!(Preset::capture(&s, &key()).is_err());
        let p = Preset::capture(&local(), &key()).unwrap();
        let mut object = serde_json::to_value(&p).unwrap();
        object["auto_start"] = true.into();
        assert!(serde_json::from_value::<Preset>(object).is_err());
        assert!(!Preset::valid_list(&[Preset {
            host: "db:123".into(),
            ..p.clone()
        }]));
        assert!(!Preset::valid_list(&[Preset {
            fingerprint: "bad key".into(),
            ..p.clone()
        }]));
        assert!(!Preset::valid_list(&vec![p; LIMIT + 1]));
    }

    #[test]
    fn failed_writes_roll_back_and_forgetting_preserves_active_tunnels() {
        let dir = tempfile::tempdir().unwrap();
        let (store, mut work) = setup(dir.path());
        let p = Preset::capture(&local(), &key()).unwrap();
        let path = dir.path().join("workspace.json");
        std::fs::create_dir(&path).unwrap();
        assert!(Edit::Add(p.clone()).apply(&store, &mut work, 0).is_err());
        assert!(work.hosts[0].presets.is_empty());
        std::fs::remove_dir(&path).unwrap();
        Edit::Add(p.clone()).apply(&store, &mut work, 0).unwrap();
        let mut tunnels = Tunnels::default();
        let _ = tunnels.start(p.reopen(Some(&key()), &tunnels).unwrap());
        Edit::Forget(0).apply(&store, &mut work, 0).unwrap();
        assert!(work.hosts[0].presets.is_empty());
        assert_eq!(tunnels.count(), 1);
        drop(store);
        assert!(
            Store::open(dir.path()).unwrap().1.hosts[0]
                .presets
                .is_empty()
        );
    }
}
