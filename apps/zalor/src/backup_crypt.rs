//! A password on zalor's own backup archive: AES-256-GCM with a key Argon2id derives from the
//! password. Layout: [`MAGIC`], a 16-byte salt, a 12-byte nonce, then the sealed archive. The
//! password is never stored, so a forgotten one cannot be recovered.

use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use argon2::Argon2;
use rand_core::{OsRng, RngCore};

const MAGIC: &[u8] = b"ZALORBK1";
const SALT: usize = 16;
const NONCE: usize = 12;
const TAG: usize = 16;

/// Whether `bytes` is a password-protected archive.
pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

fn cipher(password: &str, salt: &[u8]) -> Option<Aes256Gcm> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .ok()?;
    Some(Aes256Gcm::new((&key).into()))
}

/// Seals `archive` with `password`; `None` if the system cannot.
pub fn seal(archive: &[u8], password: &str) -> Option<Vec<u8>> {
    let mut salt = [0u8; SALT];
    let mut nonce = [0u8; NONCE];
    OsRng.try_fill_bytes(&mut salt).ok()?;
    OsRng.try_fill_bytes(&mut nonce).ok()?;
    let mut body = archive.to_vec();
    let tag = cipher(password, &salt)?
        .encrypt_inout_detached(&Nonce::from(nonce), MAGIC, body.as_mut_slice().into())
        .ok()?;
    Some([MAGIC, &salt, &nonce, &body, &tag].concat())
}

/// The archive inside `sealed`; `None` for a wrong password or a damaged file.
pub fn open(sealed: &[u8], password: &str) -> Option<Vec<u8>> {
    let rest = sealed.strip_prefix(MAGIC)?;
    let (salt, rest) = rest.split_at_checked(SALT)?;
    let (nonce, rest) = rest.split_at_checked(NONCE)?;
    let (body, tag) = rest.split_at_checked(rest.len().checked_sub(TAG)?)?;
    let mut body = body.to_vec();
    let nonce: [u8; NONCE] = nonce.try_into().ok()?;
    let tag: [u8; TAG] = tag.try_into().ok()?;
    cipher(password, salt)?
        .decrypt_inout_detached(
            &Nonce::from(nonce),
            MAGIC,
            body.as_mut_slice().into(),
            &Tag::from(tag),
        )
        .ok()?;
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_password_opens_an_untouched_archive() {
        let sealed = seal(b"the chats", "mật khẩu").unwrap();
        assert!(is_sealed(&sealed));
        assert!(!sealed.windows(9).any(|w| w == b"the chats"));
        assert_eq!(open(&sealed, "mật khẩu").unwrap(), b"the chats");
        assert!(open(&sealed, "wrong").is_none());
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(open(&bent, "mật khẩu").is_none());
        assert!(open(&sealed[..20], "mật khẩu").is_none());
    }
}
