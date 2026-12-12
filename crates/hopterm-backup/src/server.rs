//! Single-user storage. The admin CLI operates directly on the local database.
//! No administrative operation is exposed by the network protocol.
use super::{DEFAULT_PORT, Result, crypto, wire, write_new};
use ctutils::CtEq;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Read,
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

const STORAGE_ERROR: &str = "Cannot access the backup database. Check permissions and free space.";
const MAX_STORED_BYTES: i64 = 256 * 1024 * 1024;
const MAX_REVISIONS: i64 = 512;
const USAGE: &str =
    "Usage: hopterm-backup serve | pair | revoke | history | export REV FILE | prune-before REV";

fn database(path: &Path) -> Result<Connection> {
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
    Ok(conn)
}

fn authorized(conn: &Connection, digest: &[u8]) -> rusqlite::Result<bool> {
    let stored: Option<Vec<u8>> = conn
        .query_row("SELECT digest FROM credential WHERE id=1", [], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(stored.is_some_and(|d| bool::from(d.as_slice().ct_eq(digest))))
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
    if !authorized(&tx, digest)? {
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

fn handle(conn: &mut Connection, socket: TcpStream) -> Result<()> {
    let mut io = wire::Stream::new(socket);
    if &wire::read::<8>(&mut io)? != wire::MAGIC {
        return Err("Unknown protocol.");
    }
    let [op] = wire::read::<1>(&mut io)?;
    let mut key = Zeroizing::new([0u8; 32]);
    io.read_exact(&mut key[..]).map_err(|_| "Missing token.")?;
    let digest = Sha256::digest(&key[..]);
    drop(key);
    if !authorized(conn, &digest).unwrap_or(false) {
        return wire::write(&mut io, &[wire::DENIED]);
    }
    wire::write(&mut io, &[wire::OK])?;
    match op {
        wire::PUT => {
            let next = head(conn).map_err(|_| STORAGE_ERROR)? + 1;
            wire::check_revision(next)?;
            wire::write(&mut io, &next.to_be_bytes())?;
            let bytes = wire::read_blob(&mut io)?;
            if crypto::revision(&bytes)? != next {
                return wire::write(&mut io, &[wire::CONFLICT]);
            }
            let status = append(conn, &digest, next, &bytes).unwrap_or(wire::STORAGE);
            wire::write(&mut io, &[status])
        }
        wire::GET => {
            let requested = u64::from_be_bytes(wire::read(&mut io)?);
            let tx = conn.transaction().map_err(|_| STORAGE_ERROR)?;
            if !authorized(&tx, &digest).unwrap_or(false) {
                return wire::write(&mut io, &[wire::DENIED]);
            }
            let revision = if requested == 0 {
                head(&tx).map_err(|_| STORAGE_ERROR)?
            } else {
                wire::check_revision(requested)?;
                requested
            };
            let bytes = fetch(&tx, revision);
            drop(tx);
            match bytes {
                Ok(Some(bytes)) if crypto::revision(&bytes) == Ok(revision) => {
                    wire::write(&mut io, &[wire::OK])?;
                    wire::send_blob(&mut io, &bytes)
                }
                Ok(None) => wire::write(&mut io, &[wire::MISSING]),
                _ => wire::write(&mut io, &[wire::STORAGE]),
            }
        }
        _ => Err("Unsupported operation."),
    }
}

fn serve(path: &Path, in_container: bool) -> Result<()> {
    let port = match env::var("HOPTERM_BACKUP_PORT") {
        Ok(s) => s.parse::<u16>().map_err(|_| "Invalid listening port.")?,
        Err(_) => DEFAULT_PORT,
    };
    let host = if in_container {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let listener = TcpListener::bind((host, port)).map_err(|_| "Cannot bind the backup port.")?;
    let mut workers = Vec::new();
    for _ in 0..4 {
        workers.push(database(path)?);
    }
    println!(
        "{}",
        listener
            .local_addr()
            .map_err(|_| "Cannot inspect backup port.")?
    );
    std::thread::scope(|scope| {
        let listener = &listener;
        for mut conn in workers {
            scope.spawn(move || {
                for socket in listener.incoming() {
                    match socket {
                        Ok(socket) => {
                            // Malformed requests affect one connection only. Never log packet bytes.
                            let _ = handle(&mut conn, socket);
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(100)),
                    }
                }
            });
        }
    });
    Ok(())
}

fn number(s: &str) -> Result<u64> {
    let n = s
        .parse::<u64>()
        .map_err(|_| "Specify a positive revision.")?;
    wire::check_revision(n)?;
    Ok(n)
}

pub fn run() -> Result<()> {
    let path = env::var_os("HOPTERM_BACKUP_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("hopterm-backup.sqlite3"));
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["serve"] {
        return serve(&path, false);
    }
    // Docker publishes this port on host loopback only.
    if args == ["serve", "--container"] {
        return serve(&path, true);
    }
    if args.is_empty() || args[0] == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    let conn = database(&path)?;
    match args.as_slice() {
        [cmd] if cmd == "pair" => {
            let token = Zeroizing::new(crypto::generate(crypto::TOKEN)?);
            let key = crypto::decode(&token, crypto::TOKEN)?;
            let digest = Sha256::digest(&key[..]);
            conn.execute(
                "INSERT OR REPLACE INTO credential(id,digest) VALUES(1,?1)",
                [&digest[..]],
            )
            .map_err(|_| STORAGE_ERROR)?;
            println!("{}", token.as_str());
        }
        [cmd] if cmd == "revoke" => {
            conn.execute("DELETE FROM credential", [])
                .map_err(|_| STORAGE_ERROR)?;
        }
        [cmd] if cmd == "history" => {
            let mut rows = conn
                .prepare(
                    "SELECT revision,received,length(sealed) FROM snapshots ORDER BY revision DESC",
                )
                .map_err(|_| STORAGE_ERROR)?;
            let entries = rows
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .map_err(|_| STORAGE_ERROR)?;
            println!("Revision\tReceived (UTC)\tBytes");
            for entry in entries {
                let (revision, time, len) = entry.map_err(|_| STORAGE_ERROR)?;
                println!("{revision}\t{time}\t{len}");
            }
        }
        [cmd, rev, output] if cmd == "export" => {
            let n = number(rev)?;
            let bytes = fetch(&conn, n)
                .map_err(|_| STORAGE_ERROR)?
                .ok_or("No matching revision.")?;
            if crypto::revision(&bytes)? != n {
                return Err("Revision mismatch.");
            }
            write_new(Path::new(output), &bytes)?;
        }
        [cmd, rev] if cmd == "prune-before" => {
            let n = number(rev)?;
            if n > head(&conn).map_err(|_| STORAGE_ERROR)? {
                return Err("Cannot remove the latest revision.");
            }
            let removed = conn
                .execute("DELETE FROM snapshots WHERE revision < ?1", [n as i64])
                .map_err(|_| STORAGE_ERROR)?;
            println!("Removed {removed} earlier revisions.");
        }
        _ => return Err(USAGE),
    }
    Ok(())
}
