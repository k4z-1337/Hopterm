use super::{Error, Key, crypto};
use std::net::IpAddr;
use zeroize::Zeroizing;

// Version 1 fixes all algorithms and costs. A new profile needs a new version.
const MAGIC: &[u8; 4] = b"HTV\x01";
pub(super) const RECORD: &[u8; 4] = b"HTP\x01";
const PREFIX: usize = 4 + 16 + 16; // version, vault ID, salt
const HEADER_LEN: usize = PREFIX + crypto::OVERHEAD + 32;

pub(super) struct Header(pub(super) [u8; HEADER_LEN]);

impl Header {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if !bytes.starts_with(MAGIC) {
            return Err(Error::InvalidFormat);
        }
        Ok(Self(bytes.try_into().map_err(|_| Error::InvalidFormat)?))
    }

    pub(super) fn id(&self) -> &[u8] {
        &self.0[4..20]
    }

    pub(super) fn wrap(id: &[u8], key: &[u8], password: &str) -> Result<Self, Error> {
        let mut salt = [0; 16];
        crypto::random(&mut salt)?;
        let wrapping = crypto::derive(password, &salt)?;
        let mut envelope = Vec::with_capacity(HEADER_LEN);
        envelope.extend_from_slice(MAGIC);
        envelope.extend_from_slice(id);
        envelope.extend_from_slice(&salt);
        let aad = envelope.clone();
        let mut copy = Zeroizing::new(key.to_vec());
        crypto::seal(&wrapping, &aad, &mut copy, &mut envelope)?;
        Self::parse(&envelope)
    }

    pub(super) fn unwrap_key(&self, password: &str) -> Result<Key, Error> {
        let wrapping = crypto::derive(password, &self.0[20..PREFIX])?;
        crypto::open(&wrapping, &self.0[..PREFIX], &self.0[PREFIX..])
    }
}

/// Supply these values from the requested profile and verified SSH connection.
/// Never trust a destination or key fingerprint supplied by the sealed record.
#[derive(Copy, Clone)]
pub struct Binding<'a> {
    pub record_id: [u8; 16],
    pub host_key_sha256: [u8; 32],
    /// Lowercase ASCII DNS name (IDNA A-labels), or canonical IP literal.
    pub host: &'a str,
    pub port: u16,
    pub username: &'a str,
}

impl Binding<'_> {
    pub(super) fn aad(&self, vault_id: &[u8]) -> Result<Vec<u8>, Error> {
        if self.port == 0
            || !canonical(self.host)
            || self.username.is_empty()
            || self.username.len() > 255
            || self.username.chars().any(char::is_control)
        {
            return Err(Error::InvalidBinding);
        }
        let mut aad = RECORD.to_vec();
        aad.extend_from_slice(b"ssh-login-password");
        aad.extend_from_slice(vault_id);
        aad.extend_from_slice(&self.record_id);
        aad.extend_from_slice(&self.host_key_sha256);
        aad.extend_from_slice(&self.port.to_be_bytes());
        for field in [self.host, self.username] {
            aad.push(u8::try_from(field.len()).map_err(|_| Error::InvalidBinding)?);
            aad.extend_from_slice(field.as_bytes());
        }
        Ok(aad)
    }
}

fn canonical(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.to_string() == host;
    }
    host.bytes().any(|b| b.is_ascii_lowercase())
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
