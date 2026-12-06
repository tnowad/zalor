//! Shared AES-CBC / MD5 / base64 / percent-decoding helpers for [`crate::auth`]
//! and [`crate::session`].
//!
//! The recipe is the `CryptoJS` / `$znode.crypto` one used by both Zalo PC and
//! zca-js: AES-CBC with a 16-byte zero IV and PKCS#7 padding, the AES variant
//! picked from the key length. Everything here is pure.

use aes::{Aes128, Aes192, Aes256};
use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use md5::{Digest, Md5};

/// The zero IV that both the official client and zca-js use for every AES-CBC call.
const ZERO_IV: [u8; 16] = [0; 16];

/// Standard alphabet; padded output, padding optional on input (like `atob`
/// and Node's `Buffer.from(s, "base64")`).
pub(crate) const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_encode_padding(true)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// Errors from decrypting a base64 AES-CBC blob.
#[derive(Debug, thiserror::Error)]
pub enum CipherError {
    /// A `%` escape was malformed or did not decode to UTF-8 (`decodeURIComponent` would throw).
    #[error("invalid percent-encoding")]
    PercentEncoding,
    #[error("invalid base64: {0}")]
    Base64(#[from] base64::DecodeError),
    /// Ciphertext is empty, not a multiple of 16 bytes, or its PKCS#7 padding is wrong
    /// (usually: the wrong key).
    #[error("AES-CBC decryption failed (bad length or padding)")]
    Decrypt,
    #[error("decrypted plaintext is not UTF-8")]
    Utf8,
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// An AES key of one of the three standard sizes.
#[derive(Clone)]
pub(crate) enum CbcKey {
    K128([u8; 16]),
    K192([u8; 24]),
    K256([u8; 32]),
}

impl CbcKey {
    pub(crate) fn from_slice(key: &[u8]) -> Option<Self> {
        Some(match key.len() {
            16 => Self::K128(key.try_into().ok()?),
            24 => Self::K192(key.try_into().ok()?),
            32 => Self::K256(key.try_into().ok()?),
            _ => return None,
        })
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Self::K128(_) => 16,
            Self::K192(_) => 24,
            Self::K256(_) => 32,
        }
    }

    pub(crate) fn encrypt(&self, plaintext: &[u8]) -> Vec<u8> {
        let iv = (&ZERO_IV).into();
        match self {
            Self::K128(k) => {
                cbc::Encryptor::<Aes128>::new(k.into(), iv).encrypt_padded_vec::<Pkcs7>(plaintext)
            }
            Self::K192(k) => {
                cbc::Encryptor::<Aes192>::new(k.into(), iv).encrypt_padded_vec::<Pkcs7>(plaintext)
            }
            Self::K256(k) => {
                cbc::Encryptor::<Aes256>::new(k.into(), iv).encrypt_padded_vec::<Pkcs7>(plaintext)
            }
        }
    }

    pub(crate) fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CipherError> {
        let iv = (&ZERO_IV).into();
        if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
            return Err(CipherError::Decrypt);
        }
        match self {
            Self::K128(k) => {
                cbc::Decryptor::<Aes128>::new(k.into(), iv).decrypt_padded_vec::<Pkcs7>(ciphertext)
            }
            Self::K192(k) => {
                cbc::Decryptor::<Aes192>::new(k.into(), iv).decrypt_padded_vec::<Pkcs7>(ciphertext)
            }
            Self::K256(k) => {
                cbc::Decryptor::<Aes256>::new(k.into(), iv).decrypt_padded_vec::<Pkcs7>(ciphertext)
            }
        }
        .map_err(|_| CipherError::Decrypt)
    }

    /// `base64(AES-CBC(key, iv=0, PKCS7, utf8(text)))`.
    pub(crate) fn encrypt_b64(&self, text: &str) -> String {
        BASE64.encode(self.encrypt(text.as_bytes()))
    }

    /// Inverse of [`Self::encrypt_b64`], preceded by `decodeURIComponent` as in
    /// both the official `decodeAES` callers and zca-js `decodeAES`/`decryptResp`.
    pub(crate) fn decrypt_b64(&self, data: &str) -> Result<String, CipherError> {
        let unescaped = percent_decode(data)?;
        let raw = BASE64.decode(unescaped.trim())?;
        String::from_utf8(self.decrypt(&raw)?).map_err(|_| CipherError::Utf8)
    }
}

/// Lower-case hex MD5 of `data` (`CryptoJS` `MD5(s).toString()`).
pub(crate) fn md5_hex(data: &[u8]) -> String {
    hex_lower(&Md5::digest(data))
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(HEX[usize::from(b >> 4)]));
        s.push(char::from(HEX[usize::from(b & 0xf)]));
    }
    s
}

/// JavaScript `decodeURIComponent`: decodes every `%XX` escape and requires the
/// result to be UTF-8. Unlike form decoding, `+` is left alone (it is a base64
/// character here).
pub(crate) fn percent_decode(s: &str) -> Result<String, CipherError> {
    if !s.contains('%') {
        return Ok(s.to_owned());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = bytes.get(i + 1).and_then(|c| char::from(*c).to_digit(16));
            let lo = bytes.get(i + 2).and_then(|c| char::from(*c).to_digit(16));
            match (hi, lo) {
                // Both digits are < 16, so the combined value fits in a byte.
                (Some(hi), Some(lo)) => out.push((hi * 16 + lo) as u8),
                _ => return Err(CipherError::PercentEncoding),
            }
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| CipherError::PercentEncoding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_matches_decode_uri_component() {
        assert_eq!(percent_decode("a%2Bb+c%3D%3D").unwrap(), "a+b+c==");
        assert_eq!(percent_decode("%C3%A0").unwrap(), "à");
        assert!(percent_decode("%").is_err());
        assert!(percent_decode("%4").is_err());
        assert!(percent_decode("%zz").is_err());
        assert!(percent_decode("%C3").is_err()); // lone UTF-8 lead byte
    }

    #[test]
    fn md5_known_answer() {
        // RFC 1321 test suite.
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn key_sizes() {
        for n in [16, 24, 32] {
            let k = CbcKey::from_slice(&vec![7; n]).unwrap();
            assert_eq!(k.len(), n);
            let ct = k.encrypt_b64("hello");
            assert_eq!(k.decrypt_b64(&ct).unwrap(), "hello");
        }
        for n in [0, 15, 17, 31, 33, 64] {
            assert!(CbcKey::from_slice(&vec![7; n]).is_none());
        }
    }

    #[test]
    fn decrypt_rejects_garbage() {
        let k = CbcKey::from_slice(&[1; 16]).unwrap();
        assert!(matches!(k.decrypt(&[]), Err(CipherError::Decrypt)));
        assert!(matches!(k.decrypt(&[0; 15]), Err(CipherError::Decrypt)));
        assert!(k.decrypt_b64("!!!").is_err());
        assert!(k.decrypt_b64("").is_err());
    }
}
