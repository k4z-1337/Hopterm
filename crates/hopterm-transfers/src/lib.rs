//! Per-session remote directory tracking and upload planning.
//!
//! The desktop adapter owns focus, native file offers and authorization. Only
//! translate a confirmed local file copy or chooser result to `NativeFiles`.
//! Never infer an offer from a path-shaped string. Resolve desktop file URLs
//! through the platform API before calling this crate.
//!
//! ```
//! use hopterm_transfers::{Connection, Explorer, Focus, Gesture, Offer};
//! use std::path::PathBuf;
//!
//! let ssh = Connection {
//!     session_id: 4, generation: 2, account: "mira".into(),
//!     host: "atlas".into(), port: 22, host_key_sha256: [7; 32],
//! };
//! let mut files = Explorer::new(ssh.clone(), "/home/mira")?;
//! // The SSH adapter first checks the source and confirms the folder via SFTP.
//! files.verified_cwd(&ssh, 1, "/srv/app");
//! let pending = files.begin(Gesture::Paste, Focus::Files)?;
//! // Only now may the OS adapter request a typed file list from the clipboard.
//! let path = if cfg!(windows) { r"C:\work\log.txt" } else { "/work/log.txt" };
//! let offer = Offer::NativeFiles(vec![PathBuf::from(path)]);
//! // Supply the currently active explorer and focus again after async delivery.
//! let plan = pending.finish(&files, Focus::Files, offer)?;
//! assert_eq!(plan.items()[0].remote, "/srv/app/log.txt");
//! # Ok::<(), hopterm_transfers::Rejected>(())
//! ```
//!
//! This module never accesses the filesystem, clipboard, shell or network.
//! Before committing a copy the worker must check the bound connection, access
//! grants, file types, links, target-specific collisions and overwrite policy.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Identity supplied by the authenticated SSH session. Increment on reconnect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub session_id: u64,
    pub generation: u64,
    pub account: String,
    pub host: String,
    pub port: u16,
    pub host_key_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub connection: Connection,
    pub directory: String,
}

/// Create one explorer per authenticated connection generation.
pub struct Explorer {
    // A fresh snapshot invalidates an open dialog even after navigation A → B → A.
    shown: Arc<Destination>,
    latest_cwd: Option<(u64, String)>,
    follow: bool,
}

impl Explorer {
    /// Start at the canonical SFTP home while waiting for a verified directory.
    pub fn new(connection: Connection, home: &str) -> Result<Self, Rejected> {
        check_directory(home)?;
        Ok(Self {
            shown: Arc::new(Destination {
                connection,
                directory: home.into(),
            }),
            latest_cwd: None,
            follow: true,
        })
    }

    pub fn destination(&self) -> &Destination {
        &self.shown
    }

    pub fn follows_terminal(&self) -> bool {
        self.follow
    }

    /// Pin the visible directory, or immediately catch up to the last known cwd.
    pub fn set_follow(&mut self, follow: bool) {
        self.follow = follow;
        if follow && let Some((_, cwd)) = self.latest_cwd.clone() {
            self.display(&cwd);
        }
    }

    /// Pin a directory chosen manually after confirming access through SFTP.
    pub fn browse(&mut self, directory: &str) -> Result<(), Rejected> {
        check_directory(directory)?;
        self.follow = false;
        self.display(directory);
        Ok(())
    }

    /// Accept only trusted, SFTP-verified updates. Never pass raw terminal text.
    /// Assign increasing sequence numbers before async directory validation.
    /// Discard any in-flight checks from a previously active terminal pane.
    pub fn verified_cwd(&mut self, source: &Connection, sequence: u64, directory: &str) -> bool {
        if source != &self.shown.connection
            || self
                .latest_cwd
                .as_ref()
                .is_some_and(|(last, _)| sequence <= *last)
            || check_directory(directory).is_err()
        {
            return false;
        }
        self.latest_cwd = Some((sequence, directory.into()));
        if self.follow {
            self.display(directory);
        }
        true
    }

    fn display(&mut self, directory: &str) {
        if self.shown.directory != directory {
            self.shown = Arc::new(Destination {
                connection: self.shown.connection.clone(),
                directory: directory.into(),
            });
        }
    }

    /// Invalidate pending gestures when hiding Files, switching tabs or disconnecting.
    pub fn cancel_pending(&mut self) {
        self.shown = Arc::new((*self.shown).clone());
    }

    /// Capture the active view before awaiting a drop, dialog or clipboard read.
    pub fn begin(&self, gesture: Gesture<'_>, focus: Focus) -> Result<PendingUpload, Rejected> {
        let paste = matches!(gesture, Gesture::Paste);
        if paste && focus != Focus::Files {
            return Err(Rejected::NotFocused);
        }
        let mut target = (*self.shown).clone();
        if let Gesture::Drop(Some(folder)) = gesture {
            target.directory = child(&target.directory, folder)?;
        }
        Ok(PendingUpload {
            view: Arc::clone(&self.shown),
            target,
            paste,
        })
    }
}

pub enum Gesture<'a> {
    /// Drop on the visible list or one confirmed child directory.
    Drop(Option<&'a str>),
    Chooser,
    Paste,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Files,
    Terminal,
    Other,
}

pub enum Offer {
    NativeFiles(Vec<PathBuf>),
    Text,
    UriList,
    MoveOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    StaleDestination,
    NotFocused,
    UnsupportedOffer,
    EmptySelection,
    InvalidDirectory,
    InvalidLocalPath,
    InvalidName,
    DuplicateName,
}

/// A single-use gesture. Dropping it cancels the request.
pub struct PendingUpload {
    view: Arc<Destination>,
    target: Destination,
    paste: bool,
}

impl PendingUpload {
    /// A folder switch invalidates the original view, even after a return visit.
    pub fn is_current(&self, active: &Explorer) -> bool {
        Arc::ptr_eq(&self.view, &active.shown)
    }

    pub fn destination(&self) -> &Destination {
        &self.target
    }

    /// Reject the entire gesture if any item is invalid or ambiguous.
    pub fn finish(
        self,
        active: &Explorer,
        focus: Focus,
        offer: Offer,
    ) -> Result<UploadPlan, Rejected> {
        if !self.is_current(active) {
            return Err(Rejected::StaleDestination);
        }
        if self.paste && focus != Focus::Files {
            return Err(Rejected::NotFocused);
        }
        let Offer::NativeFiles(files) = offer else {
            return Err(Rejected::UnsupportedOffer);
        };
        if files.is_empty() {
            return Err(Rejected::EmptySelection);
        }
        let mut seen = HashSet::new();
        let mut items = Vec::with_capacity(files.len());
        for local in files {
            let name = local_name(&local)?;
            let remote = child(&self.target.directory, name)?;
            if !seen.insert(name.to_owned()) {
                return Err(Rejected::DuplicateName);
            }
            items.push(Item { local, remote });
        }
        Ok(UploadPlan {
            destination: self.target,
            items,
        })
    }
}

/// Read-only top-level copy plan. Directory traversal belongs to the worker.
pub struct UploadPlan {
    destination: Destination,
    items: Vec<Item>,
}

impl UploadPlan {
    pub fn destination(&self) -> &Destination {
        &self.destination
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }
}

pub struct Item {
    pub local: PathBuf,
    pub remote: String,
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn check_directory(path: &str) -> Result<(), Rejected> {
    if path == "/"
        || path
            .strip_prefix('/')
            .is_some_and(|rest| rest.split('/').all(valid_name))
    {
        Ok(())
    } else {
        Err(Rejected::InvalidDirectory)
    }
}

fn child(directory: &str, name: &str) -> Result<String, Rejected> {
    if !valid_name(name) {
        return Err(Rejected::InvalidName);
    }
    Ok(format!("{}/{name}", directory.trim_end_matches('/')))
}

fn local_name(path: &Path) -> Result<&str, Rejected> {
    let raw = path.to_str().ok_or(Rejected::InvalidLocalPath)?;
    if !path.is_absolute()
        || raw.starts_with("//")
        || raw.chars().any(char::is_control)
        || raw
            .split(std::path::is_separator)
            .any(|part| matches!(part, "." | ".."))
    {
        return Err(Rejected::InvalidLocalPath);
    }
    // This slice accepts ordinary drive paths only. Exclude UNC, devices and streams.
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_)))
        || raw[2..].contains(':')
    {
        return Err(Rejected::InvalidLocalPath);
    }
    let name = raw
        .rsplit(std::path::is_separator)
        .next()
        .unwrap_or_default();
    if name.is_empty() {
        return Err(Rejected::InvalidLocalPath);
    }
    Ok(name)
}
