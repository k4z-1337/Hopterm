//! A single permanent credential row serializes revision allocation, pruning
//! and token changes. Never keep the lock while waiting for a backup client.
use super::{
    Entry, MAX_REVISIONS, MAX_STORED_BYTES, Result, STORAGE_ERROR, Snapshot, Store, authorized,
    crypto, wire,
};
use ::postgres::{
    Client, Config, Error, Transaction,
    config::{Host, SslMode},
};
use native_tls::{Protocol, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
use std::time::Duration;

const INVALID: &str = "Specify a PostgreSQL URL with a host, username, password and database.";
const UNAVAILABLE: &str =
    "Cannot connect to PostgreSQL. Check the server, login and trusted TLS certificate.";

struct PgStore(Client);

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

pub(super) fn connect(url: &str, allow_plaintext: bool) -> Result<Box<dyn Store>> {
    let config = config(url, allow_plaintext)?;
    let tls = TlsConnector::builder()
        .min_protocol_version(Some(Protocol::Tlsv12))
        .build()
        .map_err(|_| UNAVAILABLE)?;
    let mut client = config
        .connect(MakeTlsConnector::new(tls))
        .map_err(|_| UNAVAILABLE)?;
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
    Ok(Box::new(PgStore(client)))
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
        let row = db(self.0.query_one(
            "SELECT digest FROM public.hopterm_credential WHERE id = 1",
            &[],
        ))?;
        Ok(authorized(db(row.try_get(0))?, digest))
    }

    fn head(&mut self) -> Result<u64> {
        head(&mut self.0)
    }

    fn read(&mut self, digest: Option<&[u8]>, revision: u64) -> Result<Snapshot> {
        let mut tx = db(self.0.transaction())?;
        if let Some(digest) = digest
            && !authorized(lock(&mut tx, false)?.as_deref(), digest)
        {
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

    fn append(&mut self, digest: &[u8], revision: u64, bytes: &[u8]) -> Result<u8> {
        let mut tx = db(self.0.transaction())?;
        if !authorized(lock(&mut tx, true)?.as_deref(), digest) {
            return Ok(wire::DENIED);
        }
        // This statement runs after the lock is acquired. At READ COMMITTED
        // it sees the winning writer even if we waited on the same row.
        let row = db(tx.query_one(
            "SELECT COALESCE(MAX(revision), 0), COUNT(*), COALESCE(SUM(octet_length(sealed)), 0)
             FROM public.hopterm_snapshots",
            &[],
        ))?;
        let latest: i64 = db(row.try_get(0))?;
        let count: i64 = db(row.try_get(1))?;
        let total: i64 = db(row.try_get(2))?;
        if revision != nonnegative(latest)? + 1 || wire::check_revision(revision).is_err() {
            return Ok(wire::CONFLICT);
        }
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
        let count = db(self.0.execute(
            "UPDATE public.hopterm_credential SET digest = $1 WHERE id = 1",
            &[&digest],
        ))?;
        if count != 1 {
            return Err(STORAGE_ERROR);
        }
        Ok(())
    }

    fn history(&mut self) -> Result<Vec<Entry>> {
        db(self.0.query(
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
        let mut tx = db(self.0.transaction())?;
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
}
