//! A single permanent credential row serializes revision allocation, pruning
//! and token changes. Never keep the lock while waiting for a backup client.
use super::{
    Entry, MAX_REVISIONS, MAX_STORED_BYTES, Result, STORAGE_ERROR, Snapshot, Store, authorized,
    crypto, wire,
};
#[cfg(feature = "direct")]
use ::postgres::error::SqlState;
use ::postgres::{
    Client, Config, Error, Transaction,
    config::{Host, SslMode},
};
use native_tls::{Protocol, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
#[cfg(feature = "direct")]
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

const INVALID: &str = "Specify a PostgreSQL URL with a host, username, password and database.";
const UNAVAILABLE: &str =
    "Cannot connect to PostgreSQL. Check the server, login and trusted TLS certificate.";

#[cfg(feature = "direct")]
const CREATE_FAILED: &str = "Cannot create the sync database. Ask the administrator to create it or grant database creation permission.";
const KEEP_DIRECT: i64 = 25;

struct PgStore {
    client: Client,
    direct: bool,
}

fn config(url: &str, allow_plaintext: bool) -> Result<Config> {
    if !(url.starts_with("postgresql://") || url.starts_with("postgres://")) {
        return Err(INVALID);
    }
    let mut config = url.parse::<Config>().map_err(|_| INVALID)?;
    if config.get_user().is_none_or(|s| s.trim().is_empty())
        || config.get_password().is_none_or(<[u8]>::is_empty)
        || config.get_dbname().is_none_or(|s| s.trim().is_empty())
        || config.get_hosts().is_empty()
        || !config
            .get_hosts()
            .iter()
            .all(|host| matches!(host, Host::Tcp(name) if !name.trim().is_empty()))
    {
        return Err(INVALID);
    }
    // A URI cannot opt out of TLS on its own. The native connector checks
    // both the hostname and certificate chain against the system trust store.
    if !allow_plaintext {
        config.ssl_mode(SslMode::Require);
    }
    config
        .notice_callback(|_| {})
        .connect_timeout(Duration::from_secs(5))
        .tcp_user_timeout(Duration::from_secs(20))
        .options(
            "-c search_path=pg_catalog -c lock_timeout=4000 -c statement_timeout=15000 \
                  -c idle_in_transaction_session_timeout=20000 -c synchronous_commit=on \
                  -c default_transaction_isolation=read\\ committed",
        );
    Ok(config)
}

fn connector() -> Result<MakeTlsConnector> {
    let tls = TlsConnector::builder()
        .min_protocol_version(Some(Protocol::Tlsv12))
        .build()
        .map_err(|_| UNAVAILABLE)?;
    Ok(MakeTlsConnector::new(tls))
}

pub(super) fn connect(url: &str, allow_plaintext: bool) -> Result<Box<dyn Store>> {
    let client = config(url, allow_plaintext)?
        .connect(connector()?)
        .map_err(|_| UNAVAILABLE)?;
    initialize(client, false)
}

#[cfg(feature = "direct")]
fn direct_config(url: &str, allow_plaintext: bool) -> Result<Config> {
    let mut config = config(url, allow_plaintext)?;
    // CREATE DATABASE cannot take a bind parameter for an identifier. Check
    // the final decoded name, including any URL query override, before use.
    let name = config.get_dbname().ok_or(INVALID)?;
    if name.len() > 48
        || !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !config.get_hostaddrs().is_empty()
    {
        return Err(INVALID);
    }
    let [Host::Tcp(host)] = config.get_hosts() else {
        return Err(INVALID);
    };
    if allow_plaintext {
        // Only an explicit local forward or isolated loopback test can opt
        // in. Pin localhost so a resolver cannot redirect it off-machine.
        if host.eq_ignore_ascii_case("localhost") {
            config.hostaddr(Ipv4Addr::LOCALHOST.into());
        } else if !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
            return Err(INVALID);
        }
        if config.get_ssl_mode() == SslMode::Prefer {
            config.ssl_mode(SslMode::Disable);
        }
    }
    Ok(config)
}

#[cfg(feature = "direct")]
pub(super) fn direct(url: &str, allow_plaintext: bool, create: bool) -> Result<Box<dyn Store>> {
    let target = direct_config(url, allow_plaintext)?;
    let tls = connector()?;
    let client = match target.connect(tls.clone()) {
        Ok(client) => client,
        Err(error) if create && error.code() == Some(&SqlState::INVALID_CATALOG_NAME) => {
            // Only a missing catalog warrants creation. Never retry a login
            // or certificate failure against a different database.
            let name = target.get_dbname().ok_or(INVALID)?;
            let mut maintenance = target.clone();
            let mut admin = maintenance
                .dbname("postgres")
                .connect(tls.clone())
                .map_err(|_| CREATE_FAILED)?;
            // CREATE DATABASE runs outside a transaction. Concurrent creators
            // can observe either a duplicate database or a catalog key race.
            if let Err(error) = admin.batch_execute(&format!(r#"CREATE DATABASE "{name}""#))
                && !matches!(
                    error.code(),
                    Some(&SqlState::DUPLICATE_DATABASE | &SqlState::UNIQUE_VIOLATION)
                )
            {
                return Err(CREATE_FAILED);
            }
            drop(admin);
            target.connect(tls).map_err(|_| UNAVAILABLE)?
        }
        Err(_) => return Err(UNAVAILABLE),
    };
    initialize(client, true)
}

fn initialize(mut client: Client, direct: bool) -> Result<Box<dyn Store>> {
    let mut tx = db(client.transaction())?;
    // Serialize first-time schema creation even across independent processes.
    db(tx.batch_execute(
        "SELECT pg_advisory_xact_lock(1213485105, 1);
         CREATE TABLE IF NOT EXISTS public.hopterm_credential (
             id SMALLINT PRIMARY KEY CHECK (id = 1),
             digest BYTEA CHECK (octet_length(digest) = 32)
         );
         INSERT INTO public.hopterm_credential(id) VALUES (1) ON CONFLICT DO NOTHING;
         CREATE TABLE IF NOT EXISTS public.hopterm_snapshots (
             revision BIGINT PRIMARY KEY CHECK (revision > 0),
             received TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
             sealed BYTEA NOT NULL
         );",
    ))?;
    db(tx.commit())?;
    Ok(Box::new(PgStore { client, direct }))
}

// Driver diagnostics may contain connection details or rejected row values.
fn db<T>(value: std::result::Result<T, Error>) -> Result<T> {
    value.map_err(|_| STORAGE_ERROR)
}

fn nonnegative(value: i64) -> Result<u64> {
    value.try_into().map_err(|_| STORAGE_ERROR)
}

fn lock(tx: &mut Transaction<'_>, exclusive: bool) -> Result<Option<Vec<u8>>> {
    let sql = if exclusive {
        "SELECT digest FROM public.hopterm_credential WHERE id = 1 FOR UPDATE"
    } else {
        "SELECT digest FROM public.hopterm_credential WHERE id = 1 FOR SHARE"
    };
    db(db(tx.query_one(sql, &[]))?.try_get(0))
}

fn head(client: &mut impl ::postgres::GenericClient) -> Result<u64> {
    let row = db(client.query_one(
        "SELECT COALESCE(MAX(revision), 0) FROM public.hopterm_snapshots",
        &[],
    ))?;
    nonnegative(db(row.try_get(0))?)
}

impl Store for PgStore {
    fn authorized(&mut self, digest: &[u8]) -> Result<bool> {
        let row = db(self.client.query_one(
            "SELECT digest FROM public.hopterm_credential WHERE id = 1",
            &[],
        ))?;
        Ok(authorized(db(row.try_get(0))?, digest))
    }

    fn head(&mut self) -> Result<u64> {
        head(&mut self.client)
    }

    fn read(&mut self, digest: Option<&[u8]>, revision: u64) -> Result<Snapshot> {
        let mut tx = db(self.client.transaction())?;
        let allowed = match digest {
            Some(token) => authorized(lock(&mut tx, false)?.as_deref(), token),
            None if self.direct => lock(&mut tx, false)?.is_none(),
            None => true, // An explicit service CLI export.
        };
        if !allowed {
            return Ok(Snapshot::Denied);
        }
        let revision = i64::try_from(revision).map_err(|_| STORAGE_ERROR)?;
        let row = db(tx.query_opt(
            "SELECT revision, CASE WHEN octet_length(sealed) <= $2 THEN sealed END
             FROM public.hopterm_snapshots WHERE revision = $1 OR $1 = 0
             ORDER BY revision DESC LIMIT 1",
            &[&revision, &(crypto::MAX_BYTES as i32)],
        ))?;
        db(tx.commit())?;
        match row {
            None => Ok(Snapshot::Missing),
            Some(row) => Ok(Snapshot::Found(
                nonnegative(db(row.try_get(0))?)?,
                db(row.try_get(1))?,
            )),
        }
    }

    fn append(&mut self, digest: Option<&[u8]>, revision: u64, bytes: &[u8]) -> Result<u8> {
        let mut tx = db(self.client.transaction())?;
        let stored = lock(&mut tx, true)?;
        let allowed = match digest {
            Some(digest) => authorized(stored.as_deref(), digest),
            None => self.direct && stored.is_none(),
        };
        if !allowed {
            return Ok(wire::DENIED);
        }
        // This statement runs after the lock is acquired. At READ COMMITTED
        // it sees the winning writer even if we waited on the same row.
        if revision != head(&mut tx)? + 1 || wire::check_revision(revision).is_err() {
            return Ok(wire::CONFLICT);
        }
        if digest.is_none() {
            // Keep the most recent 24 existing rows, even across revision
            // gaps. A failed quota check or insert rolls this deletion back.
            db(tx.execute(
                "DELETE FROM public.hopterm_snapshots WHERE revision IN
                 (SELECT revision FROM public.hopterm_snapshots ORDER BY revision DESC OFFSET $1)",
                &[&(KEEP_DIRECT - 1)],
            ))?;
        }
        let row = db(tx.query_one(
            "SELECT COUNT(*), COALESCE(SUM(octet_length(sealed)), 0)
             FROM public.hopterm_snapshots",
            &[],
        ))?;
        let count: i64 = db(row.try_get(0))?;
        let total: i64 = db(row.try_get(1))?;
        if count >= MAX_REVISIONS
            || bytes.len() > crypto::MAX_BYTES
            || total > MAX_STORED_BYTES - bytes.len() as i64
        {
            return Ok(wire::FULL);
        }
        db(tx.execute(
            "INSERT INTO public.hopterm_snapshots(revision, sealed) VALUES ($1, $2)",
            &[&(revision as i64), &bytes],
        ))?;
        db(tx.commit())?;
        Ok(wire::OK)
    }

    fn pair(&mut self, digest: Option<&[u8]>) -> Result<()> {
        // UPDATE takes the same row lock as append. Revocation keeps the row
        // present so every process still has the same synchronization point.
        let count = db(self.client.execute(
            "UPDATE public.hopterm_credential SET digest = $1 WHERE id = 1",
            &[&digest],
        ))?;
        if count != 1 {
            return Err(STORAGE_ERROR);
        }
        Ok(())
    }

    fn history(&mut self) -> Result<Vec<Entry>> {
        db(self.client.query(
            "SELECT revision, to_char(received AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS'),
                    octet_length(sealed)::bigint
             FROM public.hopterm_snapshots ORDER BY revision DESC",
            &[],
        ))?
        .into_iter()
        .map(|row| {
            Ok((
                nonnegative(db(row.try_get(0))?)?,
                db(row.try_get(1))?,
                nonnegative(db(row.try_get(2))?)?,
            ))
        })
        .collect()
    }

    fn prune(&mut self, revision: u64) -> Result<u64> {
        wire::check_revision(revision)?;
        let mut tx = db(self.client.transaction())?;
        lock(&mut tx, true)?;
        if revision > head(&mut tx)? {
            return Err("Cannot remove the latest revision.");
        }
        let removed = db(tx.execute(
            "DELETE FROM public.hopterm_snapshots WHERE revision < $1",
            &[&(revision as i64)],
        ))?;
        db(tx.commit())?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_tls_requires_separate_plaintext_consent() {
        let url = "postgresql://sample:fixture@db.invalid/backups";
        for mode in ["", "?sslmode=prefer", "?sslmode=disable"] {
            let c = config(&format!("{url}{mode}"), false).unwrap();
            assert_eq!(c.get_ssl_mode(), SslMode::Require);
            assert_eq!(c.get_connect_timeout(), Some(&Duration::from_secs(5)));
        }
        let disabled = config(&format!("{url}?sslmode=disable"), true).unwrap();
        assert_eq!(disabled.get_ssl_mode(), SslMode::Disable);
        let required = config(&format!("{url}?sslmode=require"), true).unwrap();
        assert_eq!(required.get_ssl_mode(), SslMode::Require);
    }

    #[test]
    fn postgres_rejects_incomplete_urls_without_echoing_them() {
        for url in [
            "postgresql://db.invalid/backups",
            "postgresql://sample@db.invalid/backups",
            "postgresql://sample:@db.invalid/backups",
            "postgresql://sample:fixture@db.invalid/",
            "postgres://sample:fixture@/backups",
            "postgres://sample:fixture@db.invalid:bad/backups",
        ] {
            assert_eq!(config(url, false).err(), Some(INVALID));
        }
    }

    #[cfg(feature = "direct")]
    #[test]
    fn sync_validates_the_decoded_identifier_before_creation() {
        let prefix = "postgresql://some%40user:a%3Ab%40c@db.invalid:5432/";
        for name in ["hopterm_sync", "s", &"s".repeat(48), "team_3"] {
            let config = direct_config(&format!("{prefix}{name}"), false).unwrap();
            assert_eq!(config.get_dbname(), Some(name));
            assert_eq!(config.get_user(), Some("some@user"));
            assert_eq!(config.get_ssl_mode(), SslMode::Require);
        }
        for name in [
            "",
            &"s".repeat(49),
            "_name",
            "1a",
            "Upper",
            "a%22b",
            "a-b",
            "a%2Fb",
            "a%20b",
            "ok?dbname=bad%22name",
        ] {
            assert_eq!(
                direct_config(&format!("{prefix}{name}"), false).err(),
                Some(INVALID)
            );
        }
    }

    #[cfg(feature = "direct")]
    #[test]
    fn sync_plaintext_is_limited_to_explicit_loopback_tests() {
        let local = "postgresql://sample:fixture@127.0.0.1:5432/hopterm_sync";
        assert_eq!(
            direct_config(local, true).unwrap().get_ssl_mode(),
            SslMode::Disable
        );
        assert_eq!(
            direct_config(&format!("{local}?sslmode=disable"), false)
                .unwrap()
                .get_ssl_mode(),
            SslMode::Require
        );
        assert_eq!(
            direct_config(&format!("{local}?hostaddr=192.0.2.1"), true).err(),
            Some(INVALID)
        );
        assert_eq!(
            direct_config("postgresql://sample:fixture@db.invalid/hopterm_sync", true).err(),
            Some(INVALID)
        );
    }

    #[cfg(feature = "direct")]
    #[test]
    #[ignore = "requires disposable loopback PostgreSQL with an untrusted cert, CREATEDB and no hopterm_driver database"]
    fn direct_creation_pairing_and_retention_are_atomic() {
        let path = std::env::var_os("HOPTERM_TEST_POSTGRES_DIRECT_FILE").expect("fixture URL file");
        let file = zeroize::Zeroizing::new(std::fs::read_to_string(path).unwrap());
        let url = file.trim();
        let opts = direct_config(url, true).unwrap();
        assert!(matches!(opts.get_hosts(), [Host::Tcp(h)] if h == "127.0.0.1"));
        assert!(matches!(opts.get_ports(), [p] if *p != 5432));
        assert!(opts.get_dbname() == Some("hopterm_driver") && !url.contains('?'));
        assert!(
            direct(url, false, true).is_err(),
            "untrusted TLS certificate"
        );
        assert!(direct(url, true, false).is_err(), "use an absent fixture");
        assert!(matches!(
            opts.connect(connector().unwrap()),
            Err(e) if e.code() == Some(&SqlState::INVALID_CATALOG_NAME)
        ));

        let gate = std::sync::Barrier::new(2);
        let (mut a, mut b) = std::thread::scope(|s| {
            let open = || {
                gate.wait();
                direct(url, true, true).unwrap()
            };
            let first = s.spawn(open);
            let second = s.spawn(open);
            (first.join().unwrap(), second.join().unwrap())
        });
        assert_eq!(a.head(), Ok(0));
        for n in 1..=27 {
            assert_eq!(a.append(None, n, &[n as u8; 100]), Ok(wire::OK));
        }
        let history = b.history().unwrap();
        assert_eq!(history.len(), 25);
        assert_eq!(history[24].0, 3);
        assert!(matches!(b.read(None, 2), Ok(Snapshot::Missing)));
        assert!(matches!(b.read(None, 0), Ok(Snapshot::Found(27, v)) if v == [27; 100]));
        assert_eq!(b.append(None, 27, &[27; 100]), Ok(wire::CONFLICT));
        let oversized = vec![0; crypto::MAX_BYTES + 1];
        assert_eq!(b.append(None, 28, &oversized), Ok(wire::FULL));
        assert_eq!(a.history().unwrap(), history, "pruning must roll back");

        let service_url = zeroize::Zeroizing::new(format!("{url}?sslmode=disable"));
        let mut service = connect(&service_url, true).unwrap();
        assert_eq!(service.append(None, 28, &[28; 100]), Ok(wire::DENIED));
        let key = [15; 32];
        service.pair(Some(&key)).unwrap();
        assert_eq!(a.append(None, 28, &[28; 100]), Ok(wire::DENIED));
        assert!(matches!(b.read(None, 0), Ok(Snapshot::Denied)));
        assert!(matches!(service.read(None, 0), Ok(Snapshot::Found(27, _))));
        assert_eq!(service.append(Some(&key), 28, &[28; 100]), Ok(wire::OK));
        assert_eq!(
            service.history().unwrap().len(),
            26,
            "CLI preserves history"
        );
        service.pair(None).unwrap();
        assert_eq!(a.append(None, 29, &[29; 100]), Ok(wire::OK));
        assert_eq!(b.history().unwrap().len(), 25);
    }
}
