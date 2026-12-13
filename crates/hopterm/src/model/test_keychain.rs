//! In-memory per-thread provider. No unit test may touch the user's OS keyring.
use super::Secret;
use std::{cell::RefCell, collections::HashMap};

pub use ::keyring::Error;

fn unavailable() -> Error {
    Error::NoStorageAccess("Synthetic provider is unavailable".into())
}
#[derive(Default)]
struct State {
    entries: HashMap<String, Secret>,
    fail_after: Option<usize>,
    refuse_delete: bool,
    lose_write: bool,
    lose_ack: bool,
}
thread_local!(static STATE:RefCell<State> = RefCell::default());

pub fn reset() {
    STATE.with_borrow_mut(|s| *s = State::default());
}
pub fn fail_after(n: usize) {
    STATE.with_borrow_mut(|s| s.fail_after = Some(n));
}
pub fn refuse_delete() {
    STATE.with_borrow_mut(|s| s.refuse_delete = true);
}
pub fn lose_write() {
    STATE.with_borrow_mut(|s| s.lose_write = true);
}
pub fn lose_acknowledgement() {
    STATE.with_borrow_mut(|s| s.lose_ack = true);
}
pub fn count() -> usize {
    STATE.with_borrow(|s| s.entries.len())
}
// Sync workers and the main thread share these random per-link IDs. Keep
// fault injection for ordinary keychain tests isolated on their own threads.
fn sync_entries() -> &'static std::sync::Mutex<HashMap<String, Secret>> {
    static ENTRIES: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Secret>>> =
        std::sync::OnceLock::new();
    ENTRIES.get_or_init(Default::default)
}
pub struct Entry(String);
impl Entry {
    pub fn new(service: &str, target: &str) -> Result<Self, Error> {
        if service != "HopTerm" {
            return Err(unavailable());
        }
        Ok(Self(target.into()))
    }
    pub fn get_password(&self) -> Result<String, Error> {
        if self.0.starts_with("sync-") || self.0.contains("[sync-keychain.invalid]") {
            return sync_entries()
                .lock()
                .unwrap()
                .get(&self.0)
                .map(|s| s.to_string())
                .ok_or(Error::NoEntry);
        }
        STATE.with_borrow(|s| {
            s.entries
                .get(&self.0)
                .map(|x| x.to_string())
                .ok_or(Error::NoEntry)
        })
    }
    pub fn set_password(&self, value: &str) -> Result<(), Error> {
        if self.0.starts_with("sync-") || self.0.contains("[sync-keychain.invalid]") {
            sync_entries()
                .lock()
                .unwrap()
                .insert(self.0.clone(), Secret::new(value.into()));
            return Ok(());
        }
        STATE.with_borrow_mut(|s| {
            if s.fail_after.is_some_and(|n| s.entries.len() >= n) {
                return Err(unavailable());
            }
            if !s.lose_write {
                s.entries.insert(self.0.clone(), Secret::new(value.into()));
            }
            if s.lose_ack {
                return Err(unavailable());
            }
            Ok(())
        })
    }
    pub fn delete_credential(&self) -> Result<(), Error> {
        if self.0.starts_with("sync-") || self.0.contains("[sync-keychain.invalid]") {
            return sync_entries()
                .lock()
                .unwrap()
                .remove(&self.0)
                .map(drop)
                .ok_or(Error::NoEntry);
        }
        STATE.with_borrow_mut(|s| {
            if s.refuse_delete {
                return Err(unavailable());
            }
            s.entries.remove(&self.0).map(drop).ok_or(Error::NoEntry)
        })
    }
}
