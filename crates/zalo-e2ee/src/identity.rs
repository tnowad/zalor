//! A device's keys and a peer's prekey bundle (`docs/re/e2ee.md` §2).
//!
//! Zalo PC (`_generatePreKeyBundleAsync`):
//! - registration id: 14 random bits (`16383 & u16`), sent as `iKey.id`;
//! - signed prekey id: registration id + 1, signature = `XEdDSA(identity,
//!   0x05 || spk.u)`;
//! - 20 one-time prekeys with ids registration id + 3 ..= + 22 (refills
//!   continue the count);
//! - identity key: `createKeyPair(SHA-256("<uid>:<deviceId>"))`, a key anyone
//!   who knows the uid can recompute. zalor draws a random identity instead
//!   (peers do not check identities, so this interoperates);
//!   [`zalo_pc_identity`] reproduces Zalo's for tests and comparison.
//!
//! Lifecycle (`docs/re/e2ee.md` §2.4), as Zalo PC runs it:
//! - the server asks for keys with 549 `REQUEST_PREKEYS`: `type` 1 = 20 more
//!   one-time prekeys (542 `SUBMIT_PREKEYS`), `type` 2 = a whole new bundle
//!   (540, new registration id, signed prekey and one-time prekeys; PC
//!   ignores a type 2 that comes from the offline queue);
//! - the signed prekey is **not** rotated on a timer: `generateSignedPreKey`
//!   is only called when a new bundle is made. zalor does the same (a
//!   rotation needs a 540, which changes the registration id and makes every
//!   peer rebuild its sessions);
//! - zalor also refills on its own when fewer than [`PREKEY_LOW_WATER`]
//!   unused one-time prekeys are left locally (the server cannot have more
//!   than we have, since it hands out only what we uploaded);
//! - the keys of the previous bundles stay for a while ([`MAX_RETIRED`]) so
//!   prekey messages already on their way can still be read.

use rand_core::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey};

use crate::{Error, Result, b64};

/// One-time prekeys per upload (`_genBatchOPKeys(t, 20)`).
pub const PREKEY_BATCH: u32 = 20;
/// Fewer unused one-time prekeys than this: upload a batch without waiting for 549.
pub const PREKEY_LOW_WATER: usize = 5;
/// Unused one-time prekeys kept at most (the oldest go first). The server hands
/// keys out without telling us, so unused ones pile up over refills.
pub const MAX_STORED_PREKEYS: usize = 400;
/// Previous bundles kept for prekey messages sent before a renewal.
pub const MAX_RETIRED: usize = 2;

/// 549 `REQUEST_PREKEYS` `sessionData.type` (`RequestKeys` in the bundle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrekeyRequest {
    /// 1: upload more one-time prekeys.
    OneTimeKeys,
    /// 2: upload a whole new bundle.
    Bundle,
}

impl PrekeyRequest {
    pub fn from_type(kind: i64) -> Option<Self> {
        match kind {
            1 => Some(Self::OneTimeKeys),
            2 => Some(Self::Bundle),
            _ => None,
        }
    }
}

/// What to send after a 549, or after a decrypt used up a one-time prekey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrekeyAction {
    /// 542 `SUBMIT_PREKEYS` with these new keys (already stored).
    Submit(Vec<u32>),
    /// Make a new bundle ([`LocalIdentity::renew`]) and send it with 540.
    Renew,
    /// Nothing to do.
    None,
}

/// A key pair as stored (`pub` is `0x05 || u`).
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredKeyPair {
    #[serde(with = "b64")]
    public: Vec<u8>,
    #[serde(with = "b64::key32")]
    private: [u8; 32],
}

impl StoredKeyPair {
    pub fn from_pair(k: &KeyPair) -> Self {
        Self {
            public: k.public.to_bytes().to_vec(),
            private: k.private.to_bytes(),
        }
    }

    pub fn pair(&self) -> Result<KeyPair> {
        Ok(KeyPair::from_private(PrivateKey::from_bytes(
            &self.private,
        )?))
    }

    /// `0x05 || u`.
    pub fn public(&self) -> &[u8] {
        &self.public
    }
}

impl Drop for StoredKeyPair {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.private);
    }
}

impl std::fmt::Debug for StoredKeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StoredKeyPair(..)")
    }
}

/// The signed prekey.
#[derive(Clone, Serialize, Deserialize)]
pub struct SignedPreKey {
    pub id: u32,
    pub pair: StoredKeyPair,
    #[serde(with = "b64")]
    pub signature: Vec<u8>,
    /// Creation time (ms).
    pub ts: i64,
}

zalo_redact::redacted_debug!(struct SignedPreKey { id, ts });

/// One one-time prekey.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OneTimePreKey {
    pub id: u32,
    pub pair: StoredKeyPair,
}

/// The keys of a previous bundle, kept after a renewal.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetiredBundle {
    pub registration_id: u32,
    pub signed_prekey: SignedPreKey,
    pub prekeys: Vec<OneTimePreKey>,
    /// When it was replaced (ms).
    pub retired_at: i64,
}

/// This device's E2EE identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalIdentity {
    /// The Zalo device id (`2` for PC).
    pub device_id: u32,
    pub registration_id: u32,
    pub identity: StoredKeyPair,
    pub signed_prekey: SignedPreKey,
    pub prekeys: Vec<OneTimePreKey>,
    /// Id of the next one-time prekey.
    pub next_prekey_id: u32,
    /// Whether the server confirmed the bundle (540 answered without error).
    #[serde(default)]
    pub registered: bool,
    /// Previous bundles, newest last.
    #[serde(default)]
    pub retired: Vec<RetiredBundle>,
}

impl LocalIdentity {
    /// A new identity with a random identity key, a signed prekey and
    /// [`PREKEY_BATCH`] one-time prekeys, numbered as Zalo PC numbers them.
    pub fn generate<R: RngCore + CryptoRng>(rng: &mut R, device_id: u32, now_ms: i64) -> Self {
        let identity = KeyPair::generate(rng);
        Self::with_identity(rng, device_id, &identity, now_ms)
    }

    /// [`Self::generate`] with a given identity key.
    pub fn with_identity<R: RngCore + CryptoRng>(
        rng: &mut R,
        device_id: u32,
        identity: &KeyPair,
        now_ms: i64,
    ) -> Self {
        let registration_id = registration_id(rng);
        let spk = KeyPair::generate(rng);
        let signature = identity
            .private
            .sign(rng, &[&spk.public.to_bytes()])
            .to_vec();
        let mut me = Self {
            device_id,
            registration_id,
            identity: StoredKeyPair::from_pair(identity),
            signed_prekey: SignedPreKey {
                id: registration_id + 1,
                pair: StoredKeyPair::from_pair(&spk),
                signature,
                ts: now_ms,
            },
            prekeys: Vec::new(),
            next_prekey_id: registration_id + 3,
            registered: false,
            retired: Vec::new(),
        };
        me.add_prekeys(rng, PREKEY_BATCH);
        me
    }

    /// A new bundle for the same identity key (`submitNewBundle`: PC re-derives the same
    /// identity and draws a new registration id): new registration id, signed prekey and
    /// [`PREKEY_BATCH`] one-time prekeys. The old keys are kept in [`Self::retired`];
    /// `registered` is false until the server accepts the new bundle.
    pub fn renew<R: RngCore + CryptoRng>(&mut self, rng: &mut R, now_ms: i64) -> Result<()> {
        let identity = self.identity_pair()?;
        let taken = |n: &Self| {
            n.registration_id == self.registration_id
                || self.retired.iter().any(|r| {
                    r.signed_prekey.id == n.signed_prekey.id
                        || r.registration_id == n.registration_id
                })
        };
        let mut new = Self::with_identity(rng, self.device_id, &identity, now_ms);
        while taken(&new) {
            new = Self::with_identity(rng, self.device_id, &identity, now_ms);
        }
        let old = std::mem::replace(self, new);
        let mut retired = old.retired.clone();
        retired.push(RetiredBundle {
            registration_id: old.registration_id,
            signed_prekey: old.signed_prekey.clone(),
            prekeys: old.prekeys.clone(),
            retired_at: now_ms,
        });
        let excess = retired.len().saturating_sub(MAX_RETIRED);
        retired.drain(..excess);
        self.retired = retired;
        Ok(())
    }

    /// The answer to a 549 (`handleRequestPrekeys`): one-time prekeys are added (and must
    /// then go out with 542); a bundle request asks for [`Self::renew`] unless it came from
    /// the offline queue (PC skips those: start-up already compares the key id, 564).
    pub fn on_request<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        request: Option<PrekeyRequest>,
        from_offline: bool,
    ) -> PrekeyAction {
        match request {
            Some(PrekeyRequest::OneTimeKeys) => PrekeyAction::Submit(self.refill(rng)),
            Some(PrekeyRequest::Bundle) if !from_offline => PrekeyAction::Renew,
            _ => PrekeyAction::None,
        }
    }

    /// After a prekey message used up a one-time prekey: a batch when few are left.
    pub fn after_use<R: RngCore + CryptoRng>(&mut self, rng: &mut R) -> PrekeyAction {
        if self.registered && self.prekeys.len() < PREKEY_LOW_WATER {
            PrekeyAction::Submit(self.refill(rng))
        } else {
            PrekeyAction::None
        }
    }

    /// Adds a batch of one-time prekeys, drops the oldest beyond
    /// [`MAX_STORED_PREKEYS`], and returns the new ids.
    pub fn refill<R: RngCore + CryptoRng>(&mut self, rng: &mut R) -> Vec<u32> {
        let new: Vec<u32> = self
            .add_prekeys(rng, PREKEY_BATCH)
            .iter()
            .map(|k| k.id)
            .collect();
        let excess = self.prekeys.len().saturating_sub(MAX_STORED_PREKEYS);
        self.prekeys.drain(..excess);
        new
    }

    /// The stored one-time prekeys with these ids (for the 542 body).
    pub fn prekeys_by_id(&self, ids: &[u32]) -> Vec<OneTimePreKey> {
        self.prekeys
            .iter()
            .filter(|k| ids.contains(&k.id))
            .cloned()
            .collect()
    }

    /// Adds `n` one-time prekeys and returns them (for 542 `SUBMIT_PREKEYS`).
    pub fn add_prekeys<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        n: u32,
    ) -> Vec<OneTimePreKey> {
        let mut new = Vec::new();
        for _ in 0..n {
            let k = OneTimePreKey {
                id: self.next_prekey_id,
                pair: StoredKeyPair::from_pair(&KeyPair::generate(rng)),
            };
            self.next_prekey_id += 1;
            new.push(k.clone());
            self.prekeys.push(k);
        }
        new
    }

    pub fn identity_pair(&self) -> Result<KeyPair> {
        self.identity.pair()
    }

    /// `0x05 || u` of the identity key.
    pub fn identity_public(&self) -> &[u8] {
        self.identity.public()
    }

    /// The current signed prekey, or a retired one with this id.
    pub fn signed_prekey(&self, id: u32) -> Option<&SignedPreKey> {
        if self.signed_prekey.id == id {
            return Some(&self.signed_prekey);
        }
        self.retired
            .iter()
            .rev()
            .map(|r| &r.signed_prekey)
            .find(|k| k.id == id)
    }

    /// A one-time prekey of the current bundle.
    pub fn prekey(&self, id: u32) -> Option<&OneTimePreKey> {
        self.prekeys.iter().find(|k| k.id == id)
    }

    /// The one-time prekey `id` of the bundle whose signed prekey is `signed_id` (ids of
    /// different bundles can repeat).
    pub fn prekey_for(&self, signed_id: u32, id: u32) -> Option<&OneTimePreKey> {
        if self.signed_prekey.id == signed_id {
            return self.prekey(id);
        }
        self.retired
            .iter()
            .rev()
            .find(|r| r.signed_prekey.id == signed_id)
            .and_then(|r| r.prekeys.iter().find(|k| k.id == id))
    }

    /// Drops a one-time prekey of the current bundle.
    pub fn remove_prekey(&mut self, id: u32) {
        self.prekeys.retain(|k| k.id != id);
    }

    /// Drops a one-time prekey once a session was built from it.
    pub fn remove_prekey_for(&mut self, signed_id: u32, id: u32) {
        if self.signed_prekey.id == signed_id {
            return self.remove_prekey(id);
        }
        for r in &mut self.retired {
            if r.signed_prekey.id == signed_id {
                r.prekeys.retain(|k| k.id != id);
            }
        }
    }

    /// This device's bundle, as a peer would receive it.
    pub fn bundle(&self) -> Result<PreKeyBundle> {
        Ok(PreKeyBundle {
            device_id: self.device_id,
            registration_id: self.registration_id,
            identity_key: PublicKey::from_bytes(self.identity.public())?,
            signed_prekey_id: self.signed_prekey.id,
            signed_prekey: PublicKey::from_bytes(self.signed_prekey.pair.public())?,
            signature: self.signed_prekey.signature.clone(),
            prekey: self
                .prekeys
                .first()
                .map(|k| Ok::<_, Error>((k.id, PublicKey::from_bytes(k.pair.public())?)))
                .transpose()?,
        })
    }
}

/// 14 random bits, never 0 (Zalo treats 0 as "no registration id").
fn registration_id<R: RngCore>(rng: &mut R) -> u32 {
    loop {
        let mut b = [0u8; 2];
        rng.fill_bytes(&mut b);
        let id = u32::from(u16::from_le_bytes(b) & 0x3FFF);
        if id != 0 {
            return id;
        }
    }
}

/// Zalo PC's identity key for `uid` on `device`: the private key is
/// `SHA-256("<uid>:<device>")`, clamped (`_generateIdentityAsync`).
pub fn zalo_pc_identity(uid: &str, device: u32) -> KeyPair {
    let seed = Sha256::digest(format!("{uid}:{device}").as_bytes());
    KeyPair::from_private(PrivateKey::from_bytes(&seed).expect("32 bytes"))
}

/// A peer device's prekey bundle (one item of a 541 `GET_BUNDLE` answer).
#[derive(Clone, PartialEq, Eq)]
pub struct PreKeyBundle {
    pub device_id: u32,
    /// `iKey.id`.
    pub registration_id: u32,
    /// `iKey.key`.
    pub identity_key: PublicKey,
    /// `spKey.id`.
    pub signed_prekey_id: u32,
    /// `spKey.key`.
    pub signed_prekey: PublicKey,
    /// `signature`.
    pub signature: Vec<u8>,
    /// `opKeys[0]`, when the server had one left.
    pub prekey: Option<(u32, PublicKey)>,
}

zalo_redact::redacted_debug!(struct PreKeyBundle { device_id, registration_id });

impl PreKeyBundle {
    /// Whether the signed prekey carries the identity's signature.
    pub fn verify(&self) -> bool {
        self.identity_key
            .verify(&[&self.signed_prekey.to_bytes()], &self.signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn generated_identity_follows_zalo_numbering() {
        let me = LocalIdentity::generate(&mut OsRng, 2, 0);
        assert!((1..=0x3FFF).contains(&me.registration_id));
        assert_eq!(me.signed_prekey.id, me.registration_id + 1);
        assert_eq!(me.prekeys.len(), 20);
        assert_eq!(me.prekeys[0].id, me.registration_id + 3);
        assert_eq!(me.prekeys[19].id, me.registration_id + 22);
        assert!(me.bundle().unwrap().verify());
    }

    #[test]
    fn prekey_requests_follow_pc() {
        let mut me = LocalIdentity::generate(&mut OsRng, 2, 0);
        let first = me.registration_id + 3;
        // 549 type 1: 20 more, numbered on.
        let action = me.on_request(&mut OsRng, PrekeyRequest::from_type(1), false);
        let PrekeyAction::Submit(ids) = action else {
            panic!("expected a 542, got {action:?}")
        };
        assert_eq!(ids, (first + 20..first + 40).collect::<Vec<_>>());
        assert_eq!(me.prekeys.len(), 40);
        assert_eq!(me.prekeys_by_id(&ids).len(), 20);
        // Type 1 from the offline queue too.
        assert!(matches!(
            me.on_request(&mut OsRng, Some(PrekeyRequest::OneTimeKeys), true),
            PrekeyAction::Submit(_)
        ));
        // Type 2: a new bundle, but not from the offline queue.
        assert_eq!(
            me.on_request(&mut OsRng, Some(PrekeyRequest::Bundle), false),
            PrekeyAction::Renew
        );
        assert_eq!(
            me.on_request(&mut OsRng, Some(PrekeyRequest::Bundle), true),
            PrekeyAction::None
        );
        assert_eq!(
            me.on_request(&mut OsRng, PrekeyRequest::from_type(7), false),
            PrekeyAction::None
        );
    }

    #[test]
    fn stored_prekeys_are_capped() {
        let mut me = LocalIdentity::generate(&mut OsRng, 2, 0);
        for _ in 0..30 {
            me.refill(&mut OsRng);
        }
        assert_eq!(me.prekeys.len(), MAX_STORED_PREKEYS);
        // The newest stay.
        assert_eq!(me.prekeys.last().unwrap().id, me.next_prekey_id - 1);
    }

    #[test]
    fn low_water_refill_only_when_registered() {
        let mut me = LocalIdentity::generate(&mut OsRng, 2, 0);
        me.prekeys.truncate(PREKEY_LOW_WATER - 1);
        assert_eq!(me.after_use(&mut OsRng), PrekeyAction::None);
        me.registered = true;
        let PrekeyAction::Submit(ids) = me.after_use(&mut OsRng) else {
            panic!("expected a refill")
        };
        assert_eq!(ids.len(), PREKEY_BATCH as usize);
        assert_eq!(me.after_use(&mut OsRng), PrekeyAction::None);
    }

    #[test]
    fn renewal_keeps_the_identity_and_the_old_keys() {
        let mut me = LocalIdentity::generate(&mut OsRng, 2, 0);
        me.registered = true;
        let ik = me.identity_public().to_vec();
        let (old_reg, old_spk, first_prekey) =
            (me.registration_id, me.signed_prekey.id, me.prekeys[0].id);
        me.renew(&mut OsRng, 10).unwrap();
        assert_eq!(me.identity_public(), ik.as_slice());
        assert_ne!(me.registration_id, old_reg);
        assert_eq!(me.signed_prekey.id, me.registration_id + 1);
        assert!(!me.registered);
        assert_eq!(me.prekeys.len(), PREKEY_BATCH as usize);
        assert!(me.bundle().unwrap().verify());
        // A prekey message for the old bundle still finds its keys.
        assert!(me.signed_prekey(old_spk).is_some());
        assert!(me.prekey_for(old_spk, first_prekey).is_some());
        me.remove_prekey_for(old_spk, first_prekey);
        assert!(me.prekey_for(old_spk, first_prekey).is_none());
        for i in 0..5 {
            me.renew(&mut OsRng, 20 + i).unwrap();
        }
        assert_eq!(me.retired.len(), MAX_RETIRED);
        assert!(me.signed_prekey(old_spk).is_none());
    }

    #[test]
    fn stored_identity_round_trips_through_json() {
        let me = LocalIdentity::generate(&mut OsRng, 2, 5);
        let json = serde_json::to_string(&me).unwrap();
        let back: LocalIdentity = serde_json::from_str(&json).unwrap();
        assert_eq!(back.identity_public(), me.identity_public());
        assert_eq!(back.bundle().unwrap(), me.bundle().unwrap());
    }
}
