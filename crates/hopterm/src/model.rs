use base64ct::{Base64Unpadded, Encoding};
use hopterm_vault::{Binding, Vault};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub type Secret = Zeroizing<String>;
pub type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Midnight,
    Paper,
    Classic,
}
#[derive(Clone, Serialize, Deserialize)]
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
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Address {
    pub name: String,
    pub group: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub method: Method,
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
        for s in [&self.name, &self.group, &self.user] {
            if s.len() > 160
                || s.contains(char::is_control)
                || s.contains([
                    '\u{202a}', '\u{202b}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}',
                    '\u{2068}',
                ])
            {
                return Err("Check the length and characters in the profile.");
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
pub struct Profile {
    pub id: Uuid,
    pub address: Address,
    pub key: PathBuf,
    pub credential: Option<Credential>,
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
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub id: Uuid,
    pub fingerprint: String,
    pub sealed: Option<Vec<u8>>,
}
pub fn decode(hash: &str) -> Result<[u8; 32]> {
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
        if let Some(bytes) = &self.sealed {
            vault
                .as_mut()
                .ok_or("Set up the vault first")?
                .with_password(&self.binding(a)?, bytes, |v| {
                    std::str::from_utf8(v)
                        .map(|s| Secret::new(s.to_owned()))
                        .map_err(|_| "Invalid password record")
                })
                .map_err(|_| "Unlock the vault or re-enter your password")?
        } else {
            self.entry(a)?
                .get_password()
                .map(Secret::new)
                .map_err(|_| "Unable to read the system keychain. Enter your password manually.")
        }
    }
    pub fn store(
        a: &Address,
        fingerprint: String,
        secret: &str,
        vault: Option<&mut Vault>,
    ) -> Result<Self> {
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
            c.entry(a)?
                .set_password(secret)
                .map_err(|_| "Unable to save to the system keychain")?;
        }
        Ok(c)
    }
    pub fn delete(&self, a: &Address) -> Result<()> {
        if self.sealed.is_none() {
            self.entry(a)?
                .delete_credential()
                .map_err(|_| "Remove the old HopTerm entry from your system keychain manually.")?
        }
        Ok(())
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub settings: Settings,
    pub hosts: Vec<Profile>,
    pub trust: BTreeMap<String, String>,
    pub header: Option<Vec<u8>>,
}
pub struct Store {
    location: PathBuf,
    _guard: fs::File,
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
        let w = match fs::read(&location) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Workspace::default(),
            Err(e) => return Err(e),
        };
        Ok((
            Self {
                location,
                _guard: guard,
            },
            w,
        ))
    }
    pub fn save(&self, w: &Workspace) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(self.location.parent().unwrap())?;
        file.write_all(&serde_json::to_vec_pretty(w)?)?;
        file.as_file().sync_all()?;
        file.persist(&self.location)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_is_exclusive_and_recovers() {
        let d = tempfile::tempdir().unwrap();
        let (store, mut w) = Store::open(d.path()).unwrap();
        assert!(Store::open(d.path()).is_err());
        w.hosts.push(Profile::default());
        store.save(&w).unwrap();
        store.save(&w).unwrap();
        drop(store);
        assert_eq!(Store::open(d.path()).unwrap().1.hosts[0].id, w.hosts[0].id);
        fs::write(d.path().join("workspace.json"), b"?").unwrap();
        assert!(Store::open(d.path()).is_err());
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
