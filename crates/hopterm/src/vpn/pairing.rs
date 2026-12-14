//! Reviewed pairings, kept locally so Connect can skip a repeat review when
//! nothing changed. Only public fingerprints and routing choices are stored:
//! never keys, passwords or other secrets.
use super::{Gateway, Pair};
use crate::resume::store;
use hopterm_vpn::{Plan, Role};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Version 2 may hold chosen ports, which HopTerm 1.6.5 and older refuse.
/// They keep reading their untouched version 1 file instead.
const NAME: &str = "vpn-pairings-v2.json";
const OLD: &str = "vpn-pairings-v1.json";
const LIMIT: usize = 32;
const INVALID: &str =
    "Cannot read vpn-pairings-v2.json. Saved VPN pairings are unavailable. The file was preserved.";
const FAILED: &str = "Could not save this VPN pairing. Use Prepare keys next time.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Saved {
    /// SSH host key fingerprint and account together identify the gateway.
    pub key: String,
    pub account: String,
    pub plan: Plan,
    pub client: String,
    pub gateway: String,
}

fn text(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.contains(char::is_control)
}
fn fingerprint(s: &str) -> bool {
    s.strip_prefix("SHA256:").is_some_and(|b| {
        b.len() == 44
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))
    })
}

impl Saved {
    pub fn from(pair: &Pair) -> Self {
        Self {
            key: pair.server.key.clone(),
            account: pair.server.account.clone(),
            plan: pair.client.plan.clone(),
            client: pair.client.own.fingerprint(),
            gateway: pair.client.peer.fingerprint(),
        }
    }
    pub fn matches(&self, g: &Gateway) -> bool {
        self.key == g.key && self.account == g.account
    }
    fn valid(&self) -> bool {
        text(&self.key)
            && text(&self.account)
            && self.plan.role == Role::Client
            && self.plan.validate().is_ok()
            && fingerprint(&self.client)
            && fingerprint(&self.gateway)
            && self.client != self.gateway
    }
    /// What differs from the reviewed pairing. Empty means Connect may start
    /// without showing the fingerprint review again.
    pub fn changes(&self, pair: &Pair) -> Vec<&'static str> {
        let now = Self::from(pair);
        let mut changed = Vec::new();
        if now.key != self.key || now.account != self.account {
            changed.push("SSH host key");
        }
        if now.plan.ports != self.plan.ports {
            changed.push("VPN ports");
        }
        let routing = |plan: &Plan| Plan {
            ports: None,
            ..plan.clone()
        };
        if routing(&now.plan) != routing(&self.plan) {
            changed.push("network settings");
        }
        if now.client != self.client {
            changed.push("this computer’s VPN key");
        }
        if now.gateway != self.gateway {
            changed.push("gateway VPN key");
        }
        changed
    }
}

pub(super) fn load(dir: &Path) -> Result<Vec<Saved>, &'static str> {
    let parse = |data: &[u8]| {
        let list: Vec<Saved> = serde_json::from_slice(data).map_err(|_| INVALID)?;
        (list.len() <= LIMIT && list.iter().all(Saved::valid))
            .then_some(list)
            .ok_or(INVALID)
    };
    match store::read_bytes(dir, NAME).map_err(|_| INVALID)? {
        Some(data) => parse(&data),
        // Carry pairings from 1.6.5 over until the first save. An unreadable
        // old file only means starting without saved pairings.
        None => Ok(store::read_bytes(dir, OLD)
            .ok()
            .flatten()
            .and_then(|data| parse(&data).ok())
            .unwrap_or_default()),
    }
}

fn write(dir: &Path, list: &[Saved]) -> Result<(), &'static str> {
    let data = serde_json::to_vec(list).map_err(|_| FAILED)?;
    let existed = store::read_bytes(dir, NAME).map_err(|_| FAILED)?.is_some();
    store::write_bytes(dir, NAME, &data, existed).map_err(|_| FAILED)
}

/// Replace any pairing for the same gateway and keep the newest entries.
pub(super) fn remember(
    dir: &Path,
    list: &mut Vec<Saved>,
    saved: Saved,
) -> Result<(), &'static str> {
    if !saved.valid() {
        return Err(FAILED);
    }
    let mut next = list.clone();
    next.retain(|s| !(s.key == saved.key && s.account == saved.account));
    next.push(saved);
    if next.len() > LIMIT {
        next.drain(..next.len() - LIMIT);
    }
    write(dir, &next)?;
    *list = next;
    Ok(())
}

pub(super) fn forget(dir: &Path, list: &mut Vec<Saved>, g: &Gateway) -> Result<(), &'static str> {
    let mut next = list.clone();
    next.retain(|s| !s.matches(g));
    write(dir, &next)?;
    *list = next;
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use hopterm_vpn::{Identity, Ports, RP_BYTES, Setup};

    pub fn identity(seed: u8) -> Identity {
        use base64ct::{Base64, Encoding};
        Identity {
            wg: Base64::encode_string(&[seed; 32]),
            rp: Base64::encode_string(&vec![seed; RP_BYTES]),
        }
    }
    pub fn pair(server: Gateway, plan: Plan, own: u8, peer: u8) -> Pair {
        Pair {
            server,
            client: Setup {
                plan,
                own: identity(own),
                peer: identity(peer),
            },
        }
    }
    fn server(tab: u64, key: &str) -> Gateway {
        Gateway {
            tab,
            account: "u@203.0.113.7".into(),
            key: key.into(),
            host: "203.0.113.7".into(),
        }
    }
    fn plan(dns: &str) -> Plan {
        Plan::client("203.0.113.7", None, dns).unwrap()
    }

    #[test]
    fn pairings_store_public_fingerprints_and_detect_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(load(root).unwrap().is_empty());
        let reviewed = pair(server(1, "SHA256:host"), plan("1.1.1.1"), 1, 2);
        let mut list = Vec::new();
        remember(root, &mut list, Saved::from(&reviewed)).unwrap();
        let bytes = std::fs::read(root.join(NAME)).unwrap();
        assert!(bytes.len() < 1024, "only fingerprints are stored");
        let loaded = load(root).unwrap();
        assert_eq!(loaded, list);
        let saved = &loaded[0];
        // A different tab for the same pinned host and account still matches.
        assert!(saved.matches(&server(9, "SHA256:host")));
        let moved = plan("1.1.1.1").with_ports(Ports::new(51830).unwrap());
        assert_eq!(
            saved.changes(&pair(server(9, "SHA256:host"), moved, 1, 2)),
            ["VPN ports"]
        );
        assert!(!saved.matches(&server(1, "SHA256:other")));
        assert!(
            saved
                .changes(&pair(server(9, "SHA256:host"), plan("1.1.1.1"), 1, 2))
                .is_empty()
        );
        assert_eq!(
            saved.changes(&pair(server(1, "SHA256:other"), plan("8.8.8.8"), 3, 4)),
            [
                "SSH host key",
                "network settings",
                "this computer’s VPN key",
                "gateway VPN key"
            ]
        );
        // Re-pairing replaces the entry, and forgetting removes it.
        remember(
            root,
            &mut list,
            Saved::from(&pair(server(1, "SHA256:host"), plan("8.8.8.8"), 1, 5)),
        )
        .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(load(root).unwrap()[0].plan.dns, plan("8.8.8.8").dns);
        forget(root, &mut list, &server(3, "SHA256:host")).unwrap();
        assert!(list.is_empty() && load(root).unwrap().is_empty());
    }

    #[test]
    fn chosen_ports_go_to_a_new_file_and_old_pairings_carry_over() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old = Saved::from(&pair(server(1, "SHA256:old"), plan("1.1.1.1"), 1, 2));
        let v1 = serde_json::to_vec(&[&old]).unwrap();
        std::fs::write(root.join(OLD), &v1).unwrap();
        let mut list = load(root).unwrap();
        assert_eq!(list, [old]);
        let moved = plan("1.1.1.1").with_ports(Ports::new(51830).unwrap());
        let saved = Saved::from(&pair(server(1, "SHA256:new"), moved.clone(), 1, 3));
        remember(root, &mut list, saved).unwrap();
        // 1.6.5 keeps its own readable file, untouched.
        assert_eq!(std::fs::read(root.join(OLD)).unwrap(), v1);
        let loaded = load(root).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[1].plan, moved);
        let text = String::from_utf8(std::fs::read(root.join(NAME)).unwrap()).unwrap();
        assert!(text.contains(r#""ports":{"wg":51830,"rp":51831}"#));
        // A damaged old file never blocks a clean start.
        let fresh = tempfile::tempdir().unwrap();
        std::fs::write(fresh.path().join(OLD), b"junk").unwrap();
        assert!(load(fresh.path()).unwrap().is_empty());
    }

    #[test]
    fn pairings_never_change_the_workspace_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (store, w) = crate::model::Store::open(root).unwrap();
        store.save(&w).unwrap();
        let before = std::fs::read(root.join("workspace.json")).unwrap();
        let mut list = Vec::new();
        let reviewed = pair(server(1, "SHA256:host"), plan("1.1.1.1"), 1, 2);
        remember(root, &mut list, Saved::from(&reviewed)).unwrap();
        store.save(&w).unwrap();
        assert_eq!(std::fs::read(root.join("workspace.json")).unwrap(), before);
        drop(store);
        // Older versions read the same strict workspace format unchanged.
        crate::model::Store::open(root).unwrap();
    }

    #[test]
    fn damaged_or_oversized_pairing_files_are_refused_and_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut list = Vec::new();
        for n in 0..LIMIT + 3 {
            let saved = Saved::from(&pair(server(1, &format!("k{n}")), plan("1.1.1.1"), 1, 2));
            remember(root, &mut list, saved).unwrap();
        }
        assert_eq!(list.len(), LIMIT);
        assert_eq!(list[0].key, "k3");
        let mut bad = list[0].clone();
        bad.client = "secret\u{1b}".into();
        assert!(remember(root, &mut list, bad).is_err());
        std::fs::write(root.join(NAME), b"{\"unexpected\":1}").unwrap();
        assert_eq!(load(root), Err(INVALID));
        assert_eq!(
            std::fs::read(root.join(NAME)).unwrap(),
            b"{\"unexpected\":1}"
        );
    }
}
