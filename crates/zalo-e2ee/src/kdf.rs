//! Key derivation.
//!
//! libsignal-javascript's `HKDF(ikm, salt, info)` is RFC 5869 HKDF-SHA256 with
//! three 32-byte output blocks (`T(1) || T(2) || T(3)`); the salt is always 32
//! bytes. Zalo renamed the info strings; the rest is unchanged
//! (`docs/re/e2ee.md` §4).

use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroize;

/// X3DH: `HKDF(master, 0^32, "ZaloText")`, first block = root key.
pub const INFO_TEXT: &[u8] = b"ZaloText";
/// Ratchet step: `HKDF(dh, root_key, "ZaloRatchet")` = new root key, chain key.
pub const INFO_RATCHET: &[u8] = b"ZaloRatchet";
/// Per message: `HKDF(message_key, 0^32, "ZaloMessageKeys")` = AES key, MAC key, IV.
pub const INFO_MESSAGE_KEYS: &[u8] = b"ZaloMessageKeys";
/// Sender keys: `HKDF(seed, 0^32, "ZaloGroup")`, 48 bytes = IV, AES key.
pub const INFO_GROUP: &[u8] = b"ZaloGroup";

type HmacSha256 = Hmac<Sha256>;

/// HMAC-SHA256.
pub fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().into()
}

/// HKDF-SHA256 to three 32-byte blocks.
pub fn derive_secrets(ikm: &[u8], salt: &[u8; 32], info: &[u8]) -> [[u8; 32]; 3] {
    let mut okm = [0u8; 96];
    Hkdf::<Sha256>::new(Some(salt), ikm)
        .expand(info, &mut okm)
        .expect("96 bytes is a valid HKDF-SHA256 output length");
    let mut out = [[0u8; 32]; 3];
    for (i, block) in out.iter_mut().enumerate() {
        block.copy_from_slice(&okm[i * 32..(i + 1) * 32]);
    }
    okm.zeroize();
    out
}

/// The keys of one message.
pub struct MessageKeys {
    pub cipher_key: [u8; 32],
    pub mac_key: [u8; 32],
    pub iv: [u8; 16],
}

impl Drop for MessageKeys {
    fn drop(&mut self) {
        self.cipher_key.zeroize();
        self.mac_key.zeroize();
        self.iv.zeroize();
    }
}

impl MessageKeys {
    /// `HKDF(seed, 0^32, "ZaloMessageKeys")`: AES key, MAC key, and the IV from the
    /// first 16 bytes of the third block.
    pub fn derive(seed: &[u8; 32]) -> Self {
        let [cipher_key, mac_key, third] = derive_secrets(seed, &[0; 32], INFO_MESSAGE_KEYS);
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&third[..16]);
        Self {
            cipher_key,
            mac_key,
            iv,
        }
    }
}

/// One chain step: `(message key seed, next chain key)` =
/// `(HMAC(ck, 0x01), HMAC(ck, 0x02))`.
pub fn chain_step(chain_key: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    (
        hmac_sha256(chain_key, &[&[1]]),
        hmac_sha256(chain_key, &[&[2]]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 5869 test case 1, which is libsignal's HKDF with the iteration
    /// counter starting at 1 (checked here so the info strings are the only
    /// difference that remains).
    #[test]
    fn hkdf_is_rfc5869() {
        let ikm = [0x0b; 22];
        let salt: Vec<u8> = (0u8..=0x0c).collect();
        let info: Vec<u8> = (0xf0u8..=0xf9).collect();
        let hk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
        let mut okm = [0u8; 42];
        hk.expand(&info, &mut okm).unwrap();
        assert_eq!(okm[..8], [0x3c, 0xb2, 0x5f, 0x25, 0xfa, 0xac, 0xd5, 0x7a]);
    }

    #[test]
    fn chain_step_matches_hmac() {
        let ck = [7u8; 32];
        let (mk, next) = chain_step(&ck);
        assert_eq!(mk, hmac_sha256(&ck, &[&[1]]));
        assert_eq!(next, hmac_sha256(&ck, &[&[2]]));
        assert_ne!(mk, next);
    }
}
