//! Optional master-password protection for SSH login passwords.
//!
//! Keep one owner on a dedicated worker. It must service idle ticks and lock
//! events. Persist only the header and sealed bytes, never a plaintext backup.
//! No recovery key, OS-store fallback or master-password reset is built in.

mod crypto;
mod format;

pub use format::Binding;
use format::Header;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Idle time since the last trusted user interaction.
pub const IDLE_LIMIT: Duration = Duration::from_secs(300);
pub const MIN_PASSPHRASE: usize = 8;
pub const MAX_SECRET: usize = 16 * 1024;
type Key = Zeroizing<Vec<u8>>;

/// Failures deliberately carry no sensitive inputs or diagnostic strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Locked,
    Authentication,
    InvalidFormat,
    InvalidBinding,
    InvalidPassphrase,
    InvalidLength,
    CryptoUnavailable,
}

/// Only genuine foreground activity resets the idle timer.
#[derive(Debug, Clone, Copy)]
pub enum Event {
    Tick,
    UserActivity,
    ScreenLocked,
    Suspend,
}

/// Session state. Dropping or locking the vault wipes its unwrapped key.
pub struct Vault {
    header: Header,
    key: Option<Key>,
    last_activity: Instant,
    idle_lock: bool,
}

impl Vault {
    /// Create an unlocked vault with an independent random key and identifier.
    /// Passphrases require 8 Unicode scalar values, at most 1,024 UTF-8
    /// bytes and at least one non-whitespace character. No normalization.
    pub fn create(passphrase: String) -> Result<Self, Error> {
        let passphrase = Zeroizing::new(passphrase);
        let mut key = Zeroizing::new(vec![0; 32]);
        crypto::random(&mut key)?;
        let mut id = [0; 16];
        crypto::random(&mut id)?;
        let header = Header::wrap(&id, &key, &passphrase)?;
        Ok(Self {
            header,
            key: Some(key),
            last_activity: Instant::now(),
            idle_lock: true,
        })
    }

    /// Load the fixed-size envelope without trusting it or allocating KDF memory.
    /// Authentication happens during unlock.
    pub fn from_header(bytes: &[u8]) -> Result<Self, Error> {
        Ok(Self {
            header: Header::parse(bytes)?,
            key: None,
            last_activity: Instant::now(),
            idle_lock: true,
        })
    }

    /// Encrypted header for durable storage alongside opaque credential records.
    pub fn header(&self) -> &[u8] {
        &self.header.0
    }

    /// Rotation may replace the wrapping key and salt but must keep the vault ID.
    /// This only checks identity. The passphrase still authenticates the envelope.
    pub fn same_identity(&self, header: &[u8]) -> bool {
        Header::parse(header).is_ok_and(|other| other.id() == self.header.id())
    }

    /// Always drop the previous session first. Failure leaves the vault locked.
    pub fn unlock(&mut self, passphrase: String) -> Result<(), Error> {
        let passphrase = Zeroizing::new(passphrase);
        self.lock();
        self.key = Some(self.header.unwrap_key(&passphrase)?);
        self.last_activity = Instant::now();
        Ok(())
    }

    /// Change the idle policy for this process only. Never extend an
    /// already expired key, or suppress explicit suspend and lock events.
    pub fn set_idle_lock(&mut self, enabled: bool) {
        if enabled != self.idle_lock {
            self.on_event(Event::Tick);
            self.idle_lock = enabled;
            self.last_activity = Instant::now();
        }
    }

    /// Wipe the unwrapped key immediately.
    pub fn lock(&mut self) {
        self.key = None;
    }

    /// Recheck the idle deadline before authorizing a password export. This
    /// must not reset the deadline or expose the data encryption key.
    pub fn is_unlocked(&mut self) -> bool {
        self.key().is_ok()
    }

    /// Send periodic ticks even with no pending requests. Background work
    /// such as resource polling must never count as user interaction.
    pub fn on_event(&mut self, event: Event) {
        self.on_event_at(event, Instant::now());
    }

    fn on_event_at(&mut self, event: Event, now: Instant) {
        if matches!(event, Event::ScreenLocked | Event::Suspend)
            || (self.idle_lock && now.duration_since(self.last_activity) >= IDLE_LIMIT)
        {
            self.lock();
        } else if matches!(event, Event::UserActivity) && self.key.is_some() {
            self.last_activity = now;
        }
    }

    fn key(&mut self) -> Result<&[u8], Error> {
        self.on_event(Event::Tick);
        self.key.as_deref().map(Vec::as_slice).ok_or(Error::Locked)
    }

    /// Require the current passphrase even when unlocked. Atomically persist
    /// the new header after success. Previously copied headers remain sensitive.
    pub fn change_passphrase(&mut self, current: String, replacement: String) -> Result<(), Error> {
        let current = Zeroizing::new(current);
        let replacement = Zeroizing::new(replacement);
        self.key()?;
        let key = self.header.unwrap_key(&current)?;
        let next = Header::wrap(self.header.id(), &key, &replacement)?;
        self.key()?;
        self.header = next;
        Ok(())
    }

    /// Consume a password and return an authenticated, versioned ciphertext.
    pub fn seal(&mut self, binding: &Binding<'_>, password: Vec<u8>) -> Result<Vec<u8>, Error> {
        let mut password = Zeroizing::new(password);
        self.key()?;
        if !(1..=MAX_SECRET).contains(&password.len()) {
            return Err(Error::InvalidLength);
        }
        let aad = binding.aad(self.header.id())?;
        let mut record =
            Vec::with_capacity(format::RECORD.len() + crypto::OVERHEAD + password.len());
        record.extend_from_slice(format::RECORD);
        crypto::seal(self.key()?, &aad, &mut password, &mut record)?;
        Ok(record)
    }

    /// Check version and length before accepting a persisted record. Only
    /// with_password verifies the ciphertext and its binding after unlock.
    pub fn validate_record(record: &[u8]) -> Result<(), Error> {
        let body = record
            .strip_prefix(format::RECORD)
            .ok_or(Error::InvalidFormat)?;
        if !(1..=MAX_SECRET).contains(&body.len().saturating_sub(crypto::OVERHEAD)) {
            return Err(Error::InvalidLength);
        }
        Ok(())
    }

    /// Authenticate before passing a temporary view to the SSH client.
    /// The caller must keep any downstream copies short-lived and unlogged.
    pub fn with_password<T>(
        &mut self,
        binding: &Binding<'_>,
        record: &[u8],
        use_password: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, Error> {
        self.key()?;
        Self::validate_record(record)?;
        let sealed = &record[format::RECORD.len()..];
        let aad = binding.aad(self.header.id())?;
        let password = crypto::open(self.key()?, &aad, sealed)?;
        Ok(use_password(&password))
    }
}

#[cfg(test)]
mod tests;
