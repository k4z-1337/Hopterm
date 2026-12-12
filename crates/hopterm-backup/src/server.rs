//! Single-user storage. The service owns the database connection and the admin CLI.
//! No administrative operation is exposed by the network protocol.
use super::{DEFAULT_PORT, Result, crypto, wire, write_new};
use ctutils::CtEq;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Read,
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

const STORAGE_ERROR: &str =
    "Cannot access backup storage. Check connectivity, TLS, permissions and free space.";
const MAX_STORED_BYTES: i64 = 256 * 1024 * 1024;
const MAX_REVISIONS: i64 = 512;
const USAGE: &str =
    "Usage: hopterm-backup serve | pair | revoke | history | export REV FILE | prune-before REV";

#[cfg(feature = "direct")]
pub mod direct;
#[cfg(feature = "mongo-store")]
mod mongo;
#[cfg(feature = "mysql-store")]
mod mysql;
#[cfg(feature = "postgres-store")]
mod postgres;
mod sqlite;

type Entry = (u64, String, u64);
enum Snapshot {
    Denied,
    Missing,
    Found(u64, Vec<u8>),
}

/// Each worker owns one handle. Operations must finish their transaction
/// before returning to the network loop. Reads and appends recheck the token
/// atomically, even when a previous packet already passed authentication.
trait Store: Send {
    fn authorized(&mut self, digest: &[u8]) -> Result<bool>;
    fn head(&mut self) -> Result<u64>;
    fn read(&mut self, digest: Option<&[u8]>, revision: u64) -> Result<Snapshot>;
    fn append(&mut self, digest: Option<&[u8]>, revision: u64, bytes: &[u8]) -> Result<u8>;
    fn pair(&mut self, digest: Option<&[u8]>) -> Result<()>;
    fn history(&mut self) -> Result<Vec<Entry>>;
    fn prune(&mut self, revision: u64) -> Result<u64>;
}
fn authorized(stored: Option<&[u8]>, digest: &[u8]) -> bool {
    stored.is_some_and(|d| d.len() == 32 && bool::from(d.ct_eq(digest)))
}

const CONFIG_ERROR: &str =
    "Set exactly one database URL, URL file, or explicit legacy SQLite path.";
const INVALID_URL: &str =
    "Expected a PostgreSQL, MySQL or MongoDB URL for a dedicated HopTerm database.";
#[cfg(not(all(
    feature = "mysql-store",
    feature = "postgres-store",
    feature = "mongo-store"
)))]
const NO_DRIVER: &str = "Missing database driver. Build hopterm-backup with --features remote.";
enum Database {
    Legacy(PathBuf),
    Remote {
        url: Zeroizing<String>,
        allow_plaintext: bool,
    },
}
impl Database {
    fn from_env() -> Result<Self> {
        let direct = env::var_os("HOPTERM_BACKUP_DATABASE_URL");
        let file = env::var_os("HOPTERM_BACKUP_DATABASE_URL_FILE");
        let path = env::var_os("HOPTERM_BACKUP_DB");
        let raw = match (direct, file, path) {
            (None, None, Some(path)) if !path.is_empty() => return Ok(Self::Legacy(path.into())),
            (Some(url), None, None) => url.into_string().map_err(|_| INVALID_URL)?,
            (None, Some(path), None) => {
                let mut text = String::new();
                fs::File::open(path)
                    .and_then(|f| f.take(8195).read_to_string(&mut text))
                    .map_err(|_| "Cannot read database URL file.")?;
                text
            }
            _ => return Err(CONFIG_ERROR),
        };
        let mut url = Zeroizing::new(raw);
        let len = url.trim_end_matches(['\r', '\n']).len();
        if url.len() >= 8195 || len > 8192 || len == 0 {
            return Err(INVALID_URL);
        }
        url.truncate(len);
        if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(INVALID_URL);
        }
        let allow_plaintext = match env::var_os("HOPTERM_BACKUP_ALLOW_PLAINTEXT") {
            None => false,
            Some(s) if s == "0" => false,
            Some(s) if s == "1" => true,
            _ => return Err("Invalid database transport setting."),
        };
        Ok(Self::Remote {
            url,
            allow_plaintext,
        })
    }

    fn open(&self) -> Result<Box<dyn Store>> {
        match self {
            Self::Legacy(path) => sqlite::connect(path),
            Self::Remote {
                url,
                allow_plaintext,
            } => connect_remote(url, *allow_plaintext),
        }
    }
}

fn connect_remote(url: &str, allow_plaintext: bool) -> Result<Box<dyn Store>> {
    let Some((scheme, _)) = url.split_once("://") else {
        return Err(INVALID_URL);
    };
    let _ = allow_plaintext;
    match scheme {
        #[cfg(feature = "postgres-store")]
        "postgres" | "postgresql" => postgres::connect(url, allow_plaintext),
        #[cfg(not(feature = "postgres-store"))]
        "postgres" | "postgresql" => Err(NO_DRIVER),
        #[cfg(feature = "mysql-store")]
        "mysql" => mysql::connect(url, allow_plaintext),
        #[cfg(not(feature = "mysql-store"))]
        "mysql" => Err(NO_DRIVER),
        #[cfg(feature = "mongo-store")]
        "mongodb" | "mongodb+srv" => mongo::connect(url, allow_plaintext),
        #[cfg(not(feature = "mongo-store"))]
        "mongodb" | "mongodb+srv" => Err(NO_DRIVER),
        _ => Err(INVALID_URL),
    }
}

fn handle(conn: &mut dyn Store, socket: TcpStream) -> Result<()> {
    let mut io = wire::Stream::new(socket);
    if &wire::read::<8>(&mut io)? != wire::MAGIC {
        return Err("Unknown protocol.");
    }
    let [op] = wire::read::<1>(&mut io)?;
    let mut key = Zeroizing::new([0u8; 32]);
    io.read_exact(&mut key[..]).map_err(|_| "Missing token.")?;
    let digest = Sha256::digest(&key[..]);
    drop(key);
    if !conn.authorized(&digest)? {
        return wire::write(&mut io, &[wire::DENIED]);
    }
    wire::write(&mut io, &[wire::OK])?;
    match op {
        wire::PUT => {
            let next = conn.head()?.checked_add(1).ok_or(STORAGE_ERROR)?;
            wire::check_revision(next)?;
            wire::write(&mut io, &next.to_be_bytes())?;
            let bytes = wire::read_blob(&mut io)?;
            if crypto::revision(&bytes)? != next {
                return wire::write(&mut io, &[wire::CONFLICT]);
            }
            let status = conn.append(Some(&digest), next, &bytes).inspect_err(|_| {
                let _ = wire::write(&mut io, &[wire::STORAGE]);
            })?;
            wire::write(&mut io, &[status])
        }
        wire::GET => {
            let requested = u64::from_be_bytes(wire::read(&mut io)?);
            if requested != 0 {
                wire::check_revision(requested)?;
            }
            let result = conn.read(Some(&digest), requested).inspect_err(|_| {
                let _ = wire::write(&mut io, &[wire::STORAGE]);
            })?;
            match result {
                Snapshot::Found(n, bytes)
                    if (requested == 0 || requested == n) && crypto::revision(&bytes) == Ok(n) =>
                {
                    wire::write(&mut io, &[wire::OK])?;
                    wire::send_blob(&mut io, &bytes)
                }
                Snapshot::Denied => wire::write(&mut io, &[wire::DENIED]),
                Snapshot::Missing => wire::write(&mut io, &[wire::MISSING]),
                _ => wire::write(&mut io, &[wire::STORAGE]),
            }
        }
        _ => Err("Unsupported operation."),
    }
}

fn serve(db: &Database, in_container: bool) -> Result<()> {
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
        workers.push(Some(db.open()?));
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
                            if conn.is_none() {
                                conn = db.open().ok();
                            }
                            if let Some(store) = conn.as_mut()
                                && handle(store.as_mut(), socket) == Err(STORAGE_ERROR)
                            {
                                // A commit may have succeeded before the connection dropped.
                                // Reconnect for the next request without replaying the write.
                                conn = None;
                            }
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
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    let db = Database::from_env()?;
    if args == ["serve"] {
        return serve(&db, false);
    }
    if args == ["serve", "--container"] {
        return serve(&db, true);
    }
    let mut conn = db.open()?;
    match args.as_slice() {
        [cmd] if cmd == "pair" => {
            let token = Zeroizing::new(crypto::generate(crypto::TOKEN)?);
            let key = crypto::decode(&token, crypto::TOKEN)?;
            let digest = Sha256::digest(&key[..]);
            conn.pair(Some(&digest))?;
            println!("{}", token.as_str());
        }
        [cmd] if cmd == "revoke" => conn.pair(None)?,
        [cmd] if cmd == "history" => {
            let rows = conn.history()?;
            println!("Revision\tReceived (UTC)\tBytes");
            for (revision, time, len) in rows {
                if time.chars().any(char::is_control) {
                    return Err(STORAGE_ERROR);
                }
                println!("{revision}\t{time}\t{len}");
            }
        }
        [cmd, rev, output] if cmd == "export" => {
            let n = number(rev)?;
            let Snapshot::Found(found, bytes) = conn.read(None, n)? else {
                return Err("No matching revision.");
            };
            if found != n || crypto::revision(&bytes)? != n {
                return Err("Revision mismatch.");
            }
            write_new(Path::new(output), &bytes)?;
        }
        [cmd, rev] if cmd == "prune-before" => {
            let removed = conn.prune(number(rev)?)?;
            println!("Removed {removed} earlier revisions.");
        }
        _ => return Err(USAGE),
    }
    Ok(())
}
