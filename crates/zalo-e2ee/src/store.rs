//! What one device keeps (`docs/re/e2ee.md` §10): its identity and prekeys,
//! a session record per peer device, sender keys, the E2EE thread and group
//! lists and its own other devices. Saved as JSON in a file only the user can
//! read (0600, written to a temporary file and renamed), sealed with
//! AES-256-GCM under a 32-byte wrapping key when the caller has one (zalor
//! keeps it in the OS keyring): `{"sealed":1,"nonce":<b64>,"data":<b64>}`.

use std::collections::BTreeMap;
use std::path::Path;

use aes_gcm::aead::{AeadInOut, KeyInit};
use rand_core::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::group::{GroupInfo, SenderKeyRecord};
use crate::identity::{LocalIdentity, PreKeyBundle};
use crate::session::{MAX_MESSAGE_KEYS, SessionRecord, SessionState};
use crate::trust::Trust;
use crate::wire::{Envelope, TYPE_PREKEY, TYPE_WHISPER};
use crate::{Error, Result};

/// A peer device: libsignal's `SignalProtocolAddress(name = "<uid>_<device>",
/// deviceId = device)`, whose string form `"<uid>_<device>.<device>"` names the
/// session in Zalo's store.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Address {
    pub uid: String,
    pub device: u32,
}

impl Address {
    pub fn new(uid: impl Into<String>, device: u32) -> Self {
        Self {
            uid: uid.into(),
            device,
        }
    }

    /// `"<uid>_<device>.<device>"`.
    pub fn key(&self) -> String {
        format!("{}_{}.{}", self.uid, self.device, self.device)
    }
}

/// An encrypted message for one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Encrypted {
    /// `base64(type || body)`: the `message` of the send params.
    pub envelope: String,
    /// The envelope type (1 or 3).
    pub kind: u8,
    /// The peer's registration id for `e2eeExt.iid`.
    pub remote_registration_id: u32,
}

/// One E2EE peer as the 563 list reports it: its devices and their
/// registration ids (`iid`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub devices: BTreeMap<u32, u32>,
}

/// Everything persisted.
#[derive(Default, Serialize, Deserialize)]
pub struct E2eeStore {
    /// This device's identity, once generated.
    pub local: Option<LocalIdentity>,
    /// Sessions by [`Address::key`].
    #[serde(default)]
    sessions: BTreeMap<String, SessionRecord>,
    /// E2EE peers by uid (563 `threads`/`uids`).
    #[serde(default)]
    pub peers: BTreeMap<String, Peer>,
    /// Our account's other E2EE devices (the phone: 0; Web: 1).
    #[serde(default)]
    pub my_devices: Vec<u32>,
    /// `max_message_keys` from the server config, if raised.
    #[serde(default)]
    pub max_message_keys: Option<u32>,
    /// Group sender keys by [`crate::group::sender_key_name`] (ours and the members').
    #[serde(default)]
    pub(crate) sender_keys: BTreeMap<String, SenderKeyRecord>,
    /// E2EE groups by raw group id.
    #[serde(default)]
    pub(crate) groups: BTreeMap<String, GroupInfo>,
    /// Remembered identity keys and unread notices.
    #[serde(default = "Trust::before")]
    pub trust: Trust,
    /// Setting this computer up: what has to survive a restart.
    #[serde(default)]
    pub setup: SetupRecord,
    /// Plaintexts by [`crate::journal::envelope_id`], with their order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) journal: BTreeMap<String, (u64, String)>,
}

/// How far registering this device has come.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct SetupRecord {
    /// Keys sent to the server whose answer has not been seen: the server may or may not
    /// have them.
    #[serde(default)]
    pub pending: Option<LocalIdentity>,
    /// When keys were sent (ms), for the limit on repeated registration.
    #[serde(default)]
    pub attempts: Vec<i64>,
    /// When the server took this device's keys (ms); 0 when not known.
    #[serde(default)]
    pub registered_at: i64,
    /// Registered, and the account's phone has not answered yet.
    #[serde(default)]
    pub awaiting_phone: bool,
    /// The keys were taken and the phone has not been told (541/543) yet: zalor asks it
    /// once by itself at the next connection.
    #[serde(default)]
    pub ask_owed: bool,
    /// Another device registered keys in this device's slot since.
    #[serde(default)]
    pub replaced: bool,
}

impl std::fmt::Debug for E2eeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("E2eeStore")
            .field(
                "registered",
                &self.local.as_ref().is_some_and(|l| l.registered),
            )
            .field("sessions", &self.sessions.len())
            .field("peers", &self.peers.len())
            .finish_non_exhaustive()
    }
}

impl E2eeStore {
    /// A store for a device with this identity and no sessions yet.
    pub fn with_identity(local: LocalIdentity) -> Self {
        Self {
            local: Some(local),
            ..Self::default()
        }
    }

    /// New keys for this computer: every session and sender key is void, the chats that are
    /// encrypted and what is remembered about other people's keys stay.
    pub fn reset_identity(&mut self, local: LocalIdentity) {
        let old = std::mem::replace(self, Self::with_identity(local));
        self.peers = old.peers;
        self.trust = old.trust;
        self.setup.attempts = old.setup.attempts;
        // Envelopes decrypted whose messages are not saved yet: they come again.
        self.journal = old.journal;
        for group in old.groups.keys() {
            self.learn_group(group);
        }
    }

    fn max_keys(&self) -> u32 {
        self.max_message_keys
            .unwrap_or(MAX_MESSAGE_KEYS)
            .max(MAX_MESSAGE_KEYS)
    }

    fn local(&self) -> Result<&LocalIdentity> {
        self.local.as_ref().ok_or(Error::NoIdentity)
    }

    /// Whether `uid` is on E2EE with us.
    pub fn is_peer(&self, uid: &str) -> bool {
        self.peers.contains_key(uid)
    }

    /// Whether there is an open session with `addr`.
    pub fn has_session(&self, addr: &Address) -> bool {
        self.sessions
            .get(&addr.key())
            .is_some_and(|r| r.open().is_some())
    }

    /// The registration id of the open session with `addr`.
    pub fn remote_registration_id(&self, addr: &Address) -> Option<u32> {
        self.sessions
            .get(&addr.key())
            .and_then(SessionRecord::open)
            .map(|s| s.remote_registration_id)
    }

    /// `processPreKey`: starts a session with `addr` from its bundle (the old
    /// open session is archived).
    pub fn build_session<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        addr: &Address,
        bundle: &PreKeyBundle,
        now_ms: i64,
    ) -> Result<()> {
        let identity = self.local()?.identity_pair()?;
        let session = SessionState::initiate(rng, &identity, bundle)?;
        self.trust
            .observe(&addr.uid, addr.device, &bundle.identity_key.to_bytes());
        let record = self.sessions.entry(addr.key()).or_default();
        record.archive_current(now_ms);
        record.put(session);
        Ok(())
    }

    /// Encrypts `plaintext` for `addr` with the open session.
    pub fn encrypt(&mut self, addr: &Address, plaintext: &[u8]) -> Result<Encrypted> {
        let local = self.local.as_ref().ok_or(Error::NoIdentity)?;
        let (our_ik, our_reg) = (local.identity_public().to_vec(), local.registration_id);
        let session = self
            .sessions
            .get_mut(&addr.key())
            .and_then(SessionRecord::open_mut)
            .ok_or_else(|| Error::NoSession(addr.key()))?;
        let env = session.encrypt(&our_ik, our_reg, plaintext)?;
        Ok(Encrypted {
            envelope: env.to_base64(),
            kind: env.kind,
            remote_registration_id: session.remote_registration_id,
        })
    }

    /// Decrypts an envelope from `addr` (a message `content` or a session
    /// setup `data`). A prekey message builds the session and uses up the
    /// one-time prekey.
    pub fn decrypt<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        addr: &Address,
        envelope: &str,
        now_ms: i64,
    ) -> Result<Vec<u8>> {
        let env = Envelope::from_base64(envelope)?;
        let max = self.max_keys();
        match env.kind {
            TYPE_PREKEY => {
                let local = self.local.as_ref().ok_or(Error::NoIdentity)?;
                let mut record = self.sessions.get(&addr.key()).cloned().unwrap_or_default();
                let (plain, used, identity) =
                    record.decrypt_prekey(rng, local, &env.body, max, now_ms)?;
                // It decrypted: the sender holds this identity's private key.
                self.trust.observe(&addr.uid, addr.device, &identity);
                self.sessions.insert(addr.key(), record);
                if let (Some((spk, id)), Some(local)) = (used, self.local.as_mut()) {
                    local.remove_prekey_for(spk, id);
                }
                Ok(plain)
            }
            TYPE_WHISPER => {
                let our_ik = self.local()?.identity_public().to_vec();
                let record = self
                    .sessions
                    .get_mut(&addr.key())
                    .ok_or_else(|| Error::NoSession(addr.key()))?;
                record.decrypt(rng, &our_ik, &env.body, max, now_ms)
            }
            other => Err(Error::UnknownType(other)),
        }
    }

    /// Marks the session with `addr` stale (548 `NOTIFY_DELETE_KEY`, 550): the open session
    /// is archived, so it still decrypts messages already sent with it, and the next send
    /// builds a new one (541/543). Returns whether there was an open session.
    pub fn mark_stale(&mut self, addr: &Address, now_ms: i64) -> bool {
        match self.sessions.get_mut(&addr.key()) {
            Some(r) if r.open().is_some() => {
                r.archive_current(now_ms);
                true
            }
            _ => false,
        }
    }

    /// 580 `DISABLE_E2EE`: `uid` is no longer an E2EE peer. Sessions are kept (an enable
    /// later re-inits them anyway). Returns whether it was one.
    pub fn disable_peer(&mut self, uid: &str) -> bool {
        self.peers.remove(uid).is_some()
    }

    /// Forgets every session with `uid` (after 548 `NOTIFY_DELETE_KEY` or a disable).
    pub fn forget_peer_sessions(&mut self, uid: &str) {
        let prefix = format!("{uid}_");
        self.sessions.retain(|k, _| !k.starts_with(&prefix));
    }

    /// Reads a plain store; a missing file is an empty store, a sealed one an error.
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with(path, None)
    }

    /// Whether the file at `path` is sealed (needs a wrapping key).
    pub fn is_sealed(path: &Path) -> bool {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .is_some_and(|v| v.get(SEALED).is_some())
    }

    /// Reads a store, sealed (with `key`) or plain; a missing file is an empty store.
    pub fn load_with(path: &Path, key: Option<&[u8; 32]>) -> Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(Error::Store(e.to_string())),
        };
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| Error::Store(e.to_string()))?;
        if value.get(SEALED).is_none() {
            return serde_json::from_value(value)
                .map(Self::migrated)
                .map_err(|e| Error::Store(e.to_string()));
        }
        let key =
            key.ok_or_else(|| Error::Store("the store is sealed and no key is available".into()))?;
        let field = |k: &str| {
            value[k]
                .as_str()
                .and_then(crate::b64::decode)
                .ok_or_else(|| Error::Store(format!("sealed store without {k}")))
        };
        let nonce: [u8; 12] = field("nonce")?
            .try_into()
            .map_err(|_| Error::Store("bad nonce".into()))?;
        let mut data = field("data")?;
        if data.len() < 16 {
            return Err(Error::Store("sealed store too short".into()));
        }
        let tag_at = data.len() - 16;
        let tag: [u8; 16] = data[tag_at..].try_into().expect("16 bytes");
        data.truncate(tag_at);
        aes_gcm::Aes256Gcm::new(key.into())
            .decrypt_inout_detached(
                &aes_gcm::Nonce::from(nonce),
                SEAL_AAD,
                data.as_mut_slice().into(),
                &aes_gcm::Tag::from(tag),
            )
            .map_err(|_| Error::Store("the store does not open with this key".into()))?;
        let store = serde_json::from_slice(&data).map_err(|e| Error::Store(e.to_string()));
        zeroize::Zeroize::zeroize(&mut data);
        store.map(Self::migrated)
    }

    /// A store written before [`Trust`]: the identities of its sessions count as known, so
    /// nothing is announced. Its devices are not taken as the peer's full list, so the next
    /// 541 adds the others silently.
    fn migrated(mut self) -> Self {
        if !std::mem::take(&mut self.trust.legacy) {
            return self;
        }
        for (key, record) in &self.sessions {
            // `"<uid>_<device>.<device>"` ([`Address::key`]).
            let Some((uid, device)) = key
                .rsplit_once('.')
                .and_then(|(name, d)| Some((name.rsplit_once('_')?.0, d.parse::<u32>().ok()?)))
            else {
                continue;
            };
            if let Some(identity) = record.newest_remote_identity() {
                self.trust.observe(uid, device, identity);
            }
        }
        self
    }

    /// Writes the store sealed with `key`, readable by the user only.
    pub fn save_sealed<R: RngCore + CryptoRng>(
        &self,
        rng: &mut R,
        path: &Path,
        key: &[u8; 32],
    ) -> Result<()> {
        let mut data = serde_json::to_vec(self).map_err(|e| Error::Store(e.to_string()))?;
        let mut nonce = [0u8; 12];
        rng.fill_bytes(&mut nonce);
        let tag = aes_gcm::Aes256Gcm::new(key.into())
            .encrypt_inout_detached(
                &aes_gcm::Nonce::from(nonce),
                SEAL_AAD,
                data.as_mut_slice().into(),
            )
            .map_err(|_| Error::Store("cannot seal the store".into()))?;
        data.extend_from_slice(&tag);
        let json = serde_json::json!({
            SEALED: 1,
            "nonce": crate::b64::encode(&nonce),
            "data": crate::b64::encode(&data),
        });
        write_atomic(path, json.to_string().as_bytes())
    }

    /// Writes the store in the clear, readable by the user only.
    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_vec(self).map_err(|e| Error::Store(e.to_string()))?;
        write_atomic(path, &json)
    }
}

const SEALED: &str = "sealed";
/// Associated data of the sealed store.
const SEAL_AAD: &[u8] = b"zalor-e2ee-store-v1";

fn write_atomic(path: &Path, json: &[u8]) -> Result<()> {
    {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::Store(e.to_string()))?;
        }
        let tmp = path.with_extension("tmp");
        write_private(&tmp, json).map_err(|e| Error::Store(e.to_string()))?;
        std::fs::rename(&tmp, path).map_err(|e| Error::Store(e.to_string()))
    }
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // An existing file keeps its mode on open; force it.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut f = std::fs::File::create(path)?;
    f.write_all(bytes)?;
    // Before the rename, through the handle that wrote it (Windows flushes no read-only one):
    // a power loss must not leave the keys' name on an empty file.
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn stale_session_is_archived_not_dropped() {
        let mut a = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 2, 0));
        let mut b = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
        let (to_b, to_a) = (Address::new("b", 0), Address::new("a", 2));
        let bundle = b.local.as_ref().unwrap().bundle().unwrap();
        a.build_session(&mut OsRng, &to_b, &bundle, 1).unwrap();
        let m1 = a.encrypt(&to_b, b"one").unwrap();
        assert!(a.mark_stale(&to_b, 2));
        assert!(!a.has_session(&to_b));
        assert!(!a.mark_stale(&to_b, 3));
        // The peer still reads what was sent before.
        assert_eq!(
            b.decrypt(&mut OsRng, &to_a, &m1.envelope, 4).unwrap(),
            b"one"
        );
        // And replies still reach the archived session on our side.
        let reply = b.encrypt(&to_a, b"two").unwrap();
        assert_eq!(
            a.decrypt(&mut OsRng, &to_b, &reply.envelope, 5).unwrap(),
            b"two"
        );

        a.peers.insert("b".into(), Peer::default());
        assert!(a.disable_peer("b"));
        assert!(!a.is_peer("b"));
        assert!(!a.disable_peer("b"));
    }

    #[test]
    fn address_key_is_libsignals() {
        assert_eq!(Address::new("123", 2).key(), "123_2.2");
    }

    #[cfg(unix)]
    #[test]
    fn saved_store_is_private_and_reloads() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("zalo-e2ee-store-{}", std::process::id()));
        let path = dir.join("e2ee.json");
        let mut store = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 2, 0));
        store.peers.insert("9".into(), Peer::default());
        store.save(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let back = E2eeStore::load(&path).unwrap();
        assert!(back.is_peer("9"));
        assert_eq!(
            back.local.unwrap().registration_id,
            store.local.unwrap().registration_id
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(E2eeStore::load(&path).unwrap().local.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn sealed_store_needs_its_key() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("zalo-e2ee-sealed-{}", std::process::id()));
        let path = dir.join("e2ee.json");
        let store = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 2, 0));
        let key = [7u8; 32];
        store.save_sealed(&mut OsRng, &path, &key).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"sealed\"") && !raw.contains("registration_id"));
        assert!(E2eeStore::is_sealed(&path));
        assert!(E2eeStore::load(&path).is_err());
        assert!(E2eeStore::load_with(&path, Some(&[8u8; 32])).is_err());
        let back = E2eeStore::load_with(&path, Some(&key)).unwrap();
        assert_eq!(
            back.local.unwrap().registration_id,
            store.local.as_ref().unwrap().registration_id
        );
        // A plain store opens with or without a key (it gets sealed on the next save).
        store.save(&path).unwrap();
        assert!(!E2eeStore::is_sealed(&path));
        assert!(
            E2eeStore::load_with(&path, Some(&key))
                .unwrap()
                .local
                .is_some()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
