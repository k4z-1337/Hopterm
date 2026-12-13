//! Direct desktop sync. No service token or local storage fallback. A read or
//! a compare-and-append opens one short-lived, authenticated database handle.
use super::{Result, STORAGE_ERROR, Snapshot, Store, crypto, mongo, mysql, postgres, wire};
pub use crate::crypto::validate_sync_password;
use std::net::IpAddr;
use zeroize::Zeroizing;

pub const CONFLICT: &str = "The database changed elsewhere. Reconnect to review it before syncing.";
const TARGET_ERROR: &str = "Enter a database hostname or IP, port and login. Do not paste a URL.";
const RESERVED: &str =
    "Use a dedicated database such as hopterm_sync (lowercase letters, digits and underscores).";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Postgres,
    MySql,
    Mongo,
    MongoSrv,
}

pub struct Login<'a> {
    pub engine: Engine,
    pub host: &'a str,
    pub port: u16,
    pub database: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    pub auth_source: &'a str,
    /// An explicit exception for an SSH forward or a local test database only.
    pub local_forward: bool,
}
fn name_valid(name: &str) -> bool {
    name.len() <= 48
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}
fn encode(out: &mut String, value: &str) {
    use std::fmt::Write;
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char)
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}
impl Login<'_> {
    fn url(&self) -> Result<Zeroizing<String>> {
        if !name_valid(self.database)
            || matches!(
                self.database,
                "admin"
                    | "local"
                    | "config"
                    | "postgres"
                    | "template0"
                    | "template1"
                    | "mysql"
                    | "information_schema"
                    | "performance_schema"
                    | "sys"
            )
        {
            return Err(RESERVED);
        }
        if self.user.trim().is_empty()
            || self.user.len() > 128
            || validate_sync_password(self.password).is_err()
            || self
                .user
                .chars()
                .chain(self.password.chars())
                .any(char::is_control)
            || self.port == 0
        {
            return Err(TARGET_ERROR);
        }
        let host = self.host;
        let ip = host.parse::<IpAddr>().ok();
        if ip.is_none()
            && (host.len() > 253
                || !host.bytes().any(|c| c.is_ascii_alphabetic())
                || host.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                }))
        {
            return Err(TARGET_ERROR);
        }
        if self.local_forward && (host != "127.0.0.1" || matches!(self.engine, Engine::MongoSrv)) {
            return Err(
                "Only an explicit 127.0.0.1 forward can use a local connection without TLS.",
            );
        }
        let mut url = Zeroizing::new(String::with_capacity(
            1024 + 3 * (self.user.len() + self.password.len()),
        ));
        url.push_str(match self.engine {
            Engine::Postgres => "postgresql://",
            Engine::MySql => "mysql://",
            Engine::Mongo => "mongodb://",
            Engine::MongoSrv => "mongodb+srv://",
        });
        encode(&mut url, self.user);
        url.push(':');
        encode(&mut url, self.password);
        url.push('@');
        if matches!(ip, Some(IpAddr::V6(_))) {
            url.push('[');
            url.push_str(host);
            url.push(']');
        } else {
            url.push_str(host);
        }
        if self.engine != Engine::MongoSrv {
            url.push(':');
            url.push_str(&self.port.to_string());
        }
        url.push('/');
        url.push_str(self.database);
        if matches!(self.engine, Engine::Mongo | Engine::MongoSrv) {
            if !name_valid(self.auth_source) {
                return Err("Enter a valid MongoDB authentication database.");
            }
            url.push_str("?authSource=");
            url.push_str(self.auth_source);
            if self.local_forward {
                url.push_str("&directConnection=true");
            }
        }
        Ok(url)
    }
    pub fn connect(&self, create: bool) -> Result<Database> {
        let url = self.url()?;
        let connect = match self.engine {
            Engine::Postgres => postgres::direct,
            Engine::MySql => mysql::direct,
            Engine::Mongo | Engine::MongoSrv => mongo::direct,
        };
        let inner = connect(&url, self.local_forward, create)?;
        Ok(Database { inner })
    }
}

pub struct Database {
    inner: Box<dyn Store>,
}
pub struct Record {
    pub revision: u64,
    pub bytes: Zeroizing<Vec<u8>>,
}

impl Database {
    /// A missing row is only an empty history if the revision counter agrees.
    pub fn latest(&mut self, password: &str) -> Result<Option<Record>> {
        validate_sync_password(password)?;
        let n = self.inner.head()?;
        if n == 0 {
            return Ok(None);
        }
        wire::check_revision(n)?;
        let Snapshot::Found(revision, bytes) = self.inner.read(None, n)? else {
            return Err(STORAGE_ERROR);
        };
        if revision != n {
            return Err(CONFLICT);
        }
        Ok(Some(Record {
            revision,
            bytes: crypto::open_sync(password, n, &bytes)?,
        }))
    }

    pub fn save(&mut self, password: &str, expected: u64, payload: &[u8]) -> Result<u64> {
        crypto::check_size(payload)?;
        let head = self.latest(password)?;
        let rev = head.as_ref().map_or(0, |r| r.revision);
        // Retry after a lost commit acknowledgement without writing twice.
        if let Some(record) = head
            && rev >= expected
            && record.bytes.as_slice() == payload
        {
            return Ok(rev);
        }
        if rev != expected {
            return Err(CONFLICT);
        }
        let next = rev.checked_add(1).ok_or(STORAGE_ERROR)?;
        wire::check_revision(next)?;
        let sealed = crypto::seal_sync(password, next, payload)?;
        match self.inner.append(None, next, &sealed)? {
            wire::OK => {}
            wire::DENIED => {
                return Err(
                    "This database is paired to a backup service. Choose a separate sync database.",
                );
            }
            wire::CONFLICT => return Err(CONFLICT),
            _ => return Err(STORAGE_ERROR),
        }
        // Read back this exact committed revision. The bytes we produced are
        // authenticated and the comparison also catches a truncated write.
        match self.inner.read(None, next)? {
            Snapshot::Found(n, bytes) if n == next && bytes == sealed => Ok(next),
            _ => Err("Could not verify the committed revision. Sync will retry."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn login() -> Login<'static> {
        Login {
            host: "db.example",
            database: "hopterm_sync",
            user: "test@admin",
            password: "p:/@#%!",
            port: 5432,
            engine: Engine::Postgres,
            auth_source: "admin",
            local_forward: false,
        }
    }
    #[test]
    fn encode_login_without_injecting_url_options() {
        assert_eq!(
            login().url().unwrap().as_str(),
            "postgresql://test%40admin:p%3A%2F%40%23%25%21@db.example:5432/hopterm_sync"
        );
        for db in [
            "postgres", "mysql", "sys", "x;foo", "foo/bar", "1bad", "_db", "db?",
        ] {
            assert!(
                Login {
                    database: db,
                    ..login()
                }
                .url()
                .is_err()
            );
        }
        for host in [
            "db:123",
            "db?port",
            "127.0.0.1/a",
            "db@evil",
            "db%00",
            "::1]",
            "127.0.0.1.",
        ] {
            assert!(Login { host, ..login() }.url().is_err());
        }
        assert!(
            Login {
                local_forward: true,
                ..login()
            }
            .url()
            .is_err()
        );
        assert!(
            Login {
                host: "127.0.0.1",
                local_forward: true,
                ..login()
            }
            .url()
            .is_ok()
        );
    }
    #[test]
    fn malformed_history_never_opens_as_empty() {
        let code = crate::generate_recovery_code().unwrap();
        let service = crypto::seal(&code, 1, b"one").unwrap();
        assert!(crypto::open_sync("synthetic", 1, &service).is_err());
        let mut blob = crypto::seal_sync("synthetic", 2, b"sync password marker").unwrap();
        assert!(crypto::revision(&blob).is_err());
        assert!(crypto::open_sync("synthetic", 1, &blob).is_err());
        assert!(crypto::open_sync("different", 2, &blob).is_err());
        assert_eq!(
            crypto::open_sync("synthetic", 2, &blob).unwrap().as_slice(),
            b"sync password marker"
        );
        blob[42] ^= 1;
        assert!(crypto::open_sync("synthetic", 2, &blob).is_err());
    }
}
