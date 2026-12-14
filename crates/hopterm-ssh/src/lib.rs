//! SSH sessions, PTY events, SFTP transfers and resource sampling.
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};
mod auth;
mod backup;
mod connection;
mod files;
mod keygen;
mod monitor;
mod persistent;
mod tunnels;
mod vpn;
pub use auth::{AuthQuestion, AuthRequest, Identity, Prompt};
pub use backup::{BackupRequest, BackupRoute, BackupStream};
pub use connection::{Gateway, connect, connect_files, connect_persistent, connect_via};
pub use files::{
    FileAction, FileReply, FileSnapshot, MAX_TEXT_BYTES, TextEncoding, copy_between,
    valid_local_path,
};
pub use hopterm_resources::{FileHandles, Mount, Rates};
pub use keygen::{GeneratedKey, generate_ed25519};
pub use persistent::PersistentShell;
pub use russh::kex::Name as KeyExchange;
pub use tunnels::{TunnelDirection, TunnelSpec, TunnelState};
pub use vpn::{VpnAction, VpnRequest};

/// An upload found a regular file with the same name. Retry with `replace`
/// to overwrite it. Other collisions keep the ordinary "already exists" error.
pub const FILE_EXISTS: &str = "A file with this name already exists.";
/// Cancellation receipt for a resumable upload whose verified staging file
/// was removed or confirmed absent. Other errors keep the recovery record.
pub const PARTIAL_REMOVED: &str = "Upload cancelled. No partial file remains.";
/// Cancellation of a tracked download confirmed that no local partial remains.
pub const DOWNLOAD_REMOVED: &str = "Download cancelled. No partial file remains.";

/// The worker has stopped, so another explicit review may safely resume this job.
pub const TRANSFER_PAUSED: &str = "Paused";

type Outcome<T> = Result<T, &'static str>;
type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Waker {
    callback: Option<Wake>,
    pending: bool,
}

#[derive(Clone)]
struct Events {
    kex: Arc<Mutex<Option<KeyExchange>>>,
    windows_server: Arc<std::sync::atomic::AtomicBool>,
    authenticated: Arc<std::sync::atomic::AtomicBool>,
    tx: mpsc::SyncSender<Event>,
    waker: Arc<Mutex<Waker>>,
    relays: Arc<tokio::sync::Semaphore>,
}

impl Events {
    fn send(&self, event: Event) -> Outcome<()> {
        match &event {
            Event::Connected => self.relays.add_permits(128),
            Event::Closed => self.relays.close(),
            _ => {}
        }
        // A peer may trigger repeated per-connection warnings. These are
        // advisory, so they must never stall the SSH dispatch thread.
        if matches!(
            event,
            Event::Tunnel {
                state: TunnelState::Warning(_),
                ..
            }
        ) {
            match self.tx.try_send(event) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(_)) => return Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => return Err("Session closed"),
            }
        } else {
            self.tx.send(event).map_err(|_| "Session closed")?;
        }
        // The callback can immediately drain the queue, so publish first
        // and invoke outside the lock.
        let wake = {
            let mut state = self.waker.lock().unwrap();
            let Some(callback) = state.callback.clone() else {
                state.pending = true;
                return Ok(());
            };
            callback
        };
        wake();
        Ok(())
    }
}

pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
    pub known_fingerprint: Option<String>,
    pub cols: u32,
    pub rows: u32,
    pub monitor: bool,
    pub shell_integration: bool,
}

pub enum Auth {
    Agent,
    Interactive,
    KeyFile {
        path: PathBuf,
        passphrase: Option<String>,
    },
    Password(String),
}

pub struct Session {
    kex: Arc<Mutex<Option<KeyExchange>>>,
    windows_server: Arc<std::sync::atomic::AtomicBool>,
    authenticated: Arc<std::sync::atomic::AtomicBool>,
    gateway: Arc<std::sync::OnceLock<Gateway>>,
    pub tx: mpsc::Sender<Command>,
    pub rx: mpsc::Receiver<Event>,
    waker: Arc<Mutex<Waker>>,
    relays: Arc<tokio::sync::Semaphore>,
}

impl Session {
    fn channels() -> (Self, mpsc::Receiver<Command>, Events) {
        let (tx, commands) = mpsc::channel();
        let (events, rx) = mpsc::sync_channel(256);
        let waker = Arc::default();
        let relays = Arc::new(tokio::sync::Semaphore::new(0));
        let sender = Events {
            kex: Arc::default(),
            windows_server: Arc::default(),
            authenticated: Arc::default(),
            tx: events,
            waker: Arc::clone(&waker),
            relays: relays.clone(),
        };
        (
            Self {
                kex: Arc::clone(&sender.kex),
                windows_server: Arc::clone(&sender.windows_server),
                authenticated: Arc::clone(&sender.authenticated),
                gateway: Arc::default(),
                tx,
                rx,
                waker,
                relays,
            },
            commands,
            sender,
        )
    }

    /// Negotiated by this hop, including any later rekey. This is separate
    /// from the host signature and the user's login method.
    pub fn key_exchange(&self) -> Option<KeyExchange> {
        *self.kex.lock().ok()?
    }

    /// A compatibility hint from the negotiated server identification.
    /// This hint never grants trust or changes authentication.
    pub fn windows_server(&self) -> bool {
        self.windows_server
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Authentication and the later shell request are separate SSH steps.
    pub fn authenticated(&self) -> bool {
        self.authenticated
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Available only after the server has accepted this authenticated session.
    pub fn gateway(&self) -> Option<Gateway> {
        self.gateway.get().filter(|g| g.active()).cloned()
    }

    /// Install or replace the notification used to wake an event-driven UI.
    /// Called after each event is queued. Events preceding the first registration
    /// cause one immediate notification. Keep the callback short and nonblocking.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        let wake: Wake = Arc::new(wake);
        let (previous, pending) = {
            let mut state = self.waker.lock().unwrap();
            let previous = state.callback.replace(Arc::clone(&wake));
            (previous, std::mem::take(&mut state.pending))
        };
        drop(previous);
        if pending {
            wake();
        }
    }
}

pub enum Command {
    Trust(bool),
    Input(Vec<u8>),
    Resize {
        cols: u32,
        rows: u32,
    },
    Monitor(bool),
    MonitorNetwork(bool),
    /// IDs are scoped to this authenticated tab and must be unique.
    StartTunnel {
        id: u64,
        spec: TunnelSpec,
    },
    StopTunnel(u64),
    #[doc(hidden)]
    Relay(Box<files::Relay>),
    Backup(BackupRequest),
    Vpn(Box<VpnRequest>),
    List(String),
    #[doc(hidden)]
    FileTool(Box<files::FileRequest>),
    /// Create a new remote directory. The parent must already exist.
    Mkdir(String),
    /// Rename an existing regular file or directory within its parent.
    Rename {
        from: String,
        to: String,
    },
    /// `replace` lets one regular file overwrite an existing regular file
    /// with the same name. Folders, links and special files are never replaced.
    Upload {
        id: u64,
        local: PathBuf,
        remote: String,
        replace: bool,
    },
    /// Persist one regular upload across session shutdown. The caller binds
    /// the random job token to the original endpoint, account, fingerprint,
    /// paths and source metadata, and obtains consent before each resume.
    UploadResumable {
        id: u64,
        local: PathBuf,
        remote: String,
        token: uuid::Uuid,
        resume: bool,
        replace: bool,
        expected_size: u64,
        expected_modified: std::time::SystemTime,
    },
    Download {
        id: u64,
        remote: String,
        local: PathBuf,
    },
    /// Copy one regular file. A retry requires a pinned session, fresh consent
    /// and the last durable SHA-256 checkpoint from the same approved job.
    DownloadResumable {
        id: u64,
        local: PathBuf,
        remote: String,
        token: uuid::Uuid,
        resume: bool,
        expected_size: u64,
        expected_modified: u64,
        offset: u64,
        digest: [u8; 32],
        /// On resume, also read and hash the saved prefix on the server.
        verify_remote: bool,
    },
    /// Stop an explicitly tracked transfer, retaining its verified partial.
    Pause(u64),
    Cancel(u64),
    Close,
}

#[derive(Debug)]
pub enum Event {
    Data(Vec<u8>),
    HostKey {
        fingerprint: String,
        algorithm: String,
    },
    /// A single-use prompt, emitted only after SSH server verification.
    Authentication(AuthRequest),
    Connected,
    /// Current pane's directory from the authenticated tmux session.
    PersistentDirectory(String),
    Tunnel {
        id: u64,
        state: TunnelState,
    },
    Directory {
        path: String,
        entries: Vec<Entry>,
    },
    ListFailed(String),
    Changed(Result<(), String>),
    Metrics(Metrics),
    /// The staged prefix is durable. Store the byte count and digest together.
    DownloadCheckpoint {
        id: u64,
        bytes: u64,
        digest: [u8; 32],
    },
    Transfer {
        id: u64,
        bytes: u64,
        done: bool,
        error: Option<String>,
    },
    Error(String),
    Closed,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: Option<u64>,
}

#[derive(Debug, Default, Clone)]
pub struct Metrics {
    /// Start of this collector. A late reply can arrive after the UI has
    /// requested a new collector, even if its sample timestamp is recent.
    pub collector_started: Option<std::time::Instant>,
    /// Local monotonic timestamp when the complete response arrived.
    pub sampled_at: Option<std::time::Instant>,
    /// Elapsed milliseconds, including collection on the server. Zero means less than 1 ms.
    pub response_ms: Option<u64>,
    pub cpu: Option<f64>,
    pub used_kib: Option<u64>,
    pub total_kib: Option<u64>,
    pub disk: Option<u64>,
    pub disk_total_kib: Option<u64>,
    /// Used 1024-byte blocks on `/`, exact where the percent is rounded.
    pub disk_used_kib: Option<u64>,
    pub handles: Option<FileHandles>,
    pub mounts: Arc<[Mount]>,
    pub devices: Arc<[(String, Option<Rates>)]>,
    pub interface: Option<String>,
    pub rx: Option<f64>,
    pub tx: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn registration_catches_up_once_and_replacement_takes_effect() {
        let (session, _, events) = Session::channels();
        events.send(Event::Connected).unwrap();
        events.send(Event::Data(vec![42])).unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let first = count.clone();
        session.set_waker(move || {
            first.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(count.load(Ordering::Relaxed), 1);
        let other = events.clone();
        let (tx, rx) = mpsc::channel();
        session.set_waker(move || tx.send(()).unwrap());
        assert!(rx.try_recv().is_err());
        other.send(Event::Metrics(Metrics::default())).unwrap();
        events.send(Event::Closed).unwrap();
        assert_eq!(rx.try_iter().count(), 2);
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert_eq!(session.rx.try_iter().count(), 4);
    }

    #[test]
    fn wake_runs_outside_lock_and_stops_on_disconnect() {
        let (session, _, events) = Session::channels();
        let state = Arc::downgrade(&session.waker);
        let (tx, wakeups) = mpsc::channel();
        session.set_waker(move || {
            assert!(state.upgrade().unwrap().try_lock().is_ok());
            tx.send(()).unwrap();
        });
        events.send(Event::Connected).unwrap();
        wakeups.try_recv().unwrap();
        assert!(matches!(session.rx.try_recv(), Ok(Event::Connected)));
        drop(session);
        assert!(events.send(Event::Closed).is_err());
        assert!(wakeups.try_recv().is_err());
    }
}
