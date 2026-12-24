//! Sender keys, the group half of Zalo E2EE (`docs/re/e2ee.md` §9).
//!
//! Zalo PC implements libsignal's group cipher in its own bundle code with
//! the info string `ZaloGroup` (pinned by `tests/group_media_vectors.json`,
//! made by running that code in Node):
//! - chain: `seed' = HMAC(seed, 0x02)`, message seed `HMAC(seed, 0x01)`;
//! - message keys: `HKDF(seed, 0^32, "ZaloGroup")` to 48 bytes = IV (16) ||
//!   AES-256 key (32); AES-256-CBC/PKCS#7;
//! - `SenderKeyMessage` = `0x33 || proto{id, iteration, ciphertext} ||
//!   XEdDSA signature (64)` by the sender's signing key over `0x33 || proto`;
//!   in a message it is `base64(0x04 || SenderKeyMessage)`;
//! - `SenderKeyDistributionMessage` = `0x33 || proto{id, iteration, chainKey,
//!   signingKey (0x05 || u)}`, sent to each member device over the pairwise
//!   session (561 `INIT_SESSION_GROUP`);
//! - a key id is a random 16-bit number; a record keeps 5 states per sender,
//!   newest first, and decryption tries those with the message's key id.
//!
//! **Signatures.** PC's check slices one byte too many and reads libsignal's
//! "failed" flag the wrong way round, so it accepts any signature (the vectors
//! include a tampered message PC decrypts). zalor signs correctly (so PC and
//! the phone accept its messages either way) and **verifies correctly**: a
//! message with a bad signature is refused. That cannot break interop with a
//! correct sender: PC's own signatures verify (checked against the vectors).

use std::collections::{BTreeMap, BTreeSet};

use aes::Aes256;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hkdf::Hkdf;
use rand_core::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey, SIGNATURE_LEN};

use crate::kdf::{INFO_GROUP, chain_step};
use crate::store::E2eeStore;
use crate::wire::{
    SenderKeyDistributionMessageProto, SenderKeyMessageProto, VERSION_BYTE, check_version,
};
use crate::{Error, Result, b64};

/// Message keys a receiving state keeps for skipped iterations (`MAX_MESSAGE_KEYS`).
pub const MAX_SENDER_MESSAGE_KEYS: usize = 2000;
/// States kept per sender (`MAX_STATES`).
pub const MAX_STATES: usize = 5;
/// Type byte of a group ciphertext (`MSG_TYPE_GROUP`).
pub const TYPE_GROUP: u8 = 4;

fn message_keys(seed: &[u8; 32]) -> ([u8; 16], [u8; 32]) {
    let mut okm = [0u8; 48];
    Hkdf::<Sha256>::new(Some(&[0u8; 32]), seed)
        .expand(INFO_GROUP, &mut okm)
        .expect("48 bytes is a valid HKDF-SHA256 output length");
    let mut iv = [0u8; 16];
    let mut key = [0u8; 32];
    iv.copy_from_slice(&okm[..16]);
    key.copy_from_slice(&okm[16..]);
    zeroize::Zeroize::zeroize(&mut okm);
    (iv, key)
}

#[derive(Clone, Serialize, Deserialize)]
struct Skipped {
    iteration: u32,
    #[serde(with = "b64::key32")]
    seed: [u8; 32],
}

impl Drop for Skipped {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.seed);
    }
}

/// One sender's chain (`SenderKeyState`).
#[derive(Clone, Serialize, Deserialize)]
pub struct SenderKeyState {
    pub key_id: u32,
    pub iteration: u32,
    #[serde(with = "b64::key32")]
    chain_key: [u8; 32],
    /// `0x05 || u`.
    #[serde(with = "b64")]
    signing_public: Vec<u8>,
    #[serde(with = "b64::opt_key32", default)]
    signing_private: Option<[u8; 32]>,
    #[serde(default)]
    skipped: Vec<Skipped>,
}

impl Drop for SenderKeyState {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.chain_key);
        if let Some(k) = self.signing_private.as_mut() {
            zeroize::Zeroize::zeroize(k);
        }
    }
}

impl std::fmt::Debug for SenderKeyState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SenderKeyState")
            .field("key_id", &self.key_id)
            .field("iteration", &self.iteration)
            .finish_non_exhaustive()
    }
}

impl SenderKeyState {
    /// A new own state (`create`): random 16-bit id (never 0), chain key and signing key.
    pub fn generate<R: RngCore + CryptoRng>(rng: &mut R) -> Self {
        let mut chain_key = [0u8; 32];
        rng.fill_bytes(&mut chain_key);
        let key_id = loop {
            let mut b = [0u8; 2];
            rng.fill_bytes(&mut b);
            let id = u32::from(u16::from_le_bytes(b));
            if id != 0 {
                break id;
            }
        };
        Self::own(key_id, 0, chain_key, &KeyPair::generate(rng))
    }

    /// An own state from its parts (tests, and replaying vectors).
    pub fn own(key_id: u32, iteration: u32, chain_key: [u8; 32], signing: &KeyPair) -> Self {
        Self {
            key_id,
            iteration,
            chain_key,
            signing_public: signing.public.to_bytes().to_vec(),
            signing_private: Some(signing.private.to_bytes()),
            skipped: Vec::new(),
        }
    }

    /// Whether this is our own state (it can encrypt).
    pub fn is_own(&self) -> bool {
        self.signing_private.is_some()
    }

    /// The `SenderKeyDistributionMessage` for this state: `0x33 || proto` (sent to each
    /// member over the pairwise sessions).
    pub fn distribution(&self) -> Vec<u8> {
        let mut out = vec![VERSION_BYTE];
        out.extend(prost::Message::encode_to_vec(
            &SenderKeyDistributionMessageProto {
                id: Some(self.key_id),
                iteration: Some(self.iteration),
                chain_key: Some(self.chain_key.to_vec()),
                signing_key: Some(self.signing_public.clone()),
            },
        ));
        out
    }

    /// A receiving state from a member's distribution message. PC skips the version byte
    /// without checking it; so does this.
    pub fn from_distribution(message: &[u8]) -> Result<Self> {
        let proto = message
            .get(1..)
            .ok_or(Error::Malformed("SenderKeyDistributionMessage"))?;
        let m = <SenderKeyDistributionMessageProto as prost::Message>::decode(proto)
            .map_err(|_| Error::Malformed("SenderKeyDistributionMessage"))?;
        let chain_key: [u8; 32] = m
            .chain_key
            .and_then(|k| k.try_into().ok())
            .ok_or(Error::Malformed("chainKey"))?;
        let signing = PublicKey::from_bytes(&m.signing_key.ok_or(Error::Malformed("signingKey"))?)?;
        Ok(Self {
            key_id: m.id.ok_or(Error::Malformed("id"))?,
            iteration: m.iteration.unwrap_or(0),
            chain_key,
            signing_public: signing.to_bytes().to_vec(),
            signing_private: None,
            skipped: Vec::new(),
        })
    }

    /// Encrypts with the current iteration and advances the chain: the
    /// `SenderKeyMessage`. Needs the signing key (own state only); `rng` feeds the
    /// `XEdDSA` signature.
    pub fn encrypt<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let mut out = self.encrypt_unsigned(plaintext)?;
        let signing = PrivateKey::from_bytes(&self.signing_private.ok_or(Error::NoIdentity)?)?;
        let sig = signing.sign(rng, &[&out]);
        out.extend_from_slice(&sig);
        Ok(out)
    }

    /// `0x33 || proto` of the next message, advancing the chain (the signature is added
    /// by [`Self::encrypt`]).
    fn encrypt_unsigned(&mut self, plaintext: &[u8]) -> Result<Vec<u8>> {
        if self.signing_private.is_none() {
            return Err(Error::NoIdentity);
        }
        let (seed, next) = chain_step(&self.chain_key);
        let (iv, key) = message_keys(&seed);
        let ciphertext = cbc::Encryptor::<Aes256>::new((&key).into(), (&iv).into())
            .encrypt_padded_vec::<Pkcs7>(plaintext);
        let mut out = vec![VERSION_BYTE];
        out.extend(prost::Message::encode_to_vec(&SenderKeyMessageProto {
            id: Some(self.key_id),
            iteration: Some(self.iteration),
            ciphertext: Some(ciphertext),
        }));
        self.chain_key = next;
        self.iteration += 1;
        Ok(out)
    }

    /// Decrypts a `SenderKeyMessage` of this sender. The signature is checked over
    /// `version || proto`; a bad one is [`Error::BadSignature`].
    pub fn decrypt(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        let m = parse_message(message)?;
        let signing = PublicKey::from_bytes(&self.signing_public)?;
        if !signing.verify(&[m.signed], m.signature) {
            return Err(Error::BadSignature);
        }
        if m.key_id != self.key_id {
            return Err(Error::NoSession(format!("sender key {}", m.key_id)));
        }
        let seed = self.seed_for(m.iteration)?;
        let (iv, key) = message_keys(&seed);
        cbc::Decryptor::<Aes256>::new((&key).into(), (&iv).into())
            .decrypt_padded_vec::<Pkcs7>(&m.ciphertext)
            .map_err(|_| Error::BadPadding)
    }

    fn seed_for(&mut self, iteration: u32) -> Result<[u8; 32]> {
        if iteration < self.iteration {
            let i = self
                .skipped
                .iter()
                .position(|s| s.iteration == iteration)
                .ok_or(Error::DuplicateMessage(iteration))?;
            return Ok(self.skipped.remove(i).seed);
        }
        // The sender picks where their chain starts: the last iteration has no successor.
        if (iteration - self.iteration) as usize > MAX_SENDER_MESSAGE_KEYS || iteration == u32::MAX
        {
            return Err(Error::TooFarInFuture {
                counter: iteration,
                max: MAX_SENDER_MESSAGE_KEYS as u32,
            });
        }
        while self.iteration < iteration {
            let (seed, next) = chain_step(&self.chain_key);
            self.skipped.push(Skipped {
                iteration: self.iteration,
                seed,
            });
            if self.skipped.len() > MAX_SENDER_MESSAGE_KEYS {
                self.skipped.remove(0);
            }
            self.chain_key = next;
            self.iteration += 1;
        }
        let (seed, next) = chain_step(&self.chain_key);
        self.chain_key = next;
        self.iteration += 1;
        Ok(seed)
    }
}

struct ParsedMessage<'a> {
    key_id: u32,
    iteration: u32,
    ciphertext: Vec<u8>,
    signed: &'a [u8],
    signature: &'a [u8],
}

fn parse_message(message: &[u8]) -> Result<ParsedMessage<'_>> {
    if message.len() < 1 + SIGNATURE_LEN {
        return Err(Error::Malformed("SenderKeyMessage"));
    }
    check_version(message[0])?;
    let (signed, signature) = message.split_at(message.len() - SIGNATURE_LEN);
    let m = <SenderKeyMessageProto as prost::Message>::decode(&signed[1..])
        .map_err(|_| Error::Malformed("SenderKeyMessage protobuf"))?;
    Ok(ParsedMessage {
        key_id: m.id.ok_or(Error::Malformed("id"))?,
        iteration: m.iteration.ok_or(Error::Malformed("iteration"))?,
        ciphertext: m.ciphertext.ok_or(Error::Malformed("ciphertext"))?,
        signed,
        signature,
    })
}

/// The key id a `SenderKeyMessage` names.
pub fn message_key_id(message: &[u8]) -> Result<u32> {
    parse_message(message).map(|m| m.key_id)
}

/// All states of one sender in one group (`SenderKeyRecord`), newest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SenderKeyRecord {
    states: Vec<SenderKeyState>,
}

impl SenderKeyRecord {
    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    /// The newest state.
    pub fn current(&self) -> Option<&SenderKeyState> {
        self.states.first()
    }

    fn current_mut(&mut self) -> Option<&mut SenderKeyState> {
        self.states.first_mut()
    }

    /// `addSenderKeyState`: a state from a distribution goes first (an identical one, same id
    /// and iteration with no skipped keys, is replaced); at most [`MAX_STATES`] stay.
    pub fn add(&mut self, state: SenderKeyState) {
        self.states.retain(|s| {
            !(s.key_id == state.key_id && s.iteration == state.iteration && s.skipped.is_empty())
        });
        self.states.insert(0, state);
        self.states.truncate(MAX_STATES);
    }

    /// Decrypts with the states of the message's key id (PC: key id 0 means the newest
    /// state). A state is only changed when it decrypted the message.
    pub fn decrypt(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        let key_id = message_key_id(message)?;
        let candidates: Vec<usize> = if key_id == 0 {
            (0..self.states.len().min(1)).collect()
        } else {
            (0..self.states.len())
                .filter(|&i| self.states[i].key_id == key_id)
                .collect()
        };
        if candidates.is_empty() {
            return Err(Error::NoSession(format!("sender key {key_id}")));
        }
        let mut first_err = None;
        for i in candidates {
            let mut s = self.states[i].clone();
            if key_id == 0 {
                s.key_id = 0;
            }
            match s.decrypt(message) {
                Ok(plain) => {
                    s.key_id = self.states[i].key_id;
                    self.states[i] = s;
                    return Ok(plain);
                }
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        Err(first_err.unwrap_or_else(|| Error::NoSession(format!("sender key {key_id}"))))
    }
}

/// `base64(0x04 || SenderKeyMessage)`: a group ciphertext as it goes in a message.
pub fn envelope(message: &[u8]) -> String {
    let mut raw = vec![TYPE_GROUP];
    raw.extend_from_slice(message);
    b64::encode(&raw)
}

/// The `SenderKeyMessage` of a group ciphertext (PC refuses any type but 4).
pub fn parse_envelope(envelope: &str) -> Result<Vec<u8>> {
    let raw = b64::decode(envelope).ok_or(Error::Malformed("group envelope base64"))?;
    match raw.split_first() {
        Some((&TYPE_GROUP, rest)) => Ok(rest.to_vec()),
        Some((&t, _)) => Err(Error::UnknownType(t)),
        None => Err(Error::Malformed("empty group envelope")),
    }
}

/// The name of a sender key (`SenderKeyName.toString()`): `g<group>::<uid>_<device>::<device>`.
pub fn sender_key_name(group: &str, uid: &str, device: u32) -> String {
    format!("g{group}::{uid}_{device}::{device}")
}

/// What we know of one E2EE group.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInfo {
    /// Member devices (`"<uid>_<device>"`) that have our current sender key.
    #[serde(default)]
    pub distributed: BTreeSet<String>,
}

zalo_redact::redacted_debug!(
    struct GroupInfo {}
);

/// `"<uid>_<device>"`.
pub fn member_device(uid: &str, device: u32) -> String {
    format!("{uid}_{device}")
}

impl E2eeStore {
    /// Our sender key in `group`, made when there is none (`sessionBuilder.create`).
    fn own_state<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        group: &str,
        uid: &str,
        device: u32,
    ) -> &mut SenderKeyState {
        let record = self
            .sender_keys
            .entry(sender_key_name(group, uid, device))
            .or_default();
        if record.current().is_none_or(|s| !s.is_own()) {
            record.add(SenderKeyState::generate(rng));
            self.groups
                .entry(group.to_owned())
                .or_default()
                .distributed
                .clear();
        }
        self.sender_keys
            .get_mut(&sender_key_name(group, uid, device))
            .and_then(SenderKeyRecord::current_mut)
            .expect("just made")
    }

    /// Our sender key distribution message for `group` (made if needed), for 561.
    pub fn own_distribution<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        group: &str,
        uid: &str,
        device: u32,
    ) -> Vec<u8> {
        self.own_state(rng, group, uid, device).distribution()
    }

    /// Encrypts one field for `group` with our sender key: the `base64(0x04 || …)` envelope.
    pub fn group_encrypt<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        group: &str,
        uid: &str,
        device: u32,
        plaintext: &[u8],
    ) -> Result<String> {
        let state = self.own_state(rng, group, uid, device);
        Ok(envelope(&state.encrypt(rng, plaintext)?))
    }

    /// Drops our sender key in `group`: the next send makes and distributes a new one
    /// (zalor does this when a member leaves or is removed, so they cannot read what comes
    /// next; PC keeps its key).
    pub fn reset_own_sender_key(&mut self, group: &str, uid: &str, device: u32) {
        self.sender_keys
            .remove(&sender_key_name(group, uid, device));
        if let Some(g) = self.groups.get_mut(group) {
            g.distributed.clear();
        }
    }

    /// Stores a member's sender key from a decrypted 561 (`processInitGroup`).
    pub fn process_distribution(
        &mut self,
        group: &str,
        uid: &str,
        device: u32,
        message: &[u8],
    ) -> Result<u32> {
        let state = SenderKeyState::from_distribution(message)?;
        let id = state.key_id;
        self.sender_keys
            .entry(sender_key_name(group, uid, device))
            .or_default()
            .add(state);
        self.groups.entry(group.to_owned()).or_default();
        Ok(id)
    }

    /// Decrypts a group ciphertext from `uid`'s `device`.
    pub fn group_decrypt(
        &mut self,
        group: &str,
        uid: &str,
        device: u32,
        envelope: &str,
    ) -> Result<Vec<u8>> {
        let message = parse_envelope(envelope)?;
        let name = sender_key_name(group, uid, device);
        let record = self
            .sender_keys
            .get_mut(&name)
            .ok_or_else(|| Error::NoSession(name.clone()))?;
        record.decrypt(&message)
    }

    /// Whether we hold a sender key of `uid`'s `device` in `group`.
    pub fn has_sender_key(&self, group: &str, uid: &str, device: u32) -> bool {
        self.sender_keys
            .get(&sender_key_name(group, uid, device))
            .is_some_and(|r| !r.is_empty())
    }

    /// Forgets the sender keys `uid`'s `device` sent us, in every group (548), and marks our
    /// key as not delivered to it.
    pub fn forget_sender_device(&mut self, uid: &str, device: u32) {
        let suffix = format!("::{uid}_{device}::{device}");
        self.sender_keys.retain(|k, _| !k.ends_with(&suffix));
        let member = member_device(uid, device);
        for g in self.groups.values_mut() {
            g.distributed.remove(&member);
        }
    }

    /// A member left `group`: forget the keys they sent (`removeMembers`).
    pub fn remove_group_member(&mut self, group: &str, uid: &str) {
        let prefix = format!("g{group}::{uid}_");
        self.sender_keys.retain(|k, _| !k.starts_with(&prefix));
        if let Some(g) = self.groups.get_mut(group) {
            let p = format!("{uid}_");
            g.distributed.retain(|d| !d.starts_with(&p));
        }
    }

    /// We left `group` or it was downgraded: forget everything about it.
    pub fn forget_group(&mut self, group: &str) {
        let prefix = format!("g{group}::");
        self.sender_keys.retain(|k, _| !k.starts_with(&prefix));
        self.groups.remove(group);
    }

    /// Whether `group` is known as an E2EE group.
    pub fn is_group(&self, group: &str) -> bool {
        self.groups.contains_key(group)
    }

    /// Marks `group` as E2EE (group list, a 561 or a 552 message).
    pub fn learn_group(&mut self, group: &str) -> bool {
        if self.groups.contains_key(group) {
            return false;
        }
        self.groups.insert(group.to_owned(), GroupInfo::default());
        true
    }

    /// The E2EE groups.
    pub fn groups(&self) -> &BTreeMap<String, GroupInfo> {
        &self.groups
    }

    /// Notes that `member` (`"<uid>_<device>"`) got our current key in `group`.
    pub fn mark_distributed(&mut self, group: &str, member: String) {
        self.groups
            .entry(group.to_owned())
            .or_default()
            .distributed
            .insert(member);
    }

    /// Whether `member` has our current key in `group`.
    pub fn is_distributed(&self, group: &str, member: &str) -> bool {
        self.groups
            .get(group)
            .is_some_and(|g| g.distributed.contains(member))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn sender_key_round_trip_out_of_order() {
        let mut alice = SenderKeyState::generate(&mut OsRng);
        let dist = alice.distribution();
        assert_eq!(dist[0], 0x33);
        let mut bob = SenderKeyState::from_distribution(&dist).unwrap();
        let m0 = alice.encrypt(&mut OsRng, b"zero").unwrap();
        let m1 = alice.encrypt(&mut OsRng, b"one").unwrap();
        let m2 = alice.encrypt(&mut OsRng, b"two").unwrap();
        assert_eq!(bob.decrypt(&m2).unwrap(), b"two");
        assert_eq!(bob.decrypt(&m0).unwrap(), b"zero");
        assert_eq!(bob.decrypt(&m1).unwrap(), b"one");
        assert_eq!(bob.decrypt(&m1).unwrap_err(), Error::DuplicateMessage(1));
        let mut forged = alice.encrypt(&mut OsRng, b"x").unwrap();
        let last = forged.len() - 1;
        forged[last] ^= 0x01;
        assert_eq!(bob.decrypt(&forged).unwrap_err(), Error::BadSignature);
    }

    #[test]
    fn records_keep_five_states_and_pick_by_key_id() {
        let mut senders: Vec<SenderKeyState> = (0..6)
            .map(|_| SenderKeyState::generate(&mut OsRng))
            .collect();
        let mut record = SenderKeyRecord::default();
        for s in &senders {
            record.add(SenderKeyState::from_distribution(&s.distribution()).unwrap());
        }
        assert_eq!(record.states.len(), MAX_STATES);
        // The oldest was dropped.
        let m = senders[0].encrypt(&mut OsRng, b"old").unwrap();
        assert!(record.decrypt(&m).is_err());
        let m = senders[3].encrypt(&mut OsRng, b"mid").unwrap();
        assert_eq!(record.decrypt(&m).unwrap(), b"mid");
    }

    #[test]
    fn store_group_flow() {
        let mut a = E2eeStore::default();
        let mut b = E2eeStore::default();
        let dist = a.own_distribution(&mut OsRng, "42", "1", 2);
        a.mark_distributed("42", member_device("9", 0));
        assert!(a.is_distributed("42", "9_0"));
        b.process_distribution("42", "1", 2, &dist).unwrap();
        assert!(b.is_group("42") && b.has_sender_key("42", "1", 2));
        let env = a
            .group_encrypt(&mut OsRng, "42", "1", 2, b"hi all")
            .unwrap();
        assert_eq!(b.group_decrypt("42", "1", 2, &env).unwrap(), b"hi all");
        assert!(b.group_decrypt("42", "1", 0, &env).is_err());
        // A re-key: new state, distribution list cleared, old key still readable by b.
        a.reset_own_sender_key("42", "1", 2);
        assert!(!a.is_distributed("42", "9_0"));
        let dist2 = a.own_distribution(&mut OsRng, "42", "1", 2);
        assert_ne!(dist, dist2);
        let env2 = a
            .group_encrypt(&mut OsRng, "42", "1", 2, b"new key")
            .unwrap();
        assert!(b.group_decrypt("42", "1", 2, &env2).is_err());
        b.process_distribution("42", "1", 2, &dist2).unwrap();
        assert_eq!(b.group_decrypt("42", "1", 2, &env2).unwrap(), b"new key");
        b.forget_sender_device("1", 2);
        assert!(!b.has_sender_key("42", "1", 2));
        assert_eq!(
            parse_envelope(&b64::encode(&[3, 1, 2])).unwrap_err(),
            Error::UnknownType(3)
        );
    }
    /// A member chooses the iteration of the chain they hand out: the last one must be refused,
    /// not overflow the counter.
    #[test]
    fn the_last_iteration_is_refused() {
        let mut theirs = SenderKeyState::own(7, u32::MAX, [1; 32], &KeyPair::generate(&mut OsRng));
        let mut ours = SenderKeyState::from_distribution(&theirs.distribution()).unwrap();
        let mut message = vec![VERSION_BYTE];
        message.extend(prost::Message::encode_to_vec(&SenderKeyMessageProto {
            id: Some(7),
            iteration: Some(u32::MAX),
            ciphertext: Some(vec![0; 16]),
        }));
        let key = PrivateKey::from_bytes(&theirs.signing_private.take().unwrap()).unwrap();
        let signature = key.sign(&mut OsRng, &[&message]);
        message.extend_from_slice(&signature);
        assert!(matches!(
            ours.decrypt(&message),
            Err(Error::TooFarInFuture { .. })
        ));
    }
}
