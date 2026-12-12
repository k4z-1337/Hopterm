//! The address and credentials travel together in the system keychain. Changing
//! a label in the workspace cannot redirect a saved login to another database.
use super::*;
#[cfg(test)]
use crate::model::test_keychain as keyring;
use hopterm_backup::direct::{Database, Engine, Login};
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub(super) enum Backend {
    #[default]
    Postgres,
    MySql,
    Mongo,
}
impl Backend {
    pub fn port(self) -> u16 {
        match self {
            Self::Postgres => 5432,
            Self::MySql => 3306,
            Self::Mongo => 27017,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::Mongo => "MongoDB",
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Account {
    pub engine: Backend,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: String,
    pub encryption: String,
    pub auth_source: String,
    pub srv: bool,
    #[cfg(test)]
    pub forwarded: bool,
    pub include: bool,
}
impl Default for Account {
    fn default() -> Self {
        Self {
            engine: Backend::Postgres,
            host: String::new(),
            port: 5432,
            database: "hopterm_sync".into(),
            user: String::new(),
            password: String::new(),
            encryption: String::new(),
            auth_source: "admin".into(),
            srv: false,
            #[cfg(test)]
            forwarded: false,
            include: false,
        }
    }
}
impl Drop for Account {
    fn drop(&mut self) {
        self.password.zeroize();
        self.encryption.zeroize();
    }
}
impl Account {
    pub fn label(&self) -> String {
        let port = if self.srv {
            String::new()
        } else {
            format!(":{}", self.port)
        };
        format!(
            "{} · {}@{}{}/{}",
            self.engine.label(),
            self.user,
            self.host,
            port,
            self.database
        )
    }
    pub fn secret(&self) -> &str {
        if self.encryption.is_empty() {
            &self.password
        } else {
            &self.encryption
        }
    }
    pub fn connect(&self, create: bool) -> Result<Database> {
        Login {
            engine: match self.engine {
                Backend::Postgres => Engine::Postgres,
                Backend::MySql => Engine::MySql,
                Backend::Mongo if self.srv => Engine::MongoSrv,
                Backend::Mongo => Engine::Mongo,
            },
            host: &self.host,
            port: self.port,
            database: &self.database,
            user: &self.user,
            password: &self.password,
            #[cfg(test)]
            local_forward: self.forwarded,
            #[cfg(not(test))]
            local_forward: false,
            auth_source: &self.auth_source,
        }
        .connect(create)
    }
    pub fn discover(&self, create: bool) -> Result<Option<Remote>> {
        let record = self.connect(create)?.latest(self.secret())?;
        record
            .map(|r| {
                Ok(Remote {
                    revision: r.revision,
                    snapshot: Snapshot::parse(&r.bytes)?,
                })
            })
            .transpose()
    }
    pub fn push(&self, revision: u64, export: Export) -> Result<u64> {
        let bytes = export.encode()?;
        self.connect(false)?.save(self.secret(), revision, &bytes)
    }
}
const KEYCHAIN: &str = "Could not access the system keychain. Unlock it or use this session only.";
fn entry(id: Uuid) -> Result<keyring::Entry> {
    keyring::Entry::new("HopTerm", &format!("sync-{id}")).map_err(|_| KEYCHAIN)
}
pub(super) fn remember(account: &Account) -> Result<Uuid> {
    let id = Uuid::new_v4();
    let key = entry(id)?;
    let json = Secret::new(serde_json::to_string(account).map_err(|_| KEYCHAIN)?);
    key.set_password(&json).map_err(|_| KEYCHAIN)?;
    if !key.get_password().map(Secret::new).is_ok_and(|s| s == json) {
        let _ = key.delete_credential();
        return Err(KEYCHAIN);
    }
    Ok(id)
}
pub(super) fn recall(id: Uuid) -> Result<Account> {
    let json = Secret::new(entry(id)?.get_password().map_err(|_| KEYCHAIN)?);
    serde_json::from_str(&json).map_err(|_| KEYCHAIN)
}
pub(super) fn forget(id: Uuid) -> Result<()> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err("Unable to remove the database login. Unlock the keychain and retry."),
    }
}
