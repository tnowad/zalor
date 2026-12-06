//! Sender keys, the group half of Zalo E2EE (`docs/re/e2ee.md` §9).
//!
//! Zalo PC implements libsignal's group cipher in its own bundle code with
//! the info string `ZaloGroup`:
//! - chain: `seed' = HMAC(seed, 0x02)`, message seed `HMAC(seed, 0x01)`;
//! - message keys: `HKDF(seed, 0^32, "ZaloGroup")` to 48 bytes = IV (16) ||
//!   AES-256 key (32); AES-256-CBC/PKCS#7;
//! - `SenderKeyMessage` = `0x33 || proto{id, iteration, ciphertext} ||
//!   XEdDSA signature (64)` by the sender's signing key over the first part.
//!
//! The distribution of sender keys (561 `INIT_SESSION_GROUP`, pairwise
//! encrypted) and the group send/receive flow are documented but not wired
//! into zalor yet; this module is the cipher only.

use aes::Aes256;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hkdf::Hkdf;
use rand_core::{CryptoRng, RngCore};
use sha2::Sha256;
use zalo_sync::keys::{KeyPair, PublicKey, SIGNATURE_LEN};

use crate::kdf::{INFO_GROUP, chain_step};
use crate::wire::{
    SenderKeyDistributionMessageProto, SenderKeyMessageProto, VERSION_BYTE, check_version,
};
use crate::{Error, Result};

/// Message keys a receiving state keeps for skipped iterations.
pub const MAX_SENDER_MESSAGE_KEYS: usize = 2000;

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

/// One sender's chain (`SenderKeyState`).
#[derive(Clone)]
pub struct SenderKeyState {
    pub key_id: u32,
    pub iteration: u32,
    chain_key: [u8; 32],
    signing_public: PublicKey,
    signing_private: Option<KeyPair>,
    /// Skipped message seeds by iteration.
    skipped: Vec<(u32, [u8; 32])>,
}

impl SenderKeyState {
    /// A new own state: random id, chain key and signing key (`create`).
    pub fn generate<R: RngCore + CryptoRng>(rng: &mut R) -> Self {
        let mut chain_key = [0u8; 32];
        rng.fill_bytes(&mut chain_key);
        let key_id = rng.next_u32() & 0x7FFF_FFFF;
        let signing = KeyPair::generate(rng);
        Self {
            key_id,
            iteration: 0,
            chain_key,
            signing_public: signing.public,
            signing_private: Some(signing),
            skipped: Vec::new(),
        }
    }

    /// The `SenderKeyDistributionMessage` proto for this state (sent to each
    /// member over the pairwise sessions).
    pub fn distribution(&self) -> Vec<u8> {
        prost::Message::encode_to_vec(&SenderKeyDistributionMessageProto {
            id: Some(self.key_id),
            iteration: Some(self.iteration),
            chain_key: Some(self.chain_key.to_vec()),
            signing_key: Some(self.signing_public.to_bytes().to_vec()),
        })
    }

    /// A receiving state from a member's distribution message.
    pub fn from_distribution(proto: &[u8]) -> Result<Self> {
        let m = <SenderKeyDistributionMessageProto as prost::Message>::decode(proto)
            .map_err(|_| Error::Malformed("SenderKeyDistributionMessage"))?;
        let chain_key: [u8; 32] = m
            .chain_key
            .and_then(|k| k.try_into().ok())
            .ok_or(Error::Malformed("chainKey"))?;
        Ok(Self {
            key_id: m.id.ok_or(Error::Malformed("id"))?,
            iteration: m.iteration.unwrap_or(0),
            chain_key,
            signing_public: PublicKey::from_bytes(
                &m.signing_key.ok_or(Error::Malformed("signingKey"))?,
            )?,
            signing_private: None,
            skipped: Vec::new(),
        })
    }

    /// Encrypts with the current iteration and advances the chain. Needs the
    /// signing key (own state only); `rng` feeds the `XEdDSA` signature.
    pub fn encrypt<R: RngCore + CryptoRng>(
        &mut self,
        rng: &mut R,
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let signing = self.signing_private.clone().ok_or(Error::NoIdentity)?;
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
        let sig = signing.private.sign(rng, &[&out]);
        out.extend_from_slice(&sig);
        self.chain_key = next;
        self.iteration += 1;
        Ok(out)
    }

    /// Decrypts a `SenderKeyMessage` of this sender. The signature is checked
    /// over `version || proto`. (Zalo PC's own check slices one byte too many
    /// and reads libsignal's "failed" flag the wrong way round, so it accepts
    /// any signature; correct senders verify here.)
    pub fn decrypt(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        if message.len() < 1 + SIGNATURE_LEN {
            return Err(Error::Malformed("SenderKeyMessage"));
        }
        check_version(message[0])?;
        let (signed, sig) = message.split_at(message.len() - SIGNATURE_LEN);
        if !self.signing_public.verify(&[signed], sig) {
            return Err(Error::BadMac);
        }
        let m = <SenderKeyMessageProto as prost::Message>::decode(&signed[1..])
            .map_err(|_| Error::Malformed("SenderKeyMessage protobuf"))?;
        if m.id != Some(self.key_id) {
            return Err(Error::NoSession(format!("sender key {:?}", m.id)));
        }
        let iteration = m.iteration.ok_or(Error::Malformed("iteration"))?;
        let seed = self.seed_for(iteration)?;
        let (iv, key) = message_keys(&seed);
        cbc::Decryptor::<Aes256>::new((&key).into(), (&iv).into())
            .decrypt_padded_vec::<Pkcs7>(&m.ciphertext.ok_or(Error::Malformed("ciphertext"))?)
            .map_err(|_| Error::BadPadding)
    }

    fn seed_for(&mut self, iteration: u32) -> Result<[u8; 32]> {
        if iteration < self.iteration {
            let i = self
                .skipped
                .iter()
                .position(|(n, _)| *n == iteration)
                .ok_or(Error::DuplicateMessage(iteration))?;
            return Ok(self.skipped.remove(i).1);
        }
        if (iteration - self.iteration) as usize > MAX_SENDER_MESSAGE_KEYS {
            return Err(Error::TooFarInFuture {
                counter: iteration,
                max: MAX_SENDER_MESSAGE_KEYS as u32,
            });
        }
        while self.iteration < iteration {
            let (seed, next) = chain_step(&self.chain_key);
            self.skipped.push((self.iteration, seed));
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

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn sender_key_round_trip_out_of_order() {
        let mut alice = SenderKeyState::generate(&mut OsRng);
        let mut bob = SenderKeyState::from_distribution(&alice.distribution()).unwrap();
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
        assert!(bob.decrypt(&forged).is_err());
    }
}
