//! The identity key sent as `ik`, and the `syncId`s that still need a dispose.
//!
//! The official client makes one `ik` per app run and keeps it in memory
//! (`IdentityKeyManager`, `docs/re/sync-v2-flow.md` §1.2). ctdozlite keeps one per account and
//! reports that a new key on every sync made the phone app crash when the sync notification was
//! tapped. zalor keeps one per account, in a 0600 file next to the session, so every run (and
//! every launch) presents the same identity to the phone. Whether that also lets the phone skip
//! its confirmation prompt is not known; the prompt is per request in the bundle.
//!
//! The same file lists the `syncId`s of requests that were sent but not yet disposed (cmd 591),
//! like the official `sync-session-<uid>` entry; the next run disposes them with reason 3
//! (`OutDated`).

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey};

use crate::error::{Error, Result};
use crate::seal::{peek_private, read_private, write_secret};
use crate::session::data_dir;

/// File name inside the data directory.
pub const IDENTITY_FILE: &str = "sync2.json";
const FILE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityFile {
    version: u32,
    uid: String,
    /// Standard base64 of the 32-byte Curve25519 private key.
    identity_key: String,
    #[serde(default)]
    pending: Vec<String>,
}

/// The account's sync identity key pair and its pending sessions. Saved on every change when it
/// has a path ([`Self::load_or_create`]); in memory only otherwise ([`Self::ephemeral`]).
pub struct SyncIdentity {
    uid: String,
    key: KeyPair,
    pending: Vec<String>,
    path: Option<PathBuf>,
}

impl std::fmt::Debug for SyncIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncIdentity")
            .field("uid", &self.uid)
            .field("pending", &self.pending.len())
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl SyncIdentity {
    /// A new key kept in memory only.
    pub fn ephemeral(uid: &str) -> Self {
        Self {
            uid: uid.to_owned(),
            key: KeyPair::generate(&mut OsRng),
            pending: Vec::new(),
            path: None,
        }
    }

    /// `<data_dir>/sync2.json`.
    pub fn default_path() -> Result<PathBuf> {
        Ok(data_dir()?.join(IDENTITY_FILE))
    }

    /// Loads the key of account `uid` from `path`, or makes and saves a new one when the file is
    /// missing, unreadable or for another account (the pending list of another account is
    /// dropped: its sessions cannot be disposed with this login anyway).
    pub fn load_or_create(path: impl Into<PathBuf>, uid: &str) -> Result<Self> {
        let path = path.into();
        // A key store that does not answer is an error: the file must not be written over.
        let bytes = match read_private(&path) {
            Ok(bytes) => bytes,
            Err(e) if path.exists() => return Err(e),
            Err(_) => None,
        };
        let loaded = bytes
            .and_then(|b| serde_json::from_slice::<IdentityFile>(&b).ok())
            .filter(|f| f.version == FILE_VERSION && f.uid == uid)
            .and_then(|f| {
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(&f.identity_key)
                    .ok()?;
                let private = PrivateKey::from_bytes(&raw).ok()?;
                Some((KeyPair::from_private(private), f.pending))
            });
        let (key, pending, fresh) = match loaded {
            Some((key, pending)) => (key, pending, false),
            None => (KeyPair::generate(&mut OsRng), Vec::new(), true),
        };
        let me = Self {
            uid: uid.to_owned(),
            key,
            pending,
            path: Some(path),
        };
        if fresh {
            log::debug!("sync2: new identity key for this account");
            me.save()?;
        }
        Ok(me)
    }

    /// [`Self::load_or_create`] at [`Self::default_path`].
    pub fn at_default_path(uid: &str) -> Result<Self> {
        Self::load_or_create(Self::default_path()?, uid)
    }

    /// The account the key at `path` belongs to; `None` when the file does not say.
    pub fn owner(path: &Path) -> Option<String> {
        let bytes = peek_private(path)?;
        Some(serde_json::from_slice::<IdentityFile>(&bytes).ok()?.uid)
    }

    /// Deletes the file at `path` (logout). A missing file is fine.
    pub fn remove(path: &Path) -> Result<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn uid(&self) -> &str {
        &self.uid
    }

    pub fn key_pair(&self) -> &KeyPair {
        &self.key
    }

    pub fn public_key(&self) -> &PublicKey {
        &self.key.public
    }

    /// `syncId`s sent but not disposed yet.
    pub fn pending(&self) -> &[String] {
        &self.pending
    }

    pub(crate) fn add_pending(&mut self, sync_id: &str) {
        if !self.pending.iter().any(|p| p == sync_id) {
            self.pending.push(sync_id.to_owned());
            self.save_logged();
        }
    }

    pub(crate) fn remove_pending(&mut self, sync_id: &str) {
        let before = self.pending.len();
        self.pending.retain(|p| p != sync_id);
        if self.pending.len() != before {
            self.save_logged();
        }
    }

    fn save_logged(&self) {
        if let Err(e) = self.save() {
            log::warn!("sync2: cannot save the sync identity file: {e}");
        }
    }

    fn save(&self) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = IdentityFile {
            version: FILE_VERSION,
            uid: self.uid.clone(),
            identity_key: base64::engine::general_purpose::STANDARD
                .encode(self.key.private.to_bytes()),
            pending: self.pending.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(Error::from)?;
        write_secret(path, &bytes)
    }
}
