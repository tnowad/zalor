//! Files of one account encrypted on this device (docs/history.md, "Encrypted at rest").
//!
//! Each account has a key of its own, 32 random bytes in the system's secret store
//! (`data:<uid>`; on a phone the Android Keystore stands in, [`crate::seal`]). A sealed file is a
//! header and records, each with a nonce of its own from the system's generator: no counter, so
//! a crash or a restored copy cannot bring a nonce back.
//!
//! ```text
//! "zalor-rest-1\n"  key id (8 bytes)
//! record*:          length (u32 LE)  nonce (12)  AES-256-GCM ciphertext and tag (length)
//! ```
//!
//! A record is bound to its file's name (`context`) and to where it starts, so records cannot be
//! moved within or between files. A record cut off at the end is an interrupted append.
//!
//! What has no key stays as before: plain files for the owner only. This module never deletes
//! or overwrites a file; a caller must leave what it cannot open ([`Opened::WrongKey`]) alone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use aes_gcm::aead::inout::InOutBuf;
use aes_gcm::{AeadInOut as _, Aes256Gcm, KeyInit as _, Nonce, Tag};
use base64::Engine as _;
use rand_core::{OsRng, RngCore as _};
use sha2::{Digest as _, Sha256};

use crate::session::SecretBackend;

const MAGIC: &[u8] = b"zalor-rest-1\n";
const ID: usize = 8;
/// The bytes before the first record.
pub const HEADER: usize = MAGIC.len() + ID;
const NONCE: usize = 12;
const TAG: usize = 16;

/// The secret store's name for the key of `uid`.
pub fn key_account(uid: &str) -> String {
    format!("data:{uid}")
}

/// The key of one account's files.
pub struct DataKey {
    cipher: Aes256Gcm,
    id: [u8; ID],
}

impl std::fmt::Debug for DataKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DataKey(..)")
    }
}

/// What a sealed file holds.
pub enum Opened {
    /// The records that opened, joined; `len` is where the last whole one ends, `damaged`
    /// whether one of them did not open.
    Records {
        bytes: Vec<u8>,
        len: u64,
        damaged: bool,
    },
    /// Sealed under another key: leave it as it is.
    WrongKey,
    /// Not a sealed file, or its header is cut off or wrong.
    NotSealed,
}

fn associated(context: &str, at: usize) -> Vec<u8> {
    let mut out = context.as_bytes().to_vec();
    out.push(0);
    out.extend_from_slice(&(at as u64).to_le_bytes());
    out
}

impl DataKey {
    pub fn new(key: [u8; 32]) -> Self {
        let mut id = [0; ID];
        let hash = Sha256::new()
            .chain_update(b"zalor at rest key id")
            .chain_update(key)
            .finalize();
        id.copy_from_slice(&hash[..ID]);
        Self {
            cipher: Aes256Gcm::new(&key.into()),
            id,
        }
    }

    /// The start of a new file.
    pub fn header(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&self.id);
        out
    }

    /// The record that stands at offset `at` of the file `context` and holds `plain`.
    pub fn record(&self, context: &str, at: usize, plain: &[u8]) -> std::io::Result<Vec<u8>> {
        let too_large = || std::io::Error::other("too large to seal");
        let len = u32::try_from(plain.len() + TAG).map_err(|_| too_large())?;
        let mut nonce = [0; NONCE];
        OsRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| std::io::Error::other("no random numbers"))?;
        let mut out = Vec::with_capacity(4 + NONCE + plain.len() + TAG);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(plain);
        let tag = self
            .cipher
            .encrypt_inout_detached(
                &Nonce::from(nonce),
                &associated(context, at),
                InOutBuf::from(&mut out[4 + NONCE..]),
            )
            .map_err(|_| too_large())?;
        out.extend_from_slice(&tag);
        Ok(out)
    }

    /// A whole file of one record.
    pub fn seal(&self, context: &str, plain: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut out = self.header();
        out.extend_from_slice(&self.record(context, HEADER, plain)?);
        Ok(out)
    }

    /// Reads the file `context`.
    pub fn open(&self, context: &str, file: &[u8]) -> Opened {
        let Some(id) = file.strip_prefix(MAGIC).and_then(|rest| rest.get(..ID)) else {
            return Opened::NotSealed;
        };
        if id != self.id {
            return Opened::WrongKey;
        }
        let mut bytes = Vec::with_capacity(file.len());
        let mut at = HEADER;
        let mut damaged = false;
        while let Some(head) = file.get(at..at + 4 + NONCE) {
            let (len, nonce) = head.split_at(4);
            let len = u32::from_le_bytes(len.try_into().unwrap_or_default()) as usize;
            let start = at + 4 + NONCE;
            let Some(sealed) = start
                .checked_add(len)
                .filter(|_| len >= TAG)
                .and_then(|end| file.get(start..end))
            else {
                break;
            };
            let (text, tag) = sealed.split_at(len - TAG);
            let before = bytes.len();
            bytes.extend_from_slice(text);
            let opened = <[u8; NONCE]>::try_from(nonce)
                .ok()
                .zip(<[u8; TAG]>::try_from(tag).ok())
                .is_some_and(|(nonce, tag)| {
                    self.cipher
                        .decrypt_inout_detached(
                            &Nonce::from(nonce),
                            &associated(context, at),
                            InOutBuf::from(&mut bytes[before..]),
                            &Tag::from(tag),
                        )
                        .is_ok()
                });
            if !opened {
                bytes.truncate(before);
                damaged = true;
            }
            at = start + len;
        }
        Opened::Records {
            bytes,
            len: at as u64,
            damaged,
        }
    }
}

/// Why an account's files stay plain for now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoKey {
    /// Nothing of the account is sealed and sealing is not turned on ([`account::open`]): the
    /// secret store is not asked.
    Off,
    /// There is no secret store, or it refuses to keep a key.
    NoStore,
    /// Files are sealed already and their key cannot be had now: the store is locked or does
    /// not answer, or the entry is gone. They are left as they are.
    Locked,
}

/// The key of `uid` from `store`: the one kept there, or, while nothing is sealed yet, a new one.
pub fn fetch(store: &dyn SecretBackend, uid: &str, sealed: bool) -> Result<DataKey, NoKey> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let account = key_account(uid);
    let parse = |text: String| {
        let bytes = b64.decode(text.trim()).ok()?;
        Some(DataKey::new(bytes.try_into().ok()?))
    };
    let none = if sealed {
        NoKey::Locked
    } else {
        NoKey::NoStore
    };
    match store.get(&account) {
        // Something else under the name: not written over.
        Ok(Some(text)) => parse(text).ok_or(none),
        Ok(None) if sealed => Err(NoKey::Locked),
        Ok(None) => {
            let mut key = [0; 32];
            OsRng.try_fill_bytes(&mut key).map_err(|_| NoKey::NoStore)?;
            let text = b64.encode(key);
            // Used only once the store gives it back: a key that is not kept seals for good.
            let kept = store.set(&account, &text).is_ok()
                && matches!(store.get(&account), Ok(Some(back)) if back == text);
            kept.then(|| DataKey::new(key)).ok_or(NoKey::NoStore)
        }
        Err(_) => Err(none),
    }
}

type Keys = HashMap<(PathBuf, String), Arc<DataKey>>;

static KEYS: LazyLock<RwLock<Keys>> = LazyLock::new(RwLock::default);

/// From now on the files of `uid` under the data folder `root` are written sealed with `key`;
/// `None` ends that.
pub fn set_key(root: &Path, uid: &str, key: Option<DataKey>) {
    let mut keys = KEYS.write().unwrap_or_else(PoisonError::into_inner);
    let name = (root.to_owned(), uid.to_owned());
    match key {
        Some(key) => keys.insert(name, Arc::new(key)),
        None => keys.remove(&name),
    };
}

/// The key set for `uid` under `root`.
pub fn key(root: &Path, uid: &str) -> Option<Arc<DataKey>> {
    KEYS.read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(root.to_owned(), uid.to_owned()))
        .cloned()
}

/// What a whole-file blob of an account holds ([`open_blob`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Blob {
    /// The words; `sealed` when the file was encrypted.
    Bytes { bytes: Vec<u8>, sealed: bool },
    /// Sealed, and its key is not at hand: do not write over the file or remove it.
    Locked,
    /// Sealed under the account's key and not readable: keep it aside rather than lose it.
    Damaged,
}

/// How long the file [`seal_blob`] makes of `plain` bytes is.
pub fn sealed_len(plain: u64) -> u64 {
    plain + (HEADER + 4 + NONCE + TAG) as u64
}

/// Whether a file's bytes are sealed.
pub fn is_sealed(file: &[u8]) -> bool {
    file.starts_with(MAGIC)
}

/// What to write as a whole file of `uid` under `root`: sealed when the account has a key, else
/// `plain` as it is. `context` names the file (the same string opens it).
pub fn seal_blob(root: &Path, uid: &str, context: &str, plain: &[u8]) -> std::io::Result<Vec<u8>> {
    match key(root, uid) {
        Some(key) => key.seal(context, plain),
        None => Ok(plain.to_vec()),
    }
}

/// Reads what [`seal_blob`] wrote, or a plain file from before there was a key.
pub fn open_blob(root: &Path, uid: &str, context: &str, file: Vec<u8>) -> Blob {
    if !file.starts_with(MAGIC) {
        return Blob::Bytes {
            bytes: file,
            sealed: false,
        };
    }
    match key(root, uid).map(|key| key.open(context, &file)) {
        Some(Opened::Records {
            bytes,
            damaged,
            len,
        }) => {
            // A whole file is written at once: one cut short is damaged.
            if damaged || len != file.len() as u64 {
                Blob::Damaged
            } else {
                Blob::Bytes {
                    bytes,
                    sealed: true,
                }
            }
        }
        Some(Opened::NotSealed) => Blob::Damaged,
        Some(Opened::WrongKey) | None => Blob::Locked,
    }
}

pub mod account;
pub mod kept;
#[cfg(test)]
mod tests;
