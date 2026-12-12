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
pub fn count() -> usize {
    STATE.with_borrow(|s| s.entries.len())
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
        STATE.with_borrow(|s| {
            s.entries
                .get(&self.0)
                .map(|x| x.to_string())
                .ok_or(Error::NoEntry)
        })
    }
    pub fn set_password(&self, value: &str) -> Result<(), Error> {
        STATE.with_borrow_mut(|s| {
            if s.fail_after.is_some_and(|n| s.entries.len() >= n) {
                return Err(unavailable());
            }
            if !s.lose_write {
                s.entries.insert(self.0.clone(), Secret::new(value.into()));
            }
            Ok(())
        })
    }
    pub fn delete_credential(&self) -> Result<(), Error> {
        STATE.with_borrow_mut(|s| {
            if s.refuse_delete {
                return Err(unavailable());
            }
            s.entries.remove(&self.0).map(drop).ok_or(Error::NoEntry)
        })
    }
}
