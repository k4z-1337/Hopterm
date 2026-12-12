//! Explicit legacy storage for existing on-disk databases.
use super::{
    Entry, MAX_REVISIONS, MAX_STORED_BYTES, Result, STORAGE_ERROR, Snapshot, Store, crypto, wire,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{fs, path::Path, time::Duration};

struct Sqlite(Connection);
pub(super) fn connect(path: &Path) -> Result<Box<dyn Store>> {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|_| STORAGE_ERROR)?;
    let conn = Connection::open(path).map_err(|_| STORAGE_ERROR)?;
    conn.busy_timeout(Duration::from_secs(4))
        .map_err(|_| STORAGE_ERROR)?;
    conn.execute_batch(
        "PRAGMA trusted_schema = OFF;
         PRAGMA synchronous = FULL;
         CREATE TABLE IF NOT EXISTS credential (
             id INTEGER PRIMARY KEY CHECK(id=1), digest BLOB NOT NULL CHECK(length(digest)=32)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS snapshots (
             revision INTEGER PRIMARY KEY CHECK(revision>0),
             received TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
             sealed BLOB NOT NULL
         ) STRICT;",
    )
    .map_err(|_| STORAGE_ERROR)?;
    Ok(Box::new(Sqlite(conn)))
}

fn check_token(conn: &Connection, digest: &[u8]) -> rusqlite::Result<bool> {
    let stored: Option<Vec<u8>> = conn
        .query_row("SELECT digest FROM credential WHERE id=1", [], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(super::authorized(stored.as_deref(), digest))
}

fn head(conn: &Connection) -> rusqlite::Result<u64> {
    conn.query_row("SELECT COALESCE(MAX(revision),0) FROM snapshots", [], |r| {
        r.get::<_, i64>(0).map(|n| n as u64)
    })
}

fn fetch(conn: &Connection, revision: u64) -> rusqlite::Result<Option<Vec<u8>>> {
    conn.query_row(
        "SELECT sealed FROM snapshots WHERE revision=?1 AND length(sealed) <= ?2",
        params![revision as i64, crypto::MAX_BYTES as i64],
        |row| row.get(0),
    )
    .optional()
}

// No database lock is held during network I/O. Check token rotation and a
// competing upload again inside the write transaction before committing.
fn append(
    conn: &mut Connection,
    digest: &[u8],
    revision: u64,
    bytes: &[u8],
) -> rusqlite::Result<u8> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !check_token(&tx, digest)? {
        return Ok(wire::DENIED);
    }
    if head(&tx)? + 1 != revision {
        return Ok(wire::CONFLICT);
    }
    let (count, total): (i64, i64) = tx.query_row(
        "SELECT COUNT(*),COALESCE(SUM(length(sealed)),0) FROM snapshots",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if count >= MAX_REVISIONS || total + bytes.len() as i64 > MAX_STORED_BYTES {
        return Ok(wire::FULL);
    }
    tx.execute(
        "INSERT INTO snapshots(revision,sealed) VALUES(?1,?2)",
        params![revision as i64, bytes],
    )?;
    tx.commit()?;
    Ok(wire::OK)
}

impl Store for Sqlite {
    fn authorized(&mut self, digest: &[u8]) -> Result<bool> {
        check_token(&self.0, digest).map_err(|_| STORAGE_ERROR)
    }
    fn head(&mut self) -> Result<u64> {
        head(&self.0).map_err(|_| STORAGE_ERROR)
    }
    fn read(&mut self, digest: Option<&[u8]>, revision: u64) -> Result<Snapshot> {
        let tx = self.0.transaction().map_err(|_| STORAGE_ERROR)?;
        if let Some(d) = digest
            && !check_token(&tx, d).map_err(|_| STORAGE_ERROR)?
        {
            return Ok(Snapshot::Denied);
        }
        let n = if revision == 0 {
            head(&tx).map_err(|_| STORAGE_ERROR)?
        } else {
            revision
        };
        Ok(match fetch(&tx, n).map_err(|_| STORAGE_ERROR)? {
            Some(bytes) => Snapshot::Found(n, bytes),
            None => Snapshot::Missing,
        })
    }
    fn append(&mut self, digest: Option<&[u8]>, revision: u64, bytes: &[u8]) -> Result<u8> {
        append(&mut self.0, digest.ok_or(STORAGE_ERROR)?, revision, bytes)
            .map_err(|_| STORAGE_ERROR)
    }
    fn pair(&mut self, digest: Option<&[u8]>) -> Result<()> {
        match digest {
            Some(d) => self.0.execute(
                "INSERT OR REPLACE INTO credential(id,digest) VALUES(1,?1)",
                [d],
            ),
            None => self.0.execute("DELETE FROM credential", []),
        }
        .map_err(|_| STORAGE_ERROR)?;
        Ok(())
    }
    fn history(&mut self) -> Result<Vec<Entry>> {
        let mut stmt = self
            .0
            .prepare(
                "SELECT revision,received,length(sealed) FROM snapshots ORDER BY revision DESC",
            )
            .map_err(|_| STORAGE_ERROR)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get(1)?,
                    r.get::<_, i64>(2)? as u64,
                ))
            })
            .map_err(|_| STORAGE_ERROR)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|_| STORAGE_ERROR)
    }
    fn prune(&mut self, revision: u64) -> Result<u64> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| STORAGE_ERROR)?;
        if revision > head(&tx).map_err(|_| STORAGE_ERROR)? {
            return Err("Cannot remove the latest revision.");
        }
        let n = tx
            .execute(
                "DELETE FROM snapshots WHERE revision < ?1",
                [revision as i64],
            )
            .map_err(|_| STORAGE_ERROR)?;
        tx.commit().map_err(|_| STORAGE_ERROR)?;
        Ok(n as u64)
    }
}
