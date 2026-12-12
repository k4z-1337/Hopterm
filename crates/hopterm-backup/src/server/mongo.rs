//! Each deployment owns two collections in a dedicated replica-set database.
//! Keep the credential document even after revocation. Its write lock orders
//! authorization, rotation, append, readback and pruning across server processes.
use super::{
    Entry, MAX_REVISIONS, MAX_STORED_BYTES, Result, STORAGE_ERROR, Snapshot, Store, authorized,
    crypto, wire,
};
use mongodb::{
    bson::{Binary, DateTime, Document, doc, spec::BinarySubtype},
    error::{Error, Result as DbResult},
    options::{AuthMechanism, ClientOptions, ConnectionString, ReadConcern, Tls, WriteConcern},
    sync::{Client, ClientSession, Collection},
};
use std::time::{Duration, Instant};

const CONFIG: &str = "Use an authenticated MongoDB URI with a dedicated database and verified TLS.";
const TIMEOUT: Duration = Duration::from_secs(5);
const KEEP_DIRECT: usize = 25;

struct Mongo {
    client: Client,
    guard: Collection<Document>,
    snapshots: Collection<Document>,
}

fn options(url: &str, allow_plaintext: bool) -> Result<ClientOptions> {
    let uri = ConnectionString::parse(url).map_err(|_| CONFIG)?;
    parsed_options(uri, allow_plaintext)
}

fn parsed_options(mut uri: ConnectionString, allow_plaintext: bool) -> Result<ClientOptions> {
    let name = uri.default_database.as_deref().ok_or(CONFIG)?;
    if name.is_empty()
        || name.len() > 63
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "admin" | "local" | "config"
        )
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || uri.tls_insecure() == Some(true)
    {
        return Err(CONFIG);
    }
    match &uri.tls {
        Some(Tls::Disabled) if !allow_plaintext => return Err(CONFIG),
        Some(Tls::Enabled(o)) if o.allow_invalid_certificates == Some(true) => return Err(CONFIG),
        None if !allow_plaintext => uri.tls = Some(Tls::Enabled(Default::default())),
        _ => (),
    }
    let auth = uri.credential.as_ref().ok_or(CONFIG)?;
    let authenticated = match auth.mechanism.as_ref() {
        None | Some(AuthMechanism::ScramSha1 | AuthMechanism::ScramSha256) => {
            auth.username.as_ref().is_some_and(|u| !u.trim().is_empty())
                && auth.password.as_ref().is_some_and(|s| !s.is_empty())
        }
        Some(AuthMechanism::MongoDbX509) => {
            matches!(&uri.tls, Some(Tls::Enabled(o)) if o.cert_key_file_path.is_some())
        }
        _ => false,
    };
    if !authenticated {
        return Err(CONFIG);
    }
    let mut opts = ClientOptions::parse(uri).run().map_err(|_| CONFIG)?;
    opts.connect_timeout = Some(TIMEOUT);
    opts.server_selection_timeout = Some(TIMEOUT);
    opts.max_pool_size = Some(4);
    opts.min_pool_size = Some(0);
    // Never honor a URI selecting stale replicas or unacknowledged writes.
    opts.selection_criteria = None;
    opts.read_concern = Some(ReadConcern::majority());
    let mut majority = WriteConcern::majority();
    majority.w_timeout = Some(TIMEOUT);
    opts.write_concern = Some(majority);
    Ok(opts)
}

pub(super) fn connect(url: &str, allow_plaintext: bool) -> Result<Box<dyn Store>> {
    open(options(url, allow_plaintext)?, true)
}

#[cfg(feature = "direct")]
fn direct_options(url: &str, allow_plaintext: bool) -> Result<ClientOptions> {
    use mongodb::options::{HostInfo, ServerAddress};
    use std::net::IpAddr;

    let mut uri = ConnectionString::parse(url).map_err(|_| CONFIG)?;
    let name = uri.default_database.as_deref().ok_or(CONFIG)?;
    if name.len() > 48
        || !name.starts_with(|c: char| c.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(CONFIG);
    }
    let dns = |host: &str| {
        host.len() <= 253
            && host.bytes().any(|b| b.is_ascii_alphabetic())
            && host.split('.').all(|part| {
                (1..=63).contains(&part.len())
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    };
    let loopback = match &uri.host_info {
        HostInfo::HostIdentifiers(seeds) => {
            let [ServerAddress::Tcp { host, port }] = seeds.as_slice() else {
                return Err(CONFIG);
            };
            if *port == Some(0) {
                return Err(CONFIG);
            }
            match host.parse::<IpAddr>() {
                Ok(ip) => ip.is_loopback(),
                Err(_) if dns(host) => false,
                _ => return Err(CONFIG),
            }
        }
        HostInfo::DnsRecord(host) if dns(host) => false,
        _ => return Err(CONFIG),
    };
    // An isolated test may opt in to a numeric loopback address. Do not let
    // topology discovery extend that exception to a second host.
    if allow_plaintext && loopback {
        uri.direct_connection = Some(true);
    }
    parsed_options(uri, allow_plaintext && loopback)
}

#[cfg(feature = "direct")]
pub(super) fn direct(url: &str, allow_plaintext: bool, create: bool) -> Result<Box<dyn Store>> {
    open(direct_options(url, allow_plaintext)?, create)
}

fn open(opts: ClientOptions, create: bool) -> Result<Box<dyn Store>> {
    let client = Client::with_options(opts).map_err(|_| STORAGE_ERROR)?;
    let db = client.default_database().ok_or(CONFIG)?;
    let hello = db
        .run_command(doc! {"hello": 1, "maxTimeMS": 5000})
        .run()
        .map_err(|_| STORAGE_ERROR)?;
    if hello.get_str("setName").is_err() {
        return Err("MongoDB backups require a replica set, including on single-node servers.");
    }
    let guard = db.collection::<Document>("hopterm_credential");
    // A restore must not materialize a database if the user mistyped its name.
    if create
        && guard
            .find_one(doc! {"_id": 1})
            .max_time(TIMEOUT)
            .run()
            .map_err(|_| STORAGE_ERROR)?
            .is_none()
    {
        guard
            .update_one(doc! {"_id": 1}, doc! {"$setOnInsert": {"turn": 0_i64}})
            .upsert(true)
            .run()
            .map_err(|_| STORAGE_ERROR)?;
    }
    Ok(Box::new(Mongo {
        client,
        guard,
        snapshots: db.collection("hopterm_snapshots"),
    }))
}

fn binary(data: &[u8]) -> Binary {
    Binary {
        subtype: BinarySubtype::Generic,
        bytes: data.to_vec(),
    }
}

fn matches_digest(row: &Document, digest: &[u8]) -> bool {
    authorized(
        row.get_binary_generic("digest").ok().map(Vec::as_slice),
        digest,
    )
}

fn malformed() -> Error {
    Error::custom(())
}

fn number(doc: &Document) -> DbResult<u64> {
    doc.get_i64("_id")
        .ok()
        .filter(|n| *n > 0)
        .map(|n| n as u64)
        .ok_or_else(malformed)
}

impl Mongo {
    fn transaction<T>(
        &self,
        on_paired: Option<T>,
        mut work: impl FnMut(&mut ClientSession, &Document) -> DbResult<T>,
    ) -> Result<T> {
        let mut filter = doc! {"_id": 1};
        if on_paired.is_some() {
            // A direct append must never mutate a paired service database,
            // even if pairing races with a previously successful connection.
            filter.insert("digest", doc! {"$exists": false});
        }
        let deadline = Instant::now() + TIMEOUT;
        let mut session = self
            .client
            .start_session()
            .run()
            .map_err(|_| STORAGE_ERROR)?;
        for attempt in 0..6 {
            session
                .start_transaction()
                .read_concern(ReadConcern::snapshot())
                .max_commit_time(TIMEOUT)
                .run()
                .map_err(|_| STORAGE_ERROR)?;
            // Updating first prevents stale snapshot reads after a conflicting
            // token rotation. Keep all network I/O to the desktop outside this transaction.
            let guard = self
                .guard
                .find_one_and_update(filter.clone(), doc! {"$inc": {"turn": 1_i64}})
                .max_time(TIMEOUT)
                .session(&mut session)
                .run();
            if matches!(guard, Ok(None)) {
                session
                    .abort_transaction()
                    .run()
                    .map_err(|_| STORAGE_ERROR)?;
                return on_paired.ok_or(STORAGE_ERROR);
            }
            let result = guard.and_then(|g| work(&mut session, &g.ok_or_else(malformed)?));
            match result {
                Ok(value) => {
                    // Never replay an operation after an uncertain commit.
                    session
                        .commit_transaction()
                        .run()
                        .map_err(|_| STORAGE_ERROR)?;
                    return Ok(value);
                }
                Err(error) => {
                    let _ = session.abort_transaction().run();
                    if !error.contains_label("TransientTransactionError")
                        || Instant::now() >= deadline
                    {
                        return Err(STORAGE_ERROR);
                    }
                    std::thread::sleep(Duration::from_millis(5 << attempt));
                }
            }
        }
        Err(STORAGE_ERROR)
    }

    fn fetch(&self, revision: i64, session: Option<&mut ClientSession>) -> DbResult<Snapshot> {
        let filter = if revision == 0 {
            doc! {}
        } else {
            doc! {"_id": revision}
        };
        let query = self
            .snapshots
            .find_one(filter)
            .sort(doc! {"_id": -1})
            .max_time(TIMEOUT);
        let found = match session {
            Some(s) => query.session(s).run()?,
            None => query.run()?,
        };
        let Some(row) = found else {
            return Ok(Snapshot::Missing);
        };
        let n = number(&row)?;
        let data = row.get_binary_generic("sealed").map_err(|_| malformed())?;
        if !(crypto::MIN_BYTES..=crypto::MAX_BYTES).contains(&data.len()) {
            return Err(malformed());
        }
        Ok(Snapshot::Found(n, data.clone()))
    }

    // Ask MongoDB for the actual binary length. Never trust a client-supplied
    // size field or load the entire snapshot history to check the byte quota.
    fn entries(&self, session: &mut ClientSession) -> DbResult<Vec<Entry>> {
        let mut rows = self
            .snapshots
            .find(doc! {})
            .sort(doc! {"_id": -1})
            .projection(doc! {"received": 1, "size": {"$binarySize": "$sealed"}})
            .limit(MAX_REVISIONS + 1)
            .max_time(TIMEOUT)
            .session(&mut *session)
            .run()?;
        let mut result = Vec::new();
        for row in rows.iter(session) {
            let row = row?;
            let size = row.get_i32("size").map_err(|_| malformed())?;
            if result.len() >= MAX_REVISIONS as usize
                || !(crypto::MIN_BYTES..=crypto::MAX_BYTES).contains(&(size as usize))
            {
                return Err(malformed());
            }
            let time = row
                .get_datetime("received")
                .map_err(|_| malformed())?
                .try_to_rfc3339_string()
                .map_err(|_| malformed())?;
            result.push((number(&row)?, time, size as u64));
        }
        Ok(result)
    }
}

impl Store for Mongo {
    fn authorized(&mut self, digest: &[u8]) -> Result<bool> {
        let row = self
            .guard
            .find_one(doc! {"_id": 1})
            .max_time(TIMEOUT)
            .run()
            .map_err(|_| STORAGE_ERROR)?;
        Ok(row.is_some_and(|r| matches_digest(&r, digest)))
    }

    fn head(&mut self) -> Result<u64> {
        let row = self
            .snapshots
            .find_one(doc! {})
            .sort(doc! {"_id": -1})
            .projection(doc! {"_id": 1})
            .max_time(TIMEOUT)
            .run()
            .map_err(|_| STORAGE_ERROR)?;
        row.as_ref()
            .map_or(Ok(0), number)
            .map_err(|_| STORAGE_ERROR)
    }

    fn read(&mut self, digest: Option<&[u8]>, revision: u64) -> Result<Snapshot> {
        let revision = i64::try_from(revision).map_err(|_| STORAGE_ERROR)?;
        let Some(digest) = digest else {
            // Direct restore and administrative export are single read-only queries.
            return self.fetch(revision, None).map_err(|_| STORAGE_ERROR);
        };
        self.transaction(None, |session, guard| {
            if !matches_digest(guard, digest) {
                return Ok(Snapshot::Denied);
            }
            self.fetch(revision, Some(session))
        })
    }

    fn append(&mut self, digest: Option<&[u8]>, revision: u64, bytes: &[u8]) -> Result<u8> {
        if !(crypto::MIN_BYTES..=crypto::MAX_BYTES).contains(&bytes.len())
            || revision > i64::MAX as u64
        {
            return Err(STORAGE_ERROR);
        }
        self.transaction(
            digest.is_none().then_some(wire::DENIED),
            |session, guard| {
                if digest.is_some_and(|d| !matches_digest(guard, d)) {
                    return Ok(wire::DENIED);
                }
                let mut entries = self.entries(session)?;
                if entries.first().map_or(0, |e| e.0) + 1 != revision {
                    return Ok(wire::CONFLICT);
                }
                // Compute the quota on the post-prune set. Delete only after a
                // successful insert, in the same transaction, so failure loses nothing.
                let prune_through = if digest.is_none() {
                    let cutoff = entries.get(KEEP_DIRECT - 1).map(|e| e.0);
                    entries.truncate(KEEP_DIRECT - 1);
                    cutoff
                } else {
                    None
                };
                let total: u64 = entries.iter().map(|e| e.2).sum();
                if entries.len() as i64 >= MAX_REVISIONS
                    || total + bytes.len() as u64 > MAX_STORED_BYTES as u64
                {
                    return Ok(wire::FULL);
                }
                self.snapshots
                    .insert_one(doc! {
                        "_id": revision as i64, "received": DateTime::now(), "sealed": binary(bytes)
                    })
                    .session(&mut *session)
                    .run()?;
                if let Some(cutoff) = prune_through {
                    self.snapshots
                        .delete_many(doc! {"_id":{"$lte": cutoff as i64}})
                        .session(session)
                        .run()?;
                }
                Ok(wire::OK)
            },
        )
    }

    fn pair(&mut self, digest: Option<&[u8]>) -> Result<()> {
        self.transaction(None, |session, _| {
            let change = match digest {
                Some(d) => doc! {"$set":{"digest": binary(d)}},
                None => doc! {"$unset":{"digest":""}},
            };
            self.guard
                .update_one(doc! {"_id": 1}, change)
                .session(session)
                .run()?;
            Ok(())
        })
    }

    fn history(&mut self) -> Result<Vec<Entry>> {
        let mut session = self
            .client
            .start_session()
            .run()
            .map_err(|_| STORAGE_ERROR)?;
        self.entries(&mut session).map_err(|_| STORAGE_ERROR)
    }

    fn prune(&mut self, revision: u64) -> Result<u64> {
        self.transaction(None, |session, _| {
            let latest = self
                .snapshots
                .find_one(doc! {})
                .sort(doc! {"_id": -1})
                .projection(doc! {"_id": 1})
                .max_time(TIMEOUT)
                .session(&mut *session)
                .run()?;
            if revision > latest.as_ref().map_or(Ok(0), number)? {
                return Ok(None);
            }
            let removed = self
                .snapshots
                .delete_many(doc! {"_id":{"$lt": revision as i64}})
                .session(session)
                .run()?;
            Ok(Some(removed.deleted_count))
        })?
        .ok_or("Cannot remove the latest revision.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "direct")]
    #[test]
    fn direct_sync_handles_escaped_logins_and_limits_plaintext_to_loopback() {
        let url = "mongodb://demo%40team:a%3A%40%2F%3F%23%25@127.0.0.1:27017/hopterm_sync?authSource=admin";
        let opts = direct_options(url, true).unwrap();
        assert_eq!(opts.direct_connection, Some(true));
        let auth = opts.credential.unwrap();
        assert_eq!(auth.source.as_deref(), Some("admin"));
        assert_eq!(auth.username.as_deref(), Some("demo@team"));
        assert_eq!(auth.password.as_deref(), Some("a:@/?#%"));
        assert!(matches!(
            direct_options(url, false).unwrap().tls,
            Some(Tls::Enabled(_))
        ));
        let remote = url.replace("127.0.0.1", "db.example");
        assert!(matches!(
            direct_options(&remote, true).unwrap().tls,
            Some(Tls::Enabled(_))
        ));
        assert!(direct_options(&format!("{remote}&tls=false"), true).is_err());
        for db in ["admin", "1bad", "UPPER", "not-valid", &"x".repeat(49)] {
            assert!(direct_options(&url.replace("hopterm_sync", db), true).is_err());
        }
    }

    #[test]
    fn requires_a_dedicated_database_and_authenticated_connection() {
        for uri in [
            "mongodb://demo:sample@localhost/",
            "mongodb://demo:sample@localhost/admin",
            "mongodb://demo:sample@localhost/LOCAL",
            "mongodb://demo:sample@localhost/config",
            "mongodb://localhost/hopterm",
            "mongodb://demo@localhost/hopterm",
            "mongodb://demo:@localhost/hopterm",
        ] {
            assert!(matches!(options(uri, true), Err(CONFIG)));
        }
    }

    #[test]
    fn tls_defaults_to_verified_and_cannot_be_weakened() {
        let uri = "mongodb://demo:sample@localhost/hopterm";
        let opts = options(uri, false).unwrap();
        assert!(matches!(opts.tls, Some(Tls::Enabled(_))));
        let plain = format!("{uri}?tls=false");
        assert!(matches!(options(&plain, false), Err(CONFIG)));
        assert!(matches!(
            options(&plain, true).unwrap().tls,
            Some(Tls::Disabled)
        ));
        for name in [
            "tlsInsecure",
            "tlsAllowInvalidCertificates",
            "tlsAllowInvalidHostnames",
        ] {
            let insecure = format!("{uri}?tls=true&{name}=true");
            for allow in [false, true] {
                assert!(matches!(options(&insecure, allow), Err(CONFIG)));
            }
        }
    }
}
