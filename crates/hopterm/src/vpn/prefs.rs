//! VPN choices that are not part of a pairing: the DNS override, selected
//! networks instead of a full tunnel, and which desktop version last
//! refreshed the Windows tools. Kept in their own file so the strict
//! workspace and pairing formats, which older versions read, never change.
//! Unknown fields are ignored and every field is optional, so newer and
//! older versions can share the file.
use crate::resume::store;
use serde::{Deserialize, Serialize};
use std::{net::Ipv4Addr, path::Path};

const NAME: &str = "vpn-prefs-v1.json";
/// Used for a full tunnel unless the user picks another server.
pub(super) const DEFAULT_DNS: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
const FAILED: &str = "Could not save the VPN settings.";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Prefs {
    /// DNS through a full tunnel. Absent means [`DEFAULT_DNS`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns: Option<Ipv4Addr>,
    /// Comma-separated IPv4 networks for Selected networks. Absent means a
    /// full tunnel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub networks: Option<String>,
    /// The desktop version that last refreshed the Windows tools on its own,
    /// so a release whose helper predates the version probe refreshes once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools_for: Option<String>,
}

impl Prefs {
    pub fn dns(&self) -> Ipv4Addr {
        self.dns.unwrap_or(DEFAULT_DNS)
    }
    /// Empty or the default address both mean "use the default".
    pub fn set_dns(&mut self, text: &str) -> Result<(), &'static str> {
        let text = text.trim();
        self.dns = if text.is_empty() {
            None
        } else {
            let ip = text
                .parse::<Ipv4Addr>()
                .map_err(|_| "Enter an IPv4 DNS server, such as 9.9.9.9, or leave it empty.")?;
            if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.is_broadcast() {
                return Err("Choose a DNS server that is reachable through the VPN.");
            }
            (ip != DEFAULT_DNS).then_some(ip)
        };
        Ok(())
    }
    fn sane(mut self) -> Self {
        if self
            .networks
            .as_ref()
            .is_some_and(|n| n.len() > 512 || n.contains(char::is_control))
        {
            self.networks = None;
        }
        if self
            .tools_for
            .as_ref()
            .is_some_and(|v| v.len() > 32 || !v.bytes().all(|b| b.is_ascii_graphic()))
        {
            self.tools_for = None;
        }
        self
    }
}

/// A missing or unreadable file means the defaults. The file is never
/// rewritten unless the user changes a setting.
pub(super) fn load(dir: &Path) -> Prefs {
    store::read_bytes(dir, NAME)
        .ok()
        .flatten()
        .and_then(|data| serde_json::from_slice::<Prefs>(&data).ok())
        .map(Prefs::sane)
        .unwrap_or_default()
}

pub(super) fn save(dir: &Path, prefs: &Prefs) -> Result<(), &'static str> {
    let data = serde_json::to_vec(prefs).map_err(|_| FAILED)?;
    let existed = store::read_bytes(dir, NAME).map_err(|_| FAILED)?.is_some();
    store::write_bytes(dir, NAME, &data, existed).map_err(|_| FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_defaults_to_cloudflare_and_an_override_persists() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut prefs = load(root);
        assert_eq!(prefs, Prefs::default());
        assert_eq!(prefs.dns(), DEFAULT_DNS);
        prefs.set_dns(" 9.9.9.9 ").unwrap();
        save(root, &prefs).unwrap();
        assert_eq!(load(root).dns(), Ipv4Addr::new(9, 9, 9, 9));
        // Empty and the default itself both go back to "default".
        prefs.set_dns("").unwrap();
        assert_eq!(prefs.dns, None);
        prefs.set_dns("1.1.1.1").unwrap();
        assert_eq!(prefs.dns, None);
        save(root, &prefs).unwrap();
        assert_eq!(std::fs::read(root.join(NAME)).unwrap(), b"{}");
        for bad in ["dns.example", "0.0.0.0", "127.0.0.1", "224.0.0.1", "1.1.1"] {
            assert!(prefs.set_dns(bad).is_err(), "{bad}");
        }
        assert_eq!(prefs.dns, None);
    }

    #[test]
    fn old_new_and_damaged_preference_files_load_safely() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // A newer version may add fields. They are ignored, not refused.
        std::fs::write(
            root.join(NAME),
            br#"{"dns":"8.8.8.8","networks":"10.0.0.0/8","future":{"x":1}}"#,
        )
        .unwrap();
        let prefs = load(root);
        assert_eq!(prefs.dns, Some(Ipv4Addr::new(8, 8, 8, 8)));
        assert_eq!(prefs.networks.as_deref(), Some("10.0.0.0/8"));
        // Damage never blocks Connect: the defaults apply and the file stays.
        std::fs::write(root.join(NAME), b"{not json").unwrap();
        assert_eq!(load(root), Prefs::default());
        assert_eq!(std::fs::read(root.join(NAME)).unwrap(), b"{not json");
        std::fs::write(root.join(NAME), br#"{"networks":"10.0.0.0/8\u001b"}"#).unwrap();
        assert_eq!(load(root).networks, None);
    }

    #[test]
    fn preferences_never_touch_the_workspace_or_pairing_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (store, w) = crate::model::Store::open(root).unwrap();
        store.save(&w).unwrap();
        let before = std::fs::read(root.join("workspace.json")).unwrap();
        let prefs = Prefs {
            dns: Some(Ipv4Addr::new(9, 9, 9, 9)),
            networks: Some("10.40.0.0/16".into()),
            tools_for: Some("1.6.9".into()),
        };
        save(root, &prefs).unwrap();
        assert_eq!(load(root), prefs);
        assert_eq!(std::fs::read(root.join("workspace.json")).unwrap(), before);
        assert!(!root.join("vpn-pairings-v2.json").exists());
        drop(store);
        crate::model::Store::open(root).unwrap();
    }
}
