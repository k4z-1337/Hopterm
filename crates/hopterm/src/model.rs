use base64ct::{Base64Unpadded, Encoding};
use hopterm_vault::{Binding, Vault};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(test)]
pub(crate) mod test_keychain;
#[cfg(test)]
use test_keychain as keyring;

pub type Secret = Zeroizing<String>;
pub type Result<T> = std::result::Result<T, &'static str>;
pub const MAX_PROFILES: usize = 4096;
const WORKSPACE_LIMIT: u64 = 128 * 1024 * 1024;
const SAVE_FAILED: &str = "Could not save workspace.json. Your saved profiles have not changed.";
pub const CLEANUP_FAILED: &str = "Could not roll back a keychain write. Remove the new HopTerm entry from your system keychain manually.";

// Call only with a freshly allocated entry. A provider can lose the reply
// after accepting a write, or silently truncate the secret.
pub(super) fn write_new_entry(
    entry: &keyring::Entry,
    value: &str,
    failure: &'static str,
) -> Result<()> {
    if entry.set_password(value).is_ok()
        && entry
            .get_password()
            .map(Secret::new)
            .is_ok_and(|s| s.as_str() == value)
    {
        return Ok(());
    }
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Err(failure),
        Err(_) => Err(CLEANUP_FAILED),
    }
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Midnight,
    Paper,
    Classic,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub theme: Theme,
    pub font: f32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Midnight,
            font: 16.,
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Method {
    #[default]
    Agent,
    Password,
    Key,
    Interactive,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub name: String,
    pub group: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub method: Method,
    /// Exact account and endpoint of a required live SSH gateway. This is a
    /// routing constraint only. Imported settings never establish host trust.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub monitor: bool,
    pub bash: bool,
}
impl Address {
    pub fn normalize(&mut self) -> Result<()> {
        self.host = self
            .host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        self.user = self.user.trim().into();
        if let Ok(ip) = self.host.parse::<std::net::IpAddr>() {
            self.host = ip.to_string();
        } else if self.host.len() > 253
            || !self.host.bytes().any(|c| c.is_ascii_alphabetic())
            || self.host.split('.').any(|part| {
                part.is_empty()
                    || part.len() > 63
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return Err("Enter a DNS name or IP address without ssh:// or a port.");
        }
        if self.port == 0
            || self.user.is_empty()
            || self.user.len() > 128
            || self.user.contains(char::is_whitespace)
            || self.user.starts_with('-')
        {
            return Err("Enter a username and a port from 1 to 65535.");
        }
        // A valid DNS address can exceed the custom label limit. A blank
        // label uses that address and must remain valid after reopening.
        let custom = if self.name == self.host {
            ""
        } else {
            self.name.as_str()
        };
        for s in [custom, &self.group, &self.user] {
            if s.len() > 160
                || s.contains(char::is_control)
                || s.contains([
                    '\u{202a}', '\u{202b}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
                    '\u{2068}', '\u{2069}', '\u{202c}', '\u{200e}', '\u{200f}', '\u{061c}',
                ])
            {
                return Err("Check the length and characters in the profile.");
            }
        }
        if let Some(via) = &self.via {
            const BAD_JUMP: &str = "Select another jump host or choose Direct.";
            let (user, endpoint) = via.rsplit_once('@').ok_or(BAD_JUMP)?;
            let (host, port) = endpoint.rsplit_once(':').ok_or(BAD_JUMP)?;
            let mut gateway = Self {
                user: user.into(),
                host: host.into(),
                port: port.parse().map_err(|_| BAD_JUMP)?,
                ..Default::default()
            };
            gateway.normalize().map_err(|_| BAD_JUMP)?;
            if gateway.target() != *via || self.target() == *via {
                return Err(BAD_JUMP);
            }
        }
        self.name = self.name.trim().into();
        self.group = self.group.trim().into();
        if self.name.is_empty() {
            self.name = self.host.clone();
        }
        Ok(())
    }
    pub fn endpoint(&self) -> String {
        format!("[{}]:{}", self.host, self.port)
    }
    pub fn target(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: Uuid,
    pub address: Address,
    pub key: PathBuf,
    pub credential: Option<Credential>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<crate::tunnels::Preset>,
}
impl Profile {
    pub fn same_route(&self, other: &Self) -> bool {
        self.id == other.id
            && self.address.user == other.address.user
            && self.address.host == other.address.host
            && self.address.port == other.address.port
            && self.address.via == other.address.via
    }
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            address: Address {
                port: 22,
                monitor: true,
                bash: true,
                ..Default::default()
            },
            key: Default::default(),
            credential: None,
            presets: Vec::new(),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub id: Uuid,
    pub fingerprint: String,
    // Explicit null means keychain. A missing field must never select a fallback.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub sealed: Option<Vec<u8>>,
}
pub fn decode(hash: &str) -> Result<[u8; 32]> {
    if hash.len() != "SHA256:".len() + 43 {
        return Err("Invalid key length");
    }
    Base64Unpadded::decode_vec(hash.strip_prefix("SHA256:").ok_or("Invalid host key")?)
        .map_err(|_| "Invalid fingerprint")?
        .try_into()
        .map_err(|_| "Invalid key length")
}
impl Credential {
    fn binding<'a>(&self, a: &'a Address) -> Result<Binding<'a>> {
        Ok(Binding {
            record_id: *self.id.as_bytes(),
            host_key_sha256: decode(&self.fingerprint)?,
            host: &a.host,
            port: a.port,
            username: &a.user,
        })
    }
    fn entry(&self, a: &Address) -> Result<keyring::Entry> {
        let target = format!(
            "{}:{}:{}:{}",
            self.id,
            self.fingerprint,
            a.endpoint(),
            a.user
        );
        keyring::Entry::new("HopTerm", &target).map_err(|_| "System keychain is unavailable")
    }
    pub fn read(&self, a: &Address, vault: &mut Option<Vault>) -> Result<Secret> {
        if a.method != Method::Password {
            return Err("This profile does not use password authentication.");
        }
        let binding = self.binding(a)?;
        if let Some(bytes) = &self.sealed {
            vault
                .as_mut()
                .ok_or("Set up the vault first")?
                .with_password(&binding, bytes, |v| {
                    std::str::from_utf8(v)
                        .map(|s| Secret::new(s.to_owned()))
                        .map_err(|_| "Invalid password record")
                })
                .map_err(|_| "Unlock the vault or re-enter your password")?
        } else {
            self.entry(a)?
                .get_password()
                .map(Secret::new)
                .and_then(|s| {
                    if (1..=hopterm_vault::MAX_SECRET).contains(&s.len()) {
                        Ok(s)
                    } else {
                        Err(keyring::Error::NoEntry)
                    }
                })
                .map_err(|_| "Unable to read the system keychain. Enter your password manually.")
        }
    }
    pub fn store(
        a: &Address,
        fingerprint: String,
        secret: &str,
        vault: Option<&mut Vault>,
    ) -> Result<Self> {
        if a.method != Method::Password || !(1..=hopterm_vault::MAX_SECRET).contains(&secret.len())
        {
            return Err("Cannot store this password. Check the profile and password length.");
        }
        decode(&fingerprint)?;
        let mut c = Self {
            id: Uuid::new_v4(),
            fingerprint,
            sealed: None,
        };
        if let Some(v) = vault {
            c.sealed = Some(
                v.seal(&c.binding(a)?, secret.as_bytes().to_vec())
                    .map_err(|_| "Vault locked or could not store password")?,
            );
        } else {
            write_new_entry(
                &c.entry(a)?,
                secret,
                "The system keychain could not save and verify the password.",
            )?;
        }
        Ok(c)
    }
    pub fn delete(&self, a: &Address) -> Result<()> {
        if self.sealed.is_none() {
            match self.entry(a)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => (),
                Err(_) => {
                    return Err("Remove the old HopTerm entry from your system keychain manually.");
                }
            }
        }
        Ok(())
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    // Local security preference. Never import it from sync or a backup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_vault_on_switch: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep_vault_idle: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_download_recovery: bool,
    // This local binding never goes into a portable snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_binding: Option<Uuid>,
    pub settings: Settings,
    pub hosts: Vec<Profile>,
    pub trust: BTreeMap<String, String>,
    pub header: Option<Vec<u8>>,
}
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum VaultLock {
    Switch,
    Idle,
    Session,
}

impl VaultLock {
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Switch => "Locks on app switch or after five idle minutes.",
            Self::Idle => "Locks after five idle minutes. Switching apps keeps it open.",
            Self::Session => {
                "Stays unlocked until you lock it or quit. Use only on a private device."
            }
        }
    }
}

impl Workspace {
    // Keep the original on-switch preference readable. A missing or
    // inconsistent session flag must never weaken the previous default.
    pub fn vault_lock(&self) -> VaultLock {
        match (self.keep_vault_on_switch, self.keep_vault_idle) {
            (false, _) => VaultLock::Switch,
            (true, false) => VaultLock::Idle,
            (true, true) => VaultLock::Session,
        }
    }

    pub fn set_vault_lock(&mut self, policy: VaultLock) {
        self.keep_vault_on_switch = policy != VaultLock::Switch;
        self.keep_vault_idle = policy == VaultLock::Session;
    }

    fn validate(&self) -> io::Result<()> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid workspace data");
        if self.hosts.len() > MAX_PROFILES
            || !(10.0..=28.0).contains(&self.settings.font)
            || self
                .header
                .as_ref()
                .is_some_and(|h| Vault::from_header(h).is_err())
            || self.trust.values().any(|s| decode(s).is_err())
        {
            return Err(invalid());
        }
        let mut profiles = HashSet::new();
        let mut credentials = HashSet::new();
        for profile in &self.hosts {
            let mut address = profile.address.clone();
            if !profiles.insert(profile.id)
                || address.normalize().is_err()
                || address.host != profile.address.host
                || address.user != profile.address.user
                || !crate::tunnels::Preset::valid_list(&profile.presets)
            {
                return Err(invalid());
            }
            if let Some(c) = &profile.credential
                && (!credentials.insert(c.id)
                    || address.method != Method::Password
                    || decode(&c.fingerprint).is_err()
                    || c.sealed.as_ref().is_some_and(|sealed| {
                        self.header.is_none() || Vault::validate_record(sealed).is_err()
                    }))
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    // A failed replacement must never remove a password the saved workspace still references.
    fn retire(&self, profile: &Profile) -> Result<()> {
        if let Some(c) = &profile.credential
            && !self
                .hosts
                .iter()
                .any(|p| p.credential.as_ref().is_some_and(|x| x.id == c.id))
        {
            c.delete(&profile.address)?;
        }
        Ok(())
    }
}
pub struct Store {
    location: PathBuf,
    _guard: fs::File,
    saves: std::cell::Cell<u64>,
}
impl Store {
    pub fn open(dir: &Path) -> io::Result<(Self, Workspace)> {
        fs::create_dir_all(dir)?;
        let guard = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("session.lock"))?;
        guard.try_lock()?;
        let location = dir.join("workspace.json");
        let w = match fs::File::open(&location) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(WORKSPACE_LIMIT + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > WORKSPACE_LIMIT {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Workspace exceeds size limit",
                    ));
                }
                serde_json::from_slice(&bytes)?
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Workspace::default(),
            Err(e) => return Err(e),
        };
        w.validate()?;
        Ok((
            Self {
                location,
                _guard: guard,
                saves: std::cell::Cell::new(0),
            },
            w,
        ))
    }
    pub fn generation(&self) -> u64 {
        self.saves.get()
    }
    pub fn save(&self, w: &Workspace) -> io::Result<()> {
        w.validate()?;
        let bytes = serde_json::to_vec(w)?;
        if bytes.len() as u64 > WORKSPACE_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Workspace exceeds size limit",
            ));
        }
        let mut file = tempfile::NamedTempFile::new_in(self.location.parent().unwrap())?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&self.location)?;
        self.saves.set(self.saves.get().wrapping_add(1));
        Ok(())
    }
    pub fn save_vault(&self, work: &mut Workspace, vault: &Vault) -> io::Result<()> {
        if let Some(header) = &work.header {
            if header == vault.header() {
                return Ok(());
            }
            if !vault.same_identity(header) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unrelated vault",
                ));
            }
        }
        let old = work.header.replace(vault.header().to_vec());
        if let Err(e) = self.save(work) {
            work.header = old;
            return Err(e);
        }
        Ok(())
    }

    pub fn save_profile(&self, w: &mut Workspace, mut p: Profile) -> Result<Option<&'static str>> {
        let index = w.hosts.iter().position(|h| h.id == p.id);
        // Editors and live tabs can hold an older profile snapshot. Preserve
        // the latest preset list only while its complete route still matches.
        p.presets = index
            .map(|i| &w.hosts[i])
            .filter(|old| old.same_route(&p))
            .map(|old| old.presets.clone())
            .unwrap_or_default();
        let old = if let Some(i) = index {
            Some(std::mem::replace(&mut w.hosts[i], p))
        } else {
            w.hosts.push(p);
            None
        };
        if self.save(w).is_err() {
            let failed = match (index, old) {
                (Some(i), Some(old)) => std::mem::replace(&mut w.hosts[i], old),
                _ => w.hosts.pop().unwrap(),
            };
            w.retire(&failed).map_err(|_| CLEANUP_FAILED)?;
            return Err(SAVE_FAILED);
        }
        Ok(old.and_then(|p| w.retire(&p).err()))
    }

    pub fn remove_profile(&self, w: &mut Workspace, id: Uuid) -> Result<Option<&'static str>> {
        let Some(index) = w.hosts.iter().position(|h| h.id == id) else {
            return Ok(None);
        };
        let old = w.hosts.remove(index);
        if self.save(w).is_err() {
            w.hosts.insert(index, old);
            return Err(SAVE_FAILED);
        }
        Ok(w.retire(&old).err())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn login() -> Profile {
        let mut p = Profile::default();
        p.address.host = "synthetic.test".into();
        p.address.user = "guest".into();
        p.address.method = Method::Password;
        p
    }
    fn save_password(p: &mut Profile, value: &str) {
        p.credential = Some(
            Credential::store(
                &p.address,
                format!("SHA256:{}", "A".repeat(43)),
                value,
                None,
            )
            .unwrap(),
        );
    }

    #[test]
    fn failed_profile_edits_keep_old_logins_and_retire_only_new_entries() {
        test_keychain::reset();
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut w) = Store::open(dir.path()).unwrap();
        let mut p = login();
        save_password(&mut p, "before");
        assert_eq!(store.save_profile(&mut w, p.clone()), Ok(None));
        let path = store.location.clone();
        let original = fs::read(&path).unwrap();
        store.location = dir.path().join("unavailable/workspace.json");
        assert!(store.save_profile(&mut w, p.clone()).is_err());
        assert!(store.remove_profile(&mut w, p.id).is_err());
        save_password(&mut p, "after");
        assert_eq!(test_keychain::count(), 2);
        assert!(store.save_profile(&mut w, p.clone()).is_err());
        assert_eq!(test_keychain::count(), 1);
        assert_eq!(w.hosts.len(), 1);
        assert_eq!(
            w.hosts[0]
                .credential
                .as_ref()
                .unwrap()
                .read(&p.address, &mut None)
                .unwrap()
                .as_str(),
            "before"
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        store.location = path;
        save_password(&mut p, "replacement");
        assert_eq!(store.save_profile(&mut w, p.clone()), Ok(None));
        assert_eq!(test_keychain::count(), 1);
        test_keychain::refuse_delete();
        assert!(matches!(store.remove_profile(&mut w, p.id), Ok(Some(_))));
        assert!(w.hosts.is_empty());
        test_keychain::reset();
    }

    #[test]
    fn unavailable_or_lossy_keychain_never_creates_a_profile_credential() {
        test_keychain::reset();
        test_keychain::lose_write();
        let a = login().address;
        let hash = format!("SHA256:{}", "A".repeat(43));
        assert!(Credential::store(&a, hash.clone(), "fake", None).is_err());
        assert_eq!(test_keychain::count(), 0);
        test_keychain::reset();
        assert!(Credential::store(&a, "invalid".into(), "fake", None).is_err());
        assert!(Credential::store(&a, hash, "", None).is_err());
        assert_eq!(test_keychain::count(), 0);
    }

    #[test]
    fn failed_write_acknowledgement_rolls_back_only_the_new_password() {
        test_keychain::reset();
        let mut p = login();
        save_password(&mut p, "original");
        test_keychain::lose_acknowledgement();
        let original = p.credential.as_ref().unwrap();
        let replace = || Credential::store(&p.address, original.fingerprint.clone(), "new", None);
        assert!(replace().is_err());
        assert_eq!(test_keychain::count(), 1);
        assert_eq!(
            original.read(&p.address, &mut None).unwrap().as_str(),
            "original"
        );
        test_keychain::refuse_delete();
        assert_eq!(replace().err(), Some(CLEANUP_FAILED));
        test_keychain::reset();
    }

    #[test]
    fn failed_vault_creation_and_rotation_preserve_durable_header() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut w) = Store::open(dir.path()).unwrap();
        let path = store.location.clone();
        let unavailable = dir.path().join("unavailable/workspace.json");
        let phrase = "synthetic vault only";
        let mut vault = Vault::create(phrase.into()).unwrap();
        store.location = unavailable.clone();
        assert!(store.save_vault(&mut w, &vault).is_err());
        assert!(w.header.is_none());
        store.location = path.clone();
        store.save_vault(&mut w, &vault).unwrap();
        let old = w.header.clone();
        vault
            .change_passphrase(phrase.into(), "replacement synthetic vault".into())
            .unwrap();
        store.location = unavailable;
        assert!(store.save_vault(&mut w, &vault).is_err());
        assert_eq!(w.header, old);
        drop(store);
        let (store, mut w) = Store::open(dir.path()).unwrap();
        assert_eq!(w.header, old);
        assert_ne!(w.header.as_deref(), Some(vault.header()));
        store.save_vault(&mut w, &vault).unwrap();
        assert_eq!(w.header.as_deref(), Some(vault.header()));
    }

    #[test]
    fn corrupt_credentials_and_duplicate_ids_fail_before_keyring_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let mut p = login();
        p.credential = Some(Credential {
            id: Uuid::new_v4(),
            fingerprint: format!("SHA256:{}", "A".repeat(43)),
            sealed: None,
        });
        let mut w = Workspace {
            hosts: vec![p.clone()],
            ..Default::default()
        };
        let mut document = serde_json::to_value(&w).unwrap();
        document["hosts"][0]["credential"]
            .as_object_mut()
            .unwrap()
            .remove("sealed");
        let original = serde_json::to_vec(&document).unwrap();
        fs::write(&path, &original).unwrap();
        assert!(Store::open(dir.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        w.hosts.push(p);
        assert!(w.validate().is_err());
        w.hosts[1].id = Uuid::new_v4();
        assert!(w.validate().is_err());
        w.hosts.pop();
        w.hosts[0].credential.as_mut().unwrap().sealed = Some(vec![0; 48]);
        assert!(w.validate().is_err());
        w.header = Some(vec![0; 108]);
        assert!(w.validate().is_err());
    }
    #[test]
    fn workspace_is_exclusive_and_recovers() {
        let d = tempfile::tempdir().unwrap();
        let (store, mut w) = Store::open(d.path()).unwrap();
        assert!(Store::open(d.path()).is_err());
        let mut profile = Profile::default();
        profile.address.host = "atlas".into();
        profile.address.user = "alex".into();
        w.hosts.push(profile);
        store.save(&w).unwrap();
        store.save(&w).unwrap();
        drop(store);
        assert_eq!(Store::open(d.path()).unwrap().1.hosts[0].id, w.hosts[0].id);
        fs::write(d.path().join("workspace.json"), b"?").unwrap();
        assert!(Store::open(d.path()).is_err());
    }
    #[test]
    fn automatic_labels_allow_full_dns_names_but_validate_custom_input_before_trimming() {
        let mut a = Address {
            host: ["a".repeat(61), "b".repeat(61), "c".repeat(61)].join("."),
            user: "test".into(),
            port: 22,
            ..Default::default()
        };
        a.normalize().unwrap();
        assert_eq!(a.name, a.host);
        a.normalize().unwrap();
        for name in [" bad\n".into(), " ".repeat(161), "a\u{202e}b".into()] {
            a.name = name;
            assert!(a.normalize().is_err());
        }
    }

    #[test]
    fn normalize_rejects_host_syntax() {
        let mut a = Address {
            user: "root".into(),
            port: 22,
            ..Default::default()
        };
        for bad in [
            "-oProxyCommand",
            "user@host",
            "10.0.0.1:2",
            "ssh://site",
            "\n",
            "a b",
        ] {
            a.host = bad.into();
            assert!(a.normalize().is_err())
        }
        a.host = "[::1]".into();
        a.normalize().unwrap();
        assert_eq!(a.endpoint(), "[::1]:22");
    }
}
