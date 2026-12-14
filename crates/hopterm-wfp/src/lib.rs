//! Session-scoped Windows Filtering Platform rules for a single VPN client.
//!
//! Use a new random session ID and save it in the private recovery record
//! before arming. The static objects survive process exit and interface loss.
//! BFE shutdown, reboot or administrative changes invalidate the guarantee.
//! See https://learn.microsoft.com/windows/win32/fwp/object-management.
#![cfg(windows)]

#[allow(unsafe_code)]
mod native;
mod policy;
#[cfg(test)]
mod tests;

use ipnet::Ipv4Net;
use policy::Policy;
use std::net::Ipv4Addr;
use uuid::Uuid;

/// Add a private sublayer and its block rules in one transaction. Never
/// overwrite an existing session. Activation must precede route installation.
/// `ports` are the peer's WireGuard and Rosenpass UDP ports, in that order
/// and adjacent.
pub fn arm(
    session: Uuid,
    tunnel_luid: u64,
    endpoint: Ipv4Addr,
    ports: (u16, u16),
    routes: &[Ipv4Net],
) -> Result<(), String> {
    let policy = Policy::new(session, tunnel_luid, endpoint, ports, routes)?;
    native::update(|tx| tx.install(&policy))
}

/// Check the recorded policy and every filter in a consistent snapshot.
pub fn armed(
    session: Uuid,
    tunnel_luid: u64,
    endpoint: Ipv4Addr,
    ports: (u16, u16),
    routes: &[Ipv4Net],
) -> Result<bool, String> {
    let policy = Policy::new(session, tunnel_luid, endpoint, ports, routes)?;
    native::read(|tx| tx.installed(&policy))
}

/// Explicit disconnect only. The layer may already have vanished at reboot.
/// Failure retains the transaction's original state for a later retry.
pub fn disarm(session: Uuid) -> Result<(), String> {
    if session.is_nil() {
        return Err("Missing VPN session identifier".into());
    }
    native::update(|tx| tx.remove(session))
}
