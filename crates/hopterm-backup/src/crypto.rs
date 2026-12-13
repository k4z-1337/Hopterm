use super::{MAX_PLAINTEXT, Result};
use base64ct::{Base64UrlUnpadded, Encoding};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::AeadInOut};
use ctutils::CtEq;
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

pub const RECOVERY: &str = "htr1_";
pub const TOKEN: &str = "hts1_";
const MAGIC: &[u8; 8] = b"HOPBAK01";
const HEADER: usize = 8 + 8 + 24; // format, big-endian revision, random nonce
const TAG: usize = 16;
pub const MAX_BYTES: usize = HEADER + MAX_PLAINTEXT + TAG;
pub const MIN_BYTES: usize = HEADER + 1 + TAG;
const BAD_FORMAT: &str = "Invalid or unsupported HopTerm snapshot.";
const BAD_RANDOM: &str = "System randomness unavailable.";

fn checksum(prefix: &str, secret: &[u8]) -> [u8; 4] {
    let hash = Sha256::new()
        .chain_update(prefix)
        .chain_update(secret)
        .finalize();
    [hash[0], hash[1], hash[2], hash[3]]
}

pub fn generate(prefix: &str) -> Result<String> {
    let mut bytes = Zeroizing::new([0; 36]);
    getrandom::fill(&mut bytes[..32]).map_err(|_| BAD_RANDOM)?;
    let check = checksum(prefix, &bytes[..32]);
    bytes[32..].copy_from_slice(&check);
    let mut encoded = Zeroizing::new([0; 48]);
    let mut code = String::with_capacity(prefix.len() + encoded.len());
    code.push_str(prefix);
    code.push_str(
        Base64UrlUnpadded::encode(&bytes[..], &mut encoded[..])
            .map_err(|_| "Cannot encode the key.")?,
    );
    Ok(code)
}

pub fn decode(code: &str, prefix: &str) -> Result<Zeroizing<[u8; 32]>> {
    let invalid = if prefix == RECOVERY {
        "Check the recovery code."
    } else {
        "Check the server token."
    };
    let encoded = code
        .trim()
        .strip_prefix(prefix)
        .filter(|s| s.len() == 48)
        .ok_or(invalid)?;
    let mut bytes = Zeroizing::new([0; 36]);
    Base64UrlUnpadded::decode(encoded, &mut bytes[..]).map_err(|_| invalid)?;
    if !bool::from(
        checksum(prefix, &bytes[..32])
            .as_slice()
            .ct_eq(&bytes[32..]),
    ) {
        return Err(invalid);
    }
    let mut key = Zeroizing::new([0; 32]);
    key.copy_from_slice(&bytes[..32]);
    Ok(key)
}

pub fn check_size(data: &[u8]) -> Result<()> {
    if !(1..=MAX_PLAINTEXT).contains(&data.len()) {
        return Err("Snapshot must contain 1 byte through 4 MiB.");
    }
    Ok(())
}

fn cipher(code: &str) -> Result<XChaCha20Poly1305> {
    let key = decode(code, RECOVERY)?;
    XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| "Invalid encryption key.")
}

pub fn seal(code: &str, revision: u64, data: &[u8]) -> Result<Vec<u8>> {
    check_size(data)?;
    encrypt(MAGIC, revision, data, |_| cipher(code))
}
fn encrypt(
    magic: &[u8; 8],
    revision: u64,
    data: &[u8],
    key: impl FnOnce(&[u8; 24]) -> Result<XChaCha20Poly1305>,
) -> Result<Vec<u8>> {
    let mut nonce = [0; 24];
    getrandom::fill(&mut nonce).map_err(|_| BAD_RANDOM)?;
    let cipher = key(&nonce)?;
    let mut out = Vec::with_capacity(HEADER + data.len() + TAG);
    out.extend_from_slice(magic);
    out.extend_from_slice(&revision.to_be_bytes());
    out.extend_from_slice(&nonce);
    let mut body = Zeroizing::new(data.to_vec());
    let tag = cipher
        .encrypt_inout_detached((&nonce).into(), &out, body.as_mut_slice().into())
        .map_err(|_| "Unable to encrypt the snapshot.")?;
    out.extend_from_slice(&body);
    out.extend_from_slice(&tag);
    Ok(out)
}

/// Server-side structural validation only. Authentication requires the client key.
pub fn revision(bytes: &[u8]) -> Result<u64> {
    if !(MIN_BYTES..=MAX_BYTES).contains(&bytes.len()) || !bytes.starts_with(MAGIC) {
        return Err(BAD_FORMAT);
    }
    Ok(u64::from_be_bytes(
        bytes[8..16].try_into().map_err(|_| BAD_FORMAT)?,
    ))
}

pub fn open(code: &str, expected: Option<u64>, bytes: &[u8]) -> Result<Vec<u8>> {
    let actual = revision(bytes)?;
    if expected.is_some_and(|n| n != actual) {
        return Err("The server returned a different revision.");
    }
    decrypt(bytes, |_| cipher(code))
}
fn decrypt(
    bytes: &[u8],
    key: impl FnOnce(&[u8; 24]) -> Result<XChaCha20Poly1305>,
) -> Result<Vec<u8>> {
    let (aad, sealed) = bytes.split_at(HEADER);
    let (_, nonce) = aad.split_last_chunk::<24>().ok_or(BAD_FORMAT)?;
    let (body, tag) = sealed.split_last_chunk::<TAG>().ok_or(BAD_FORMAT)?;
    let cipher = key(nonce)?;
    let mut data = body.to_vec();
    if cipher
        .decrypt_inout_detached(nonce.into(), aad, data.as_mut_slice().into(), tag.into())
        .is_err()
    {
        data.zeroize();
        return Err("Wrong recovery code or damaged backup.");
    }
    Ok(data)
}

// Check this before provisioning a new database. Otherwise an empty history
// skips key derivation and accepts a password the first write cannot use.
#[cfg(feature = "direct")]
pub fn validate_sync_password(secret: &str) -> Result<()> {
    if secret.trim().is_empty() || secret.len() > 1024 {
        return Err("Enter a nonblank sync password of up to 1,024 UTF-8 bytes.");
    }
    Ok(())
}

// A different envelope separates direct sync from bearer-token service history.
// The random 192-bit nonce also provides a fresh salt on every write. Cost and
// key size are fixed locally, regardless of data served by the database.
#[cfg(feature = "direct")]
mod sync {
    use super::*;
    use argon2::{Algorithm, Argon2, Block, Params, Version};
    const SYNC: &[u8; 8] = b"HOPSYNC1";
    const KDF: &str = "Cannot derive the database encryption key.";
    fn key(secret: &str, nonce: &[u8; 24]) -> Result<XChaCha20Poly1305> {
        validate_sync_password(secret)?;
        let p = Params::new(65_536, 3, 4, Some(32)).map_err(|_| KDF)?;
        let mut mem = Zeroizing::new(Vec::new());
        mem.try_reserve_exact(p.block_count()).map_err(|_| KDF)?;
        mem.resize(p.block_count(), Block::default());
        let mut key = Zeroizing::new([0u8; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, p)
            .hash_password_into_with_memory(
                secret.as_bytes(),
                nonce,
                &mut key[..],
                mem.as_mut_slice(),
            )
            .map_err(|_| KDF)?;
        XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| KDF)
    }
    pub(crate) fn seal_sync(pass: &str, rev: u64, data: &[u8]) -> Result<Vec<u8>> {
        check_size(data)?;
        encrypt(SYNC, rev, data, |n| key(pass, n))
    }
    pub(crate) fn open_sync(pass: &str, rev: u64, data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if !(MIN_BYTES..=MAX_BYTES).contains(&data.len())
            || !data.starts_with(SYNC)
            || data[8..16] != rev.to_be_bytes()
        {
            return Err(
                "This database does not contain a compatible sync history. Check its name.",
            );
        }
        decrypt(data,|n|key(pass,n)).map(Zeroizing::new)
          .map_err(|_|"Cannot decrypt sync data. Check the original encryption password and the database.")
    }
}
#[cfg(feature = "direct")]
pub(crate) use sync::{open_sync, seal_sync};
