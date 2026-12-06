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

use rand_core::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey};

use crate::{Error, Result, b64};

/// One-time prekeys per upload (`_genBatchOPKeys(t, 20)`).
pub const PREKEY_BATCH: u32 = 20;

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
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignedPreKey {
    pub id: u32,
    pub pair: StoredKeyPair,
    #[serde(with = "b64")]
    pub signature: Vec<u8>,
    /// Creation time (ms).
    pub ts: i64,
}

/// One one-time prekey.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OneTimePreKey {
    pub id: u32,
    pub pair: StoredKeyPair,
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
        };
        me.add_prekeys(rng, PREKEY_BATCH);
        me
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

    pub fn signed_prekey(&self, id: u32) -> Option<&SignedPreKey> {
        (self.signed_prekey.id == id).then_some(&self.signed_prekey)
    }

    pub fn prekey(&self, id: u32) -> Option<&OneTimePreKey> {
        self.prekeys.iter().find(|k| k.id == id)
    }

    /// Drops a one-time prekey once a session was built from it.
    pub fn remove_prekey(&mut self, id: u32) {
        self.prekeys.retain(|k| k.id != id);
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
#[derive(Clone, Debug, PartialEq, Eq)]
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
    fn stored_identity_round_trips_through_json() {
        let me = LocalIdentity::generate(&mut OsRng, 2, 5);
        let json = serde_json::to_string(&me).unwrap();
        let back: LocalIdentity = serde_json::from_str(&json).unwrap();
        assert_eq!(back.identity_public(), me.identity_public());
        assert_eq!(back.bundle().unwrap(), me.bundle().unwrap());
    }
}
