//! A single InnoDB credential row remains present even after revocation.
//! All mutations lock it first, so an append sees the latest token, revision
//! and quota usage together, including across separate service processes.
use super::{
    Entry, MAX_REVISIONS, MAX_STORED_BYTES, Result, STORAGE_ERROR, Snapshot, Store, authorized,
    crypto, wire,
};
use ::mysql::{
    Conn, Opts, OptsBuilder, Params, SslOpts, TxOpts,
    prelude::{FromRow, Queryable},
};
use std::time::Duration;

const BAD_URL: &str = "Expected mysql://user:password@host:port/database without URL options.";
const READ_TOKEN: &str = "SELECT digest FROM hopterm_credential WHERE id = 1";
const SHARE_TOKEN: &str = "SELECT digest FROM hopterm_credential WHERE id = 1 LOCK IN SHARE MODE";
const LOCK_TOKEN: &str = "SELECT digest FROM hopterm_credential WHERE id = 1 FOR UPDATE";
const HEAD: &str = "SELECT COALESCE(MAX(revision), 0) FROM hopterm_snapshots";

struct MySql(Conn);

fn options(url: &str, allow_plaintext: bool) -> Result<Opts> {
    // Parse only the connection coordinates. Query options could override
    // transport, credentials, authentication plugins or timeouts.
    let target = url.strip_prefix("mysql://").ok_or(BAD_URL)?;
    if target.contains(['?', '#', '\\'])
        || target.chars().any(|c| c.is_control() || c.is_whitespace())
        || target.matches('@').count() != 1
        || target.matches('/').count() != 1
        || target.split('%').skip(1).any(|s| {
            !s.as_bytes()
                .get(..2)
                .is_some_and(|p| p.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return Err(BAD_URL);
    }
    let opts = Opts::from_url(url).map_err(|_| BAD_URL)?;
    for value in [opts.get_user(), opts.get_pass(), opts.get_db_name()] {
        let value = value.ok_or(BAD_URL)?;
        if value.trim().is_empty()
            || value.contains('\u{fffd}')
            || value.chars().any(char::is_control)
        {
            return Err(BAD_URL);
        }
    }
    if opts.get_tcp_port() == 0 || opts.get_db_name().is_some_and(|s| s.contains(['/', '\\'])) {
        return Err(BAD_URL);
    }
    Ok(OptsBuilder::from_opts(opts)
        .prefer_socket(false)
        .ssl_opts((!allow_plaintext).then(SslOpts::default))
        .secure_auth(true)
        .enable_cleartext_plugin(false)
        .tcp_connect_timeout(Some(Duration::from_secs(5)))
        .read_timeout(Some(Duration::from_secs(10)))
        .write_timeout(Some(Duration::from_secs(10)))
        .max_allowed_packet(Some(crypto::MAX_BYTES + 65536))
        .into())
}

// Never include a driver diagnostic, URL, row or bound parameter in an error.
fn storage<T>(_: T) -> &'static str {
    STORAGE_ERROR
}

fn one<T: FromRow>(db: &mut impl Queryable, sql: &str, args: impl Into<Params>) -> Result<T> {
    db.exec_first_opt(sql, args)
        .map_err(storage)?
        .ok_or(STORAGE_ERROR)?
        .map_err(storage)
}

pub(super) fn connect(url: &str, allow_plaintext: bool) -> Result<Box<dyn Store>> {
    let mut db = Conn::new(options(url, allow_plaintext)?).map_err(storage)?;
    for statement in [
        "SET SESSION autocommit = 1, time_zone = '+00:00', innodb_lock_wait_timeout = 4, lock_wait_timeout = 4,
            sql_mode = 'STRICT_ALL_TABLES,NO_ENGINE_SUBSTITUTION'",
        "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
        "CREATE TABLE IF NOT EXISTS hopterm_credential (
            id TINYINT PRIMARY KEY CHECK (id = 1),
            digest VARBINARY(32) NULL CHECK (digest IS NULL OR OCTET_LENGTH(digest) = 32)
        ) ENGINE = InnoDB",
        "CREATE TABLE IF NOT EXISTS hopterm_snapshots (
            revision BIGINT PRIMARY KEY CHECK (revision > 0),
            received DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            sealed MEDIUMBLOB NOT NULL,
            byte_count INT UNSIGNED GENERATED ALWAYS AS (OCTET_LENGTH(sealed)) STORED
        ) ENGINE = InnoDB",
    ] {
        db.query_drop(statement).map_err(storage)?;
    }
    // CREATE IF NOT EXISTS does not check the engine on an existing table.
    let transactional: u64 = one(
        &mut db,
        "SELECT COUNT(*) FROM information_schema.tables
          WHERE table_schema = DATABASE() AND engine = 'InnoDB'
            AND table_name IN ('hopterm_credential','hopterm_snapshots')",
        (),
    )?;
    if transactional != 2 {
        return Err(STORAGE_ERROR);
    }
    db.query_drop(
        "INSERT INTO hopterm_credential(id,digest) VALUES (1,NULL)
        ON DUPLICATE KEY UPDATE id = 1",
    )
    .map_err(storage)?;
    Ok(Box::new(MySql(db)))
}

fn digest_row(db: &mut impl Queryable, sql: &str) -> Result<Option<Vec<u8>>> {
    one(db, sql, ())
}

impl Store for MySql {
    fn authorized(&mut self, digest: &[u8]) -> Result<bool> {
        Ok(authorized(
            digest_row(&mut self.0, READ_TOKEN)?.as_deref(),
            digest,
        ))
    }

    fn head(&mut self) -> Result<u64> {
        one(&mut self.0, HEAD, ())
    }

    fn read(&mut self, digest: Option<&[u8]>, revision: u64) -> Result<Snapshot> {
        let mut tx = self
            .0
            .start_transaction(TxOpts::default())
            .map_err(storage)?;
        let stored = digest_row(&mut tx, SHARE_TOKEN)?;
        if let Some(key) = digest
            && !authorized(stored.as_deref(), key)
        {
            return Ok(Snapshot::Denied);
        }
        let revision = if revision == 0 {
            one(&mut tx, HEAD, ())?
        } else {
            revision
        };
        let bytes: Option<Vec<u8>> = tx
            .exec_first_opt(
                "SELECT sealed FROM hopterm_snapshots WHERE revision = ? AND OCTET_LENGTH(sealed) <= ?",
                (revision, crypto::MAX_BYTES as u64),
            )
            .map_err(storage)?
            .transpose()
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(match bytes {
            Some(blob) => Snapshot::Found(revision, blob),
            None => Snapshot::Missing,
        })
    }

    fn append(&mut self, digest: &[u8], revision: u64, bytes: &[u8]) -> Result<u8> {
        let mut tx = self
            .0
            .start_transaction(TxOpts::default())
            .map_err(storage)?;
        if !authorized(digest_row(&mut tx, LOCK_TOKEN)?.as_deref(), digest) {
            return Ok(wire::DENIED);
        }
        let (head, count, total): (u64, i64, i64) = one(
            &mut tx,
            "SELECT COALESCE(MAX(revision),0), COUNT(*), COALESCE(SUM(byte_count),0)
             FROM hopterm_snapshots",
            (),
        )?;
        if head.checked_add(1) != Some(revision) || wire::check_revision(revision).is_err() {
            return Ok(wire::CONFLICT);
        }
        if count >= MAX_REVISIONS
            || bytes.len() > crypto::MAX_BYTES
            || total > MAX_STORED_BYTES - bytes.len() as i64
        {
            return Ok(wire::FULL);
        }
        tx.exec_drop(
            "INSERT INTO hopterm_snapshots(revision,sealed) VALUES(?,?)",
            (revision, bytes),
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(wire::OK)
    }

    fn pair(&mut self, digest: Option<&[u8]>) -> Result<()> {
        if digest.is_some_and(|d| d.len() != 32) {
            return Err(STORAGE_ERROR);
        }
        // UPDATE takes the same exclusive lock as append and prune.
        self.0
            .exec_drop(
                "UPDATE hopterm_credential SET digest = ? WHERE id = 1",
                (digest,),
            )
            .map_err(storage)
    }

    fn history(&mut self) -> Result<Vec<Entry>> {
        self.0
            .exec_opt(
                "SELECT revision, DATE_FORMAT(received,'%Y-%m-%d %H:%i:%s'), byte_count
             FROM hopterm_snapshots ORDER BY revision DESC LIMIT ?",
                (MAX_REVISIONS,),
            )
            .map_err(storage)?
            .into_iter()
            .map(|row| row.map_err(storage))
            .collect()
    }

    fn prune(&mut self, revision: u64) -> Result<u64> {
        wire::check_revision(revision)?;
        let mut tx = self
            .0
            .start_transaction(TxOpts::default())
            .map_err(storage)?;
        digest_row(&mut tx, LOCK_TOKEN)?;
        let head: u64 = one(&mut tx, HEAD, ())?;
        if revision > head {
            return Err("Cannot remove the latest revision.");
        }
        tx.exec_drop(
            "DELETE FROM hopterm_snapshots WHERE revision < ?",
            (revision,),
        )
        .map_err(storage)?;
        let removed = tx.affected_rows();
        tx.commit().map_err(storage)?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_requires_a_named_database_and_cannot_override_tls_or_authentication() {
        for url in [
            "mysql://example/db",
            "mysql://:pw@example/db",
            "mysql://user:@example/db",
            "mysql://user:pw@example/",
            "mysql://user:pw@example/db/other",
            "mysql://user:pw@example/db?prefer_socket=true",
            "mysql://user:pw@example/db?enable_cleartext_plugin=true",
            "mysql://user:pw@other@example/db",
            "mysql://user:pw@example/db%2Fother",
            "mysql://user:%00@example/db",
            "mysql://user:pw@example/db#fragment",
        ] {
            assert!(matches!(options(url, false), Err(BAD_URL)));
        }
        let url = "mysql://user:p%40ss%23word@example:3308/test";
        let opts = options(url, false).unwrap();
        let tls = opts.get_ssl_opts().unwrap();
        assert!(!tls.accept_invalid_certs() && !tls.skip_domain_validation());
        assert!(!opts.get_prefer_socket() && !opts.get_enable_cleartext_plugin());
        assert_eq!(opts.get_tcp_port(), 3308);
        assert_eq!(opts.get_pass(), Some("p@ss#word"));
        assert!(options(url, true).unwrap().get_ssl_opts().is_none());
    }

    #[test]
    #[ignore = "requires an empty disposable loopback MySQL hopterm_worker database with a self-signed certificate"]
    fn concurrent_writers_rotation_readback_and_pruning() {
        use std::sync::Barrier;
        use zeroize::Zeroizing;

        let path = std::env::var_os("HOPTERM_TEST_MYSQL_FIXTURE_FILE").expect("fixture URL file");
        let url = Zeroizing::new(std::fs::read_to_string(path).unwrap());
        let opts = options(&url, true).unwrap();
        assert!(opts.get_ip_or_hostname() == "127.0.0.1");
        assert!(opts.get_tcp_port() != 3306 && opts.get_db_name() == Some("hopterm_worker"));
        assert!(matches!(connect(&url, false), Err(STORAGE_ERROR)));
        let mut a = connect(&url, true).unwrap();
        let mut b = connect(&url, true).unwrap();
        assert_eq!(a.head(), Ok(0), "use an empty fixture");
        let key = [9; 32];
        let rotated = [10; 32];
        let code = crate::generate_recovery_code().unwrap();
        let blob = |n| crypto::seal(&code, n, b"fixture").unwrap();
        a.pair(Some(&key)).unwrap();
        assert!(b.authorized(&key).unwrap());
        assert!(matches!(b.read(Some(&key), 0), Ok(Snapshot::Missing)));
        let gate = Barrier::new(2);
        let write = |db: &mut dyn Store| {
            gate.wait();
            db.append(&key, 1, &blob(1)).unwrap()
        };
        let (x, y) = std::thread::scope(|s| {
            let contender = s.spawn(|| write(a.as_mut()));
            let result = write(b.as_mut());
            (contender.join().unwrap(), result)
        });
        assert!(matches!(
            (x, y),
            (wire::OK, wire::CONFLICT) | (wire::CONFLICT, wire::OK)
        ));
        a.pair(Some(&rotated)).unwrap();
        assert!(!b.authorized(&key).unwrap());
        assert_eq!(b.append(&key, 2, &blob(2)), Ok(wire::DENIED));
        assert!(matches!(b.read(Some(&key), 1), Ok(Snapshot::Denied)));
        let second = blob(2);
        assert_eq!(b.append(&rotated, 2, &second), Ok(wire::OK));
        assert!(
            matches!(a.read(Some(&rotated),0), Ok(Snapshot::Found(2,bytes)) if bytes == second)
        );
        let entries = a.history().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[0].0, entries[0].2), (2, second.len() as u64));
        assert!(a.prune(3).is_err());
        assert_eq!(a.prune(2), Ok(1));
        a.pair(None).unwrap();
        assert!(matches!(b.read(Some(&rotated), 0), Ok(Snapshot::Denied)));
        assert!(matches!(b.read(None, 1), Ok(Snapshot::Missing)));
        assert!(matches!(b.read(None,2), Ok(Snapshot::Found(2,bytes)) if bytes == second));

        // Revision 2 survives. Fill the remaining slots, then make space
        // without resetting the sequence or ever removing the current head.
        let limit = MAX_REVISIONS as u64 + 1;
        a.pair(Some(&rotated)).unwrap();
        for n in 3..=limit {
            assert_eq!(a.append(&rotated, n, &blob(n)), Ok(wire::OK));
        }
        let next = blob(limit + 1);
        assert_eq!(b.append(&rotated, limit + 1, &next), Ok(wire::FULL));
        assert_eq!(b.prune(limit), Ok(limit - 2));
        assert_eq!(a.append(&rotated, limit + 1, &next), Ok(wire::OK));
        a.pair(None).unwrap();
    }
}
