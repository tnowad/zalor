//! Sessions: X3DH setup and the Double Ratchet, with the state rules of the
//! libsignal build Zalo ships (`docs/re/e2ee.md` §4, §7).
//!
//! - Setup (initiator, from a bundle): `master = 0xFF*32 || DH(IK_a, SPK_b) ||
//!   DH(EK_a, IK_b) || DH(EK_a, SPK_b) [|| DH(EK_a, OPK_b)]`, root key =
//!   first block of `HKDF(master, 0^32, "ZaloText")`. The initiator then makes
//!   a ratchet key and a sending chain against `SPK_b`, and marks the session
//!   "pending prekey" until the first reply decrypts: every message sent
//!   meanwhile is a `PreKeyWhisperMessage`.
//! - Ratchet step: `HKDF(DH(our ratchet, their ratchet), root, "ZaloRatchet")`
//!   = new root, chain key. Chain keys step with `HMAC(ck, 1)` (message key)
//!   and `HMAC(ck, 2)` (next chain key); counters start at -1.
//! - Message: AES-256-CBC/PKCS#7 with the derived key and IV; MAC =
//!   `HMAC-SHA256(mac_key, sender_IK || receiver_IK || 0x33 || proto)[..8]`.
//! - Skipped keys are kept per chain (up to 2000 ahead, `max_message_keys`);
//!   10 old receiving chains and 40 sessions are kept.

use std::collections::BTreeMap;

use aes::Aes256;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use rand_core::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey};

use crate::identity::{LocalIdentity, PreKeyBundle};
use crate::kdf::{self, INFO_RATCHET, INFO_TEXT, MessageKeys};
use crate::wire::{
    Envelope, MAC_LEN, PreKeyMessage, TYPE_PREKEY, TYPE_WHISPER, VERSION_BYTE, WhisperMessage,
};
use crate::{Error, Result, b64};

/// Default of libsignal's `MAX_MESSAGE_KEYS` (Zalo can raise it with
/// `e2ee.max_message_keys`, never lower).
pub const MAX_MESSAGE_KEYS: u32 = 2000;
/// Old receiving chains kept per session (`removeOldChains`).
pub const MAX_OLD_CHAINS: usize = 10;
/// Sessions kept per device (`removeOldSessions`).
pub const MAX_SESSIONS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum ChainKind {
    Sending,
    Receiving,
}

/// One chain, keyed by its ratchet public key.
#[derive(Clone, Serialize, Deserialize)]
struct Chain {
    #[serde(with = "b64")]
    ratchet: Vec<u8>,
    kind: ChainKind,
    /// Index of the last derived message key; -1 before the first.
    counter: i64,
    /// `None` once the chain was closed by a ratchet step.
    #[serde(with = "b64::opt_key32", default)]
    key: Option<[u8; 32]>,
    /// Derived, unused message key seeds by index.
    #[serde(default)]
    message_keys: BTreeMap<u32, StoredSeed>,
}

impl Drop for Chain {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.key);
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredSeed(#[serde(with = "b64::key32")] [u8; 32]);

impl Drop for StoredSeed {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

/// What the initiator remembers until the first reply (`pendingPreKey`).
#[derive(Clone, Serialize, Deserialize)]
struct PendingPreKey {
    pre_key_id: Option<u32>,
    signed_pre_key_id: u32,
    #[serde(with = "b64")]
    base_key: Vec<u8>,
}

zalo_redact::redacted_debug!(
    struct PendingPreKey {}
);

/// One session with one device.
#[derive(Clone, Serialize, Deserialize)]
pub struct SessionState {
    /// The peer's registration id (`iid`).
    pub remote_registration_id: u32,
    #[serde(with = "b64")]
    remote_identity: Vec<u8>,
    /// The X3DH base key (the session's id in a record).
    #[serde(with = "b64")]
    base_key: Vec<u8>,
    /// Whether we made the base key (initiator).
    base_key_ours: bool,
    #[serde(with = "b64::key32")]
    root_key: [u8; 32],
    #[serde(with = "b64")]
    ratchet_public: Vec<u8>,
    #[serde(with = "b64::key32")]
    ratchet_private: [u8; 32],
    #[serde(with = "b64")]
    last_remote_ratchet: Vec<u8>,
    previous_counter: u32,
    chains: Vec<Chain>,
    /// Ratchet keys of closed receiving chains, oldest first.
    old_chains: Vec<String>,
    pending_prekey: Option<PendingPreKey>,
    /// Archive time (ms); `None` for the open session.
    closed: Option<i64>,
}

impl Drop for SessionState {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.root_key);
        zeroize::Zeroize::zeroize(&mut self.ratchet_private);
    }
}

impl std::fmt::Debug for SessionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionState")
            .field("remote_registration_id", &self.remote_registration_id)
            .field("base_key_ours", &self.base_key_ours)
            .field("chains", &self.chains.len())
            .field("pending_prekey", &self.pending_prekey.is_some())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

fn dh(private: &PrivateKey, public: &[u8]) -> Result<[u8; 32]> {
    Ok(private.agree(&PublicKey::from_bytes(public)?))
}

fn key_id(public: &[u8]) -> String {
    b64::encode(public)
}

/// The X3DH master secret before its DH outputs: wiped when dropped, and large enough for all
/// four so that growing it leaves no copy behind.
fn master_secret() -> zeroize::Zeroizing<Vec<u8>> {
    let mut master = zeroize::Zeroizing::new(Vec::with_capacity(5 * 32));
    master.resize(32, 0xFF);
    master
}

impl SessionState {
    /// X3DH as the initiator, from a peer's bundle. Draws the base key, then
    /// the first ratchet key, from `rng` (the order libsignal uses).
    pub fn initiate<R: RngCore + CryptoRng>(
        rng: &mut R,
        our_identity: &KeyPair,
        bundle: &PreKeyBundle,
    ) -> Result<Self> {
        if !bundle.verify() {
            return Err(Error::InvalidSignature);
        }
        let base = KeyPair::generate(rng);
        let spk = bundle.signed_prekey.to_bytes();
        let mut master = master_secret();
        master.extend(our_identity.private.agree(&bundle.signed_prekey));
        master.extend(base.private.agree(&bundle.identity_key));
        master.extend(base.private.agree(&bundle.signed_prekey));
        if let Some((_, opk)) = &bundle.prekey {
            master.extend(base.private.agree(opk));
        }
        let [root_key, _, _] = kdf::derive_secrets(&master, &[0; 32], INFO_TEXT);

        let ratchet = KeyPair::generate(rng);
        let mut s = Self {
            remote_registration_id: bundle.registration_id,
            remote_identity: bundle.identity_key.to_bytes().to_vec(),
            base_key: base.public.to_bytes().to_vec(),
            base_key_ours: true,
            root_key,
            ratchet_public: ratchet.public.to_bytes().to_vec(),
            ratchet_private: ratchet.private.to_bytes(),
            last_remote_ratchet: spk.to_vec(),
            previous_counter: 0,
            chains: Vec::new(),
            old_chains: Vec::new(),
            pending_prekey: Some(PendingPreKey {
                pre_key_id: bundle.prekey.as_ref().map(|(id, _)| *id),
                signed_pre_key_id: bundle.signed_prekey_id,
                base_key: base.public.to_bytes().to_vec(),
            }),
            closed: None,
        };
        s.add_chain(&spk, ChainKind::Sending)?;
        Ok(s)
    }

    /// X3DH as the responder, from a prekey message's fields. No randomness:
    /// the signed prekey is the first ratchet key.
    pub fn respond(
        our_identity: &KeyPair,
        signed_prekey: &KeyPair,
        one_time_prekey: Option<&KeyPair>,
        their_identity: &[u8],
        their_base_key: &[u8],
        their_registration_id: u32,
    ) -> Result<Self> {
        let their_identity_key = PublicKey::from_bytes(their_identity)?;
        let base = PublicKey::from_bytes(their_base_key)?;
        let mut master = master_secret();
        master.extend(signed_prekey.private.agree(&their_identity_key));
        master.extend(our_identity.private.agree(&base));
        master.extend(signed_prekey.private.agree(&base));
        if let Some(opk) = one_time_prekey {
            master.extend(opk.private.agree(&base));
        }
        let [root_key, _, _] = kdf::derive_secrets(&master, &[0; 32], INFO_TEXT);
        Ok(Self {
            remote_registration_id: their_registration_id,
            remote_identity: their_identity_key.to_bytes().to_vec(),
            base_key: base.to_bytes().to_vec(),
            base_key_ours: false,
            root_key,
            ratchet_public: signed_prekey.public.to_bytes().to_vec(),
            ratchet_private: signed_prekey.private.to_bytes(),
            last_remote_ratchet: base.to_bytes().to_vec(),
            previous_counter: 0,
            chains: Vec::new(),
            old_chains: Vec::new(),
            pending_prekey: None,
            closed: None,
        })
    }

    /// The peer's identity key (`0x05 || u`).
    pub fn remote_identity(&self) -> &[u8] {
        &self.remote_identity
    }

    /// The X3DH base key that names this session.
    pub fn base_key(&self) -> &[u8] {
        &self.base_key
    }

    /// Whether messages still go out as `PreKeyWhisperMessage`s.
    pub fn has_pending_prekey(&self) -> bool {
        self.pending_prekey.is_some()
    }

    fn chain_index(&self, ratchet: &[u8]) -> Option<usize> {
        self.chains.iter().position(|c| c.ratchet == ratchet)
    }

    /// `calculateRatchet`: a new chain from `DH(our ratchet, their)`, keyed by
    /// our ratchet key (sending) or theirs (receiving).
    fn add_chain(&mut self, their: &[u8], kind: ChainKind) -> Result<()> {
        let ours = PrivateKey::from_bytes(&self.ratchet_private)?;
        let shared = dh(&ours, their)?;
        let [root, chain, _] = kdf::derive_secrets(&shared, &self.root_key, INFO_RATCHET);
        self.root_key = root;
        let ratchet = match kind {
            ChainKind::Sending => self.ratchet_public.clone(),
            ChainKind::Receiving => their.to_vec(),
        };
        if let Some(i) = self.chain_index(&ratchet) {
            self.chains.remove(i);
        }
        self.chains.push(Chain {
            ratchet,
            kind,
            counter: -1,
            key: Some(chain),
            message_keys: BTreeMap::new(),
        });
        Ok(())
    }

    /// `maybeStepRatchet`: on a new ratchet key from the peer, close the
    /// current receiving chain (deriving its keys up to `previous_counter`),
    /// add a receiving chain for `their`, and make a new sending chain with a
    /// fresh ratchet key from `rng`.
    fn maybe_step<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        their: &[u8],
        previous_counter: u32,
        max_keys: u32,
    ) -> Result<()> {
        if self.chain_index(their).is_some() {
            return Ok(());
        }
        if let Some(i) = self.chain_index(&self.last_remote_ratchet.clone()) {
            fill(&mut self.chains[i], previous_counter, max_keys)?;
            // Wipes the chain key and leaves `None`: the chain is closed.
            zeroize::Zeroize::zeroize(&mut self.chains[i].key);
            self.old_chains.push(key_id(&self.last_remote_ratchet));
        }
        self.add_chain(their, ChainKind::Receiving)?;
        if let Some(i) = self.chain_index(&self.ratchet_public.clone()) {
            let old = self.chains.remove(i);
            self.previous_counter = u32::try_from(old.counter).unwrap_or(0);
        }
        let next = KeyPair::generate(rng);
        self.ratchet_public = next.public.to_bytes().to_vec();
        self.ratchet_private = next.private.to_bytes();
        self.add_chain(their, ChainKind::Sending)?;
        self.last_remote_ratchet = their.to_vec();
        self.drop_old_chains();
        Ok(())
    }

    fn drop_old_chains(&mut self) {
        while self.old_chains.len() > MAX_OLD_CHAINS {
            let oldest = self.old_chains.remove(0);
            self.chains
                .retain(|c| c.kind == ChainKind::Sending || key_id(&c.ratchet) != oldest);
        }
    }

    /// Encrypts one message. `our_identity` is our identity public key,
    /// `our_registration_id` goes into prekey messages.
    pub fn encrypt(
        &mut self,
        our_identity: &[u8],
        our_registration_id: u32,
        plaintext: &[u8],
    ) -> Result<Envelope> {
        let i = self
            .chain_index(&self.ratchet_public.clone())
            .filter(|&i| self.chains[i].kind == ChainKind::Sending)
            .ok_or(Error::NoSendingChain)?;
        let chain = &mut self.chains[i];
        let next = u32::try_from(chain.counter + 1).map_err(|_| Error::NoSendingChain)?;
        fill(chain, next, u32::MAX)?;
        let seed = chain
            .message_keys
            .remove(&next)
            .ok_or(Error::NoSendingChain)?;
        let keys = MessageKeys::derive(&seed.0);
        let ciphertext =
            cbc::Encryptor::<Aes256>::new((&keys.cipher_key).into(), (&keys.iv).into())
                .encrypt_padded_vec::<Pkcs7>(plaintext);
        let proto = WhisperMessage::encode_proto(
            &self.ratchet_public,
            next,
            self.previous_counter,
            &ciphertext,
        );
        let mac = kdf::hmac_sha256(
            &keys.mac_key,
            &[our_identity, &self.remote_identity, &[VERSION_BYTE], &proto],
        );
        let mut whisper = Vec::with_capacity(1 + proto.len() + MAC_LEN);
        whisper.push(VERSION_BYTE);
        whisper.extend_from_slice(&proto);
        whisper.extend_from_slice(&mac[..MAC_LEN]);

        Ok(match &self.pending_prekey {
            Some(p) => Envelope {
                kind: TYPE_PREKEY,
                body: PreKeyMessage {
                    registration_id: our_registration_id,
                    pre_key_id: p.pre_key_id,
                    signed_pre_key_id: p.signed_pre_key_id,
                    base_key: p.base_key.clone(),
                    identity_key: our_identity.to_vec(),
                    message: whisper,
                }
                .encode(),
            },
            None => Envelope {
                kind: TYPE_WHISPER,
                body: whisper,
            },
        })
    }

    /// Decrypts a `WhisperMessage` (`doDecryptWhisperMessage`). Steps the
    /// ratchet with a key from `rng` when the message starts a new chain.
    /// On error the state may be half-updated: decrypt a copy and keep it on
    /// success ([`SessionRecord::decrypt`] does).
    pub fn decrypt<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        our_identity: &[u8],
        whisper: &[u8],
        max_keys: u32,
    ) -> Result<Vec<u8>> {
        let m = WhisperMessage::parse(whisper)?;
        self.maybe_step(rng, &m.ratchet_key, m.previous_counter, max_keys)?;
        let i = self
            .chain_index(&m.ratchet_key)
            .ok_or(Error::Malformed("chain"))?;
        let chain = &mut self.chains[i];
        if chain.kind == ChainKind::Sending {
            return Err(Error::Malformed("message on a sending chain"));
        }
        fill(chain, m.counter, max_keys)?;
        let seed = chain
            .message_keys
            .remove(&m.counter)
            .ok_or(Error::DuplicateMessage(m.counter))?;
        let keys = MessageKeys::derive(&seed.0);
        let mac = kdf::hmac_sha256(
            &keys.mac_key,
            &[
                &self.remote_identity,
                our_identity,
                &[VERSION_BYTE],
                &m.proto,
            ],
        );
        if !bool::from(mac[..MAC_LEN].ct_eq(&m.mac)) {
            return Err(Error::BadMac);
        }
        let plain = cbc::Decryptor::<Aes256>::new((&keys.cipher_key).into(), (&keys.iv).into())
            .decrypt_padded_vec::<Pkcs7>(&m.ciphertext)
            .map_err(|_| Error::BadPadding)?;
        self.pending_prekey = None;
        Ok(plain)
    }
}

/// `fillMessageKeys`: derive message keys up to index `target`.
fn fill(chain: &mut Chain, target: u32, max_keys: u32) -> Result<()> {
    let target_i = i64::from(target);
    if chain.counter >= target_i {
        return Ok(());
    }
    if target_i - chain.counter > i64::from(max_keys) {
        return Err(Error::TooFarInFuture {
            counter: target,
            max: max_keys,
        });
    }
    let mut key = chain.key.ok_or(Error::ClosedChain)?;
    while chain.counter < target_i {
        let (mk, next) = kdf::chain_step(&key);
        chain.counter += 1;
        chain.message_keys.insert(
            u32::try_from(chain.counter).expect("counter >= 0"),
            StoredSeed(mk),
        );
        key = next;
    }
    chain.key = Some(key);
    zeroize::Zeroize::zeroize(&mut key);
    // A peer can skip `max_keys` again with every message: the oldest keys go (libsignal).
    while chain.message_keys.len() > max_keys as usize {
        chain.message_keys.pop_first();
    }
    Ok(())
}

/// `(signed prekey id, one-time prekey id)` a prekey message used.
pub type UsedPrekey = (u32, u32);

/// All sessions with one device (`SessionRecord`): at most one open.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionRecord {
    sessions: Vec<SessionState>,
}

impl SessionRecord {
    pub fn open(&self) -> Option<&SessionState> {
        self.sessions.iter().find(|s| s.closed.is_none())
    }

    pub fn open_mut(&mut self) -> Option<&mut SessionState> {
        self.sessions.iter_mut().find(|s| s.closed.is_none())
    }

    /// The peer's identity in the open session, else in the last one kept.
    pub fn newest_remote_identity(&self) -> Option<&[u8]> {
        self.open()
            .or_else(|| self.sessions.last())
            .map(SessionState::remote_identity)
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// `archiveCurrentState`.
    pub fn archive_current(&mut self, now_ms: i64) {
        if let Some(s) = self.open_mut() {
            s.closed = Some(now_ms);
        }
    }

    /// Stores `session` (replacing the one with the same base key), keeping
    /// at most [`MAX_SESSIONS`] by dropping the oldest closed ones.
    pub fn put(&mut self, session: SessionState) {
        self.sessions.retain(|s| s.base_key != session.base_key);
        self.sessions.push(session);
        while self.sessions.len() > MAX_SESSIONS {
            let oldest = self
                .sessions
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.closed.map(|c| (c, i)))
                .min();
            match oldest {
                Some((_, i)) => {
                    self.sessions.remove(i);
                }
                None => break,
            }
        }
    }

    /// A session the peer started with this base key (`getSessionByBaseKey`).
    fn theirs_by_base_key(&self, base_key: &[u8]) -> Option<usize> {
        self.sessions
            .iter()
            .position(|s| !s.base_key_ours && s.base_key == base_key)
    }

    /// Order libsignal tries sessions in: the open one, then the most recently closed.
    fn try_order(&self) -> Vec<usize> {
        let mut closed: Vec<(i64, usize)> = self
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.closed.map(|c| (c, i)))
            .collect();
        closed.sort_unstable();
        let mut order: Vec<usize> = self
            .sessions
            .iter()
            .position(|s| s.closed.is_none())
            .into_iter()
            .collect();
        order.extend(closed.into_iter().rev().map(|(_, i)| i));
        order
    }

    /// Decrypts a `WhisperMessage` with the first session that accepts it
    /// (`decryptWithSessionList`). A duplicate stops the search. The session
    /// that worked becomes the open one.
    pub fn decrypt<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        our_identity: &[u8],
        whisper: &[u8],
        max_keys: u32,
        now_ms: i64,
    ) -> Result<Vec<u8>> {
        let mut first_err = None;
        for i in self.try_order() {
            let mut s = self.sessions[i].clone();
            match s.decrypt(rng, our_identity, whisper, max_keys) {
                Ok(plain) => {
                    if s.closed.is_some() {
                        self.archive_current(now_ms);
                        s.closed = None;
                    }
                    self.put(s);
                    return Ok(plain);
                }
                Err(e @ Error::DuplicateMessage(_)) => return Err(e),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        Err(first_err.unwrap_or_else(|| Error::NoSession("device".into())))
    }

    /// Decrypts a `PreKeyWhisperMessage` (`decryptPreKeyWhisperMessage` +
    /// `processV3`): builds the responder session unless one with this base
    /// key exists, then decrypts the inner message with it. Returns the
    /// plaintext and the `(signed prekey id, one-time prekey id)` to delete.
    pub fn decrypt_prekey<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        local: &LocalIdentity,
        body: &[u8],
        max_keys: u32,
        now_ms: i64,
    ) -> Result<(Vec<u8>, Option<UsedPrekey>, Vec<u8>)> {
        let m = PreKeyMessage::parse(body)?;
        let our_identity = local.identity_public().to_vec();
        let existing = self.theirs_by_base_key(&m.base_key);
        let (mut session, used) = if let Some(i) = existing {
            (self.sessions[i].clone(), None)
        } else {
            let spk = local
                .signed_prekey(m.signed_pre_key_id)
                .ok_or(Error::MissingSignedPreKey(m.signed_pre_key_id))?
                .pair
                .pair()?;
            // libsignal goes on without the one-time key when it is gone; the MAC then fails.
            let opk = m
                .pre_key_id
                .and_then(|id| local.prekey_for(m.signed_pre_key_id, id))
                .map(|k| k.pair.pair())
                .transpose()?;
            let s = SessionState::respond(
                &local.identity_pair()?,
                &spk,
                opk.as_ref(),
                &m.identity_key,
                &m.base_key,
                m.registration_id,
            )?;
            (s, opk.and(m.pre_key_id).map(|id| (m.signed_pre_key_id, id)))
        };
        let plain = session.decrypt(rng, &our_identity, &m.message, max_keys)?;
        // A known base key keeps its session as it is (open or archived); a new one
        // archives the open session and takes its place.
        if existing.is_none() {
            self.archive_current(now_ms);
        }
        let identity = session.remote_identity().to_vec();
        self.put(session);
        Ok((plain, used, identity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    fn pair() -> (LocalIdentity, LocalIdentity) {
        (
            LocalIdentity::generate(&mut OsRng, 2, 0),
            LocalIdentity::generate(&mut OsRng, 0, 0),
        )
    }

    fn start(a: &LocalIdentity, b: &LocalIdentity) -> SessionState {
        SessionState::initiate(
            &mut OsRng,
            &a.identity_pair().unwrap(),
            &b.bundle().unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn tampered_signature_is_refused() {
        let (a, b) = pair();
        let mut bundle = b.bundle().unwrap();
        bundle.signature[3] ^= 1;
        assert_eq!(
            SessionState::initiate(&mut OsRng, &a.identity_pair().unwrap(), &bundle).unwrap_err(),
            Error::InvalidSignature
        );
    }

    #[test]
    fn mac_covers_the_identities() {
        let (a, b) = pair();
        let mut alice = start(&a, &b);
        let env = alice
            .encrypt(a.identity_public(), a.registration_id, b"x")
            .unwrap();
        let mut bob = SessionRecord::default();
        let mut wrong = b.clone();
        // Same keys, but the message claims another sender identity.
        let mut m = PreKeyMessage::parse(&env.body).unwrap();
        m.identity_key = LocalIdentity::generate(&mut OsRng, 2, 0)
            .identity_public()
            .to_vec();
        wrong.registration_id = b.registration_id;
        let err = bob
            .decrypt_prekey(&mut OsRng, &wrong, &m.encode(), MAX_MESSAGE_KEYS, 0)
            .unwrap_err();
        assert_eq!(err, Error::BadMac);
    }
    /// A peer that skips counters over and over must not grow the stored keys without end.
    #[test]
    fn skipped_message_keys_are_capped() {
        let mut chain = Chain {
            ratchet: Vec::new(),
            kind: ChainKind::Receiving,
            counter: -1,
            key: Some([3; 32]),
            message_keys: BTreeMap::new(),
        };
        for target in [1_999, 3_999, 5_999] {
            fill(&mut chain, target, MAX_MESSAGE_KEYS).unwrap();
        }
        assert_eq!(chain.message_keys.len(), MAX_MESSAGE_KEYS as usize);
        // The newest are the ones kept.
        assert!(chain.message_keys.contains_key(&5_999));
        assert!(!chain.message_keys.contains_key(&3_999));
    }
}
