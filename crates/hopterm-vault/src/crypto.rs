use super::{Error, Key};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::AeadInOut};
use zeroize::Zeroizing;

const NONCE: usize = 24;
const TAG: usize = 16;
pub(super) const OVERHEAD: usize = NONCE + TAG;

pub(super) fn random(bytes: &mut [u8]) -> Result<(), Error> {
    getrandom::fill(bytes).map_err(|_| Error::CryptoUnavailable)
}

/// RFC 9106, second recommended profile. No work factors come from disk.
pub(super) fn derive(passphrase: &str, salt: &[u8]) -> Result<Key, Error> {
    if passphrase.len() > 1024
        || passphrase.chars().count() < super::MIN_PASSPHRASE
        || passphrase.trim().is_empty()
    {
        return Err(Error::InvalidPassphrase);
    }
    let params = Params::new(65_536, 3, 4, Some(32)).map_err(|_| Error::CryptoUnavailable)?;
    let mut blocks = Zeroizing::new(Vec::new());
    blocks
        .try_reserve_exact(params.block_count())
        .map_err(|_| Error::CryptoUnavailable)?;
    blocks.resize(params.block_count(), Block::default());
    let mut key = Zeroizing::new(vec![0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            passphrase.as_bytes(),
            salt,
            &mut key,
            blocks.as_mut_slice(),
        )
        .map_err(|_| Error::CryptoUnavailable)?;
    Ok(key)
}

fn cipher(key: &[u8]) -> Result<XChaCha20Poly1305, Error> {
    XChaCha20Poly1305::new_from_slice(key).map_err(|_| Error::CryptoUnavailable)
}

/// Append nonce, ciphertext and tag. Only ciphertext enters the output buffer.
pub(super) fn seal(
    key: &[u8],
    aad: &[u8],
    plaintext: &mut [u8],
    out: &mut Vec<u8>,
) -> Result<(), Error> {
    let mut nonce = [0; NONCE];
    random(&mut nonce)?;
    let tag = cipher(key)?
        .encrypt_inout_detached((&nonce).into(), aad, plaintext.into())
        .map_err(|_| Error::CryptoUnavailable)?;
    out.extend_from_slice(&nonce);
    out.extend_from_slice(plaintext);
    out.extend_from_slice(&tag);
    Ok(())
}

pub(super) fn open(key: &[u8], aad: &[u8], bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let (nonce, body) = bytes
        .split_first_chunk::<NONCE>()
        .ok_or(Error::InvalidFormat)?;
    let (ciphertext, tag) = body.split_last_chunk::<TAG>().ok_or(Error::InvalidFormat)?;
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    cipher(key)?
        .decrypt_inout_detached(
            nonce.into(),
            aad,
            plaintext.as_mut_slice().into(),
            tag.into(),
        )
        .map_err(|_| Error::Authentication)?;
    Ok(plaintext)
}
