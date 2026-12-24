//! Attachments of E2EE chats (`docs/re/e2ee.md` §5.4): the file is encrypted on this device
//! before it is uploaded, and its key travels inside the ratchet message.
//!
//! What Zalo PC does (modules `vPsb`, `8I6r` and `sg3c` of the renderer bundle; pinned by
//! `tests/group_media_vectors.json`, made by running that code in Node):
//! - **LINEAR** (photos, files, thumbnails, voice; the default): AES-256-GCM, a random 32-byte
//!   key and 12-byte IV, no associated data. The upload is the ciphertext **without** the tag;
//!   the 16-byte tag goes into the key. Key string = `base64(key ‖ iv ‖ tag)`.
//! - **`BLOCK_BY_BLOCK`** (video, only with the server flag `enable_video_version_2`): each full
//!   4096-byte block is AES-256-CTR from the **same** key and IV (the counter restarts every
//!   block); a last partial block stays **in the clear**. Key string = `base64(key ‖ iv16)`, and
//!   the URL also gets `&version=2`. zalor can read these (as PC does) but never makes them:
//!   reusing the keystream leaks the XOR of any two blocks and the tail is not encrypted.
//! - The key string is put in the file URL as `?e2esession=<key>` (appended to the URL the
//!   upload returned). In a message the value of `e2esession` (everything after `=` up to `#`)
//!   is replaced by its ratchet ciphertext for each device; the receiver decrypts it and puts
//!   the plaintext back ([`key_param`], [`with_key_param`]).
//! - Download: the URL is cut at `?e2esession` and fetched; the body is decrypted with the key.

use aes::Aes256;
use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use ctr::cipher::{KeyIvInit, StreamCipher};
use rand_core::{CryptoRng, RngCore};

use crate::{Error, Result, b64};

mod stream;
pub use stream::{decrypt_stream, encrypt_stream};

/// The URL parameter that carries the key (`E2EE_SESSION`).
pub const KEY_PARAM: &str = "e2esession";
/// Block size of the `BLOCK_BY_BLOCK` mode.
pub const BLOCK_SIZE: usize = 4096;

const KEY_LEN: usize = 32;
const GCM_IV_LEN: usize = 12;
const CTR_IV_LEN: usize = 16;
const TAG_LEN: usize = 16;

/// How a file is encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaMode {
    /// AES-256-GCM over the whole file (`linear`).
    Linear,
    /// AES-256-CTR per 4096-byte block, counter restarting (`block`, `version=2`).
    BlockByBlock,
}

/// A file key.
#[derive(Clone, PartialEq, Eq)]
pub struct MediaKey {
    pub mode: MediaMode,
    key: [u8; KEY_LEN],
    iv: Vec<u8>,
    tag: Option<[u8; TAG_LEN]>,
}

impl std::fmt::Debug for MediaKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MediaKey({:?}, ..)", self.mode)
    }
}

impl Drop for MediaKey {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.key);
    }
}

impl MediaKey {
    /// `base64(key ‖ iv ‖ tag)` (`generateBase64AesKey`): the `e2esession` value.
    pub fn to_base64(&self) -> String {
        let mut raw = self.key.to_vec();
        raw.extend_from_slice(&self.iv);
        if let Some(tag) = &self.tag {
            raw.extend_from_slice(tag);
        }
        let s = b64::encode(&raw);
        zeroize::Zeroize::zeroize(&mut raw);
        s
    }

    /// The parameter value as it goes in a URL and, encrypted, in a message: the key string,
    /// plus `&version=2` for `BLOCK_BY_BLOCK` (`createE2eeUrlFromAesKey`).
    pub fn param_value(&self) -> String {
        match self.mode {
            MediaMode::Linear => self.to_base64(),
            MediaMode::BlockByBlock => format!("{}&version=2", self.to_base64()),
        }
    }

    /// Reads a key string (`_getAesKeyFromBase64`).
    pub fn from_base64(mode: MediaMode, s: &str) -> Result<Self> {
        // A `+` that went through form decoding comes back as a space.
        let raw = b64::decode(&s.replace(' ', "+")).ok_or(Error::Malformed("media key"))?;
        let iv_len = match mode {
            MediaMode::Linear => GCM_IV_LEN,
            MediaMode::BlockByBlock => CTR_IV_LEN,
        };
        if raw.len() < KEY_LEN + iv_len {
            return Err(Error::Malformed("media key length"));
        }
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(&raw[..KEY_LEN]);
        let iv = raw[KEY_LEN..KEY_LEN + iv_len].to_vec();
        let tag = match mode {
            MediaMode::Linear => Some(
                raw[KEY_LEN + iv_len..]
                    .try_into()
                    .map_err(|_| Error::Malformed("media key tag"))?,
            ),
            MediaMode::BlockByBlock => None,
        };
        Ok(Self { mode, key, iv, tag })
    }

    /// The key and the bare URL of an E2EE file URL (`parseE2eeProtocol` + `parseKeyFromUrl`):
    /// `None` when the URL carries no key.
    pub fn from_url(url: &str) -> Option<Result<(Self, String)>> {
        let cut = url.find(&format!("?{KEY_PARAM}="))?;
        let value = key_param(url)?;
        let (key, mode) = match value.split_once("&version=") {
            Some((k, v)) if v.starts_with('2') => (k, MediaMode::BlockByBlock),
            Some((k, _)) => (k, MediaMode::Linear),
            None => (value, MediaMode::Linear),
        };
        Some(Self::from_base64(mode, key).map(|k| (k, url[..cut].to_owned())))
    }
}

/// Encrypts a file for upload (LINEAR, as PC does for photos and files): the ciphertext to
/// upload (same length as the file) and the key, with its tag.
pub fn encrypt<R: RngCore + CryptoRng>(rng: &mut R, plaintext: &[u8]) -> (Vec<u8>, MediaKey) {
    let mut key = [0u8; KEY_LEN];
    let mut iv = [0u8; GCM_IV_LEN];
    rng.fill_bytes(&mut key);
    rng.fill_bytes(&mut iv);
    let mut out = plaintext.to_vec();
    let cipher = Aes256Gcm::new((&key).into());
    let tag = cipher
        .encrypt_inout_detached(&Nonce::from(iv), b"", out.as_mut_slice().into())
        .expect("a file under 64 GB");
    let key = MediaKey {
        mode: MediaMode::Linear,
        key,
        iv: iv.to_vec(),
        tag: Some(tag.into()),
    };
    (out, key)
}

/// Decrypts a downloaded file. LINEAR checks the GCM tag ([`Error::BadMac`] when it fails).
pub fn decrypt(key: &MediaKey, ciphertext: &[u8]) -> Result<Vec<u8>> {
    let mut out = ciphertext.to_vec();
    match key.mode {
        MediaMode::Linear => {
            let tag = key.tag.ok_or(Error::Malformed("media key tag"))?;
            let iv: [u8; GCM_IV_LEN] = key
                .iv
                .as_slice()
                .try_into()
                .map_err(|_| Error::Malformed("media iv"))?;
            Aes256Gcm::new((&key.key).into())
                .decrypt_inout_detached(
                    &Nonce::from(iv),
                    b"",
                    out.as_mut_slice().into(),
                    &Tag::from(tag),
                )
                .map_err(|_| Error::BadMac)?;
        }
        MediaMode::BlockByBlock => {
            let iv: [u8; CTR_IV_LEN] = key
                .iv
                .as_slice()
                .try_into()
                .map_err(|_| Error::Malformed("media iv"))?;
            // Full blocks only, each from the start of the key stream; the tail is plain.
            for block in out.as_chunks_mut::<BLOCK_SIZE>().0 {
                ctr::Ctr128BE::<Aes256>::new((&key.key).into(), (&iv).into())
                    .apply_keystream(block);
            }
        }
    }
    Ok(out)
}

/// The value of `e2esession` in `url` (`getBase64Key`): everything after `e2esession=` up to
/// `#` or the end, so a `&version=2` that follows is part of it.
pub fn key_param(url: &str) -> Option<&str> {
    let start = url.find(&format!("{KEY_PARAM}="))? + KEY_PARAM.len() + 1;
    let rest = &url[start..];
    Some(rest.split('#').next().unwrap_or(rest))
}

/// `url` with the `e2esession` value replaced by `value` (`updateBase64Key`); unchanged when
/// it has none.
pub fn with_key_param(url: &str, value: &str) -> String {
    let Some(start) = url.find(&format!("{KEY_PARAM}=")) else {
        return url.to_owned();
    };
    let from = start + KEY_PARAM.len() + 1;
    let end = url[from..].find('#').map_or(url.len(), |i| from + i);
    format!("{}{value}{}", &url[..from], &url[end..])
}

/// The URL an upload returned, with the key appended (`createE2eeUrlFromAesKey` /
/// `stringifyUrl`: `url?e2esession=<key>`).
pub fn url_with_key(url: &str, key: &MediaKey) -> String {
    format!("{url}?{KEY_PARAM}={}", key.param_value())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn round_trip_and_tamper() {
        let (c, key) = encrypt(&mut OsRng, b"photo bytes");
        assert_eq!(c.len(), 11);
        assert_eq!(decrypt(&key, &c).unwrap(), b"photo bytes");
        let mut bad = c.clone();
        bad[0] ^= 1;
        assert_eq!(decrypt(&key, &bad).unwrap_err(), Error::BadMac);
        // Through a URL and back.
        let url = url_with_key("https://f.zdn.vn/a/b.jpg", &key);
        let (back, bare) = MediaKey::from_url(&url).unwrap().unwrap();
        assert_eq!(bare, "https://f.zdn.vn/a/b.jpg");
        assert_eq!(back, key);
        assert!(MediaKey::from_url("https://f.zdn.vn/a/b.jpg").is_none());
    }

    #[test]
    fn key_param_takes_everything_up_to_the_fragment() {
        let url = "https://x/y?e2esession=AB+/=&version=2#frag";
        assert_eq!(key_param(url), Some("AB+/=&version=2"));
        assert_eq!(
            with_key_param(url, "CIPHER"),
            "https://x/y?e2esession=CIPHER#frag"
        );
        assert_eq!(with_key_param("https://x/y", "C"), "https://x/y");
    }
}
