//! Curve25519 identity keys as Zalo serialises them.
//!
//! Zalo's wasm exports call these "Ed25519" (`zprotoEd25519*`), but the keys
//! are Montgomery (X25519) keys in the libsignal layout:
//!
//! - public key: `0x05 || u` (33 bytes), where `0x05` is the `Djb` type tag
//!   (`CurveError: bad key length <31> for key with type <Djb>`). Extra trailing
//!   bytes after the 33rd are ignored, as the wasm does;
//! - private key: the 32-byte clamped X25519 scalar, untagged.
//!
//! Agreement is plain X25519. Signatures are `XEdDSA` in the variant libsignal
//! uses: an Ed25519-style signature `R || s` (SHA-512) made with the Edwards
//! form of the Montgomery key, where the sign bit of that Edwards key is carried
//! in the top bit of byte 63 (the bit `s < 2^253` leaves free) instead of the
//! key being negated to sign bit 0. Verification recovers the Edwards key from
//! `u` and that bit. Both conventions were checked against wasm signatures:
//! only this one verifies all of them.

use curve25519_dalek::constants::ED25519_BASEPOINT_TABLE;
use curve25519_dalek::edwards::EdwardsPoint;
use curve25519_dalek::montgomery::MontgomeryPoint;
use curve25519_dalek::scalar::Scalar;
use rand_core::{CryptoRng, RngCore};
use sha2::{Digest, Sha512};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{Error, Result};

/// Type tag of a Curve25519 (`Djb`) public key.
pub const DJB_TYPE: u8 = 0x05;
/// Length of a serialised public key (`type || u`).
pub const PUBLIC_KEY_LEN: usize = 33;
/// Length of a private key.
pub const PRIVATE_KEY_LEN: usize = 32;
/// Length of an `XEdDSA` signature.
pub const SIGNATURE_LEN: usize = 64;

/// A type-tagged Curve25519 public key.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    /// Parses `0x05 || u`. Bytes after the 33rd are ignored, like the wasm.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let (&ty, rest) = bytes.split_first().ok_or(Error::NoKeyType)?;
        if ty != DJB_TYPE {
            return Err(Error::BadKeyType(ty));
        }
        let u: [u8; 32] = rest
            .get(..32)
            .and_then(|s| s.try_into().ok())
            .ok_or(Error::BadKeyLength(bytes.len()))?;
        Ok(Self(u))
    }

    /// Wraps a raw Montgomery `u` coordinate.
    pub fn from_montgomery(u: [u8; 32]) -> Self {
        Self(u)
    }

    /// The serialised form `0x05 || u`.
    pub fn to_bytes(&self) -> [u8; PUBLIC_KEY_LEN] {
        let mut out = [0u8; PUBLIC_KEY_LEN];
        out[0] = DJB_TYPE;
        out[1..].copy_from_slice(&self.0);
        out
    }

    /// The raw Montgomery `u` coordinate, without the type tag.
    pub fn as_montgomery(&self) -> &[u8; 32] {
        &self.0
    }

    /// Verifies an `XEdDSA` signature over the concatenation of `message`.
    pub fn verify(&self, message: &[&[u8]], signature: &[u8]) -> bool {
        let Ok(signature) = <&[u8; SIGNATURE_LEN]>::try_from(signature) else {
            return false;
        };
        xeddsa_verify(&self.0, message, signature)
    }
}

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey(05")?;
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        write!(f, ")")
    }
}

/// A Curve25519 private key (clamped scalar).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct PrivateKey([u8; 32]);

impl PrivateKey {
    /// Parses a 32-byte private key and clamps it.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let raw: [u8; 32] = bytes
            .try_into()
            .map_err(|_| Error::BadKeyLength(bytes.len()))?;
        Ok(Self(clamp(raw)))
    }

    /// Draws a fresh private key from `rng`.
    pub fn generate<R: RngCore + CryptoRng>(rng: &mut R) -> Self {
        let mut raw = [0u8; 32];
        rng.fill_bytes(&mut raw);
        let key = Self(clamp(raw));
        raw.zeroize();
        key
    }

    /// The 32 key bytes, as stored by Zalo.
    pub fn to_bytes(&self) -> [u8; PRIVATE_KEY_LEN] {
        self.0
    }

    /// The matching public key.
    pub fn public_key(&self) -> PublicKey {
        let secret = x25519_dalek::StaticSecret::from(self.0);
        PublicKey(x25519_dalek::PublicKey::from(&secret).to_bytes())
    }

    /// X25519 agreement (`zprotoEd25519CalculateAgreement`).
    pub fn agree(&self, their: &PublicKey) -> [u8; 32] {
        let secret = x25519_dalek::StaticSecret::from(self.0);
        secret
            .diffie_hellman(&x25519_dalek::PublicKey::from(their.0))
            .to_bytes()
    }

    /// `XEdDSA` signature over the concatenation of `message`
    /// (`zprotoEd25519CalculateSignature`). Draws 64 bytes from `rng`.
    pub fn sign<R: RngCore + CryptoRng>(
        &self,
        rng: &mut R,
        message: &[&[u8]],
    ) -> [u8; SIGNATURE_LEN] {
        let mut z = [0u8; 64];
        rng.fill_bytes(&mut z);
        let sig = xeddsa_sign(&self.0, message, &z);
        z.zeroize();
        sig
    }
}

impl std::fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrivateKey(..)")
    }
}

/// A private key with its public key.
#[derive(Clone)]
pub struct KeyPair {
    /// Public half.
    pub public: PublicKey,
    /// Private half.
    pub private: PrivateKey,
}

zalo_redact::redacted_debug!(
    struct KeyPair {}
);

impl KeyPair {
    /// Generates a key pair (`zprotoEd25519GenerateKeyPair`).
    pub fn generate<R: RngCore + CryptoRng>(rng: &mut R) -> Self {
        Self::from_private(PrivateKey::generate(rng))
    }

    /// Builds the pair from a private key.
    pub fn from_private(private: PrivateKey) -> Self {
        Self {
            public: private.public_key(),
            private,
        }
    }
}

fn clamp(mut k: [u8; 32]) -> [u8; 32] {
    k[0] &= 0b1111_1000;
    k[31] &= 0b0111_1111;
    k[31] |= 0b0100_0000;
    k
}

/// `hash_1(X) = SHA-512(0xFE || 0xFF * 31 || X)` from the `XEdDSA` spec.
fn hash1_prefix() -> [u8; 32] {
    let mut p = [0xFFu8; 32];
    p[0] = 0xFE;
    p
}

fn xeddsa_sign(key: &[u8; 32], message: &[&[u8]], random: &[u8; 64]) -> [u8; SIGNATURE_LEN] {
    let secret = Scalar::from_bytes_mod_order(*key);
    let public = EdwardsPoint::mul_base(&secret).compress();
    let sign_bit = public.as_bytes()[31] & 0x80;

    let mut nonce_hash = Sha512::new();
    nonce_hash.update(hash1_prefix());
    nonce_hash.update(key);
    for part in message {
        nonce_hash.update(part);
    }
    nonce_hash.update(random);
    let nonce = Scalar::from_hash(nonce_hash);
    let commitment = (&nonce * ED25519_BASEPOINT_TABLE).compress();

    let mut challenge = Sha512::new();
    challenge.update(commitment.as_bytes());
    challenge.update(public.as_bytes());
    for part in message {
        challenge.update(part);
    }
    let response = nonce + Scalar::from_hash(challenge) * secret;

    let mut sig = [0u8; SIGNATURE_LEN];
    sig[..32].copy_from_slice(commitment.as_bytes());
    sig[32..].copy_from_slice(response.as_bytes());
    // The Edwards key's sign bit travels in the (always clear) top bit of s.
    sig[63] = (sig[63] & 0x7F) | sign_bit;
    sig
}

fn xeddsa_verify(u: &[u8; 32], message: &[&[u8]], sig: &[u8; SIGNATURE_LEN]) -> bool {
    let sign_bit = sig[63] >> 7;
    let Some(public) = MontgomeryPoint(*u).to_edwards(sign_bit) else {
        return false;
    };
    let mut s_bytes = [0u8; 32];
    s_bytes.copy_from_slice(&sig[32..]);
    s_bytes[31] &= 0x7F;
    // s must stay below 2^253.
    if s_bytes[31] & 0xE0 != 0 {
        return false;
    }
    let response = Scalar::from_bytes_mod_order(s_bytes);

    let mut challenge = Sha512::new();
    challenge.update(&sig[..32]);
    challenge.update(public.compress().as_bytes());
    for part in message {
        challenge.update(part);
    }
    let challenge = Scalar::from_hash(challenge);
    let check = EdwardsPoint::vartime_double_scalar_mul_basepoint(&challenge, &-public, &response)
        .compress();
    check.as_bytes().ct_eq(&sig[..32]).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn public_key_parsing_matches_wasm_rules() {
        assert_eq!(PublicKey::from_bytes(&[]), Err(Error::NoKeyType));
        assert_eq!(
            PublicKey::from_bytes(&[0x41; 33]),
            Err(Error::BadKeyType(0x41))
        );
        assert_eq!(
            PublicKey::from_bytes(&[5; 32]),
            Err(Error::BadKeyLength(32))
        );
        let mut long = [7u8; 34];
        long[0] = 5;
        assert!(PublicKey::from_bytes(&long).is_ok());
        assert!(PrivateKey::from_bytes(&[1; 31]).is_err());
        assert!(PrivateKey::from_bytes(&[1; 33]).is_err());
    }

    #[test]
    fn sign_verify_round_trip() {
        for _ in 0..32 {
            let kp = KeyPair::generate(&mut OsRng);
            let sig = kp.private.sign(&mut OsRng, &[b"ab", b"c"]);
            assert!(kp.public.verify(&[b"abc"], &sig));
            assert!(!kp.public.verify(&[b"abd"], &sig));
        }
    }

    #[test]
    fn agreement_is_symmetric() {
        let a = KeyPair::generate(&mut OsRng);
        let b = KeyPair::generate(&mut OsRng);
        assert_eq!(a.private.agree(&b.public), b.private.agree(&a.public));
    }
}
