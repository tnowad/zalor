//! Sync V2 crypto (`zprotoSync2*` in `libzproto_wasm`).
//!
//! A sync run has two layers:
//!
//! 1. **Metadata cipher.** The requester (this client) sends its identity key
//!    `B` and a fresh ephemeral key `EB` (fields `ik`/`ek` of cmd 590). The phone
//!    (identity `A`) picks a random ephemeral key `E`, a random 32-byte IKM `R1`,
//!    a 32-byte salt `R2` and a random `session_aad`, and seals `R1` to the
//!    requester with an X3DH-style agreement:
//!
//!    ```text
//!    ikm  = SHA-256(DH(A, EB) || DH(A, B) || DH(E, EB))
//!    info = 0x01 || A.u || B.u || EB.u || E.u || le64(w0)
//!    k    = HKDF-SHA256(salt = 0^32, ikm, info)
//!    ssk  = R2 || 0x01 || E.u || nonce || ChaCha20-Poly1305(k, nonce, R1, aad = 0x01 || "ZaloTrustedSync")
//!    session_key = HKDF-SHA256(salt = R2, ikm = R1, info = "ZaloSyncKey")
//!    session_id  = SHA-256(A.u || B.u || EB.u)
//!    encrypted_data = nonce || ChaCha20-Poly1305(session_key, nonce, plaintext,
//!                                                aad = session_id || le64(w1) || 0x01)
//!    signature = XEdDSA_A(0x06 || 0x03 || le64(session_aad) || ssk)
//!    ```
//!
//!    where `w0, w1` are the private `kdf` module's words derived from `session_aad`.
//!    `X.u` is the 32-byte key without its `0x05` tag.
//! 2. **Message cipher.** Every message chunk is
//!
//!    ```text
//!    salt(32) || nonce(12) || ChaCha20-Poly1305(HKDF-SHA256(salt, session_key, "ZaloSyncMsgSecure"),
//!                                               nonce, plaintext,
//!                                               aad = session_id || le64(session_aad) || 0x01 || salt)
//!    ```
//!
//! The wasm's `CreateMetadataCipher`/`DecryptMetadata` take an optional string
//! that replaces the all-zero HKDF salt of the key transport. Zalo's JS never
//! passes it and its exact encoding is not confirmed, so it is not supported.

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use prost::Message as _;
use rand_core::{CryptoRng, RngCore};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::kdf::{hkdf_sha256, session_aad_words};
use crate::keys::{KeyPair, PrivateKey, PublicKey};
use crate::proto::{MetadataCipherProto, SessionProto};
use crate::{Error, Result};

const INFO_SESSION_KEY: &[u8] = b"ZaloSyncKey";
const INFO_MESSAGE_KEY: &[u8] = b"ZaloSyncMsgSecure";
const SSK_AAD_LABEL: &[u8] = b"ZaloTrustedSync";
/// Version byte inside `ssk`, in front of the key-transport AAD and in the AADs.
const CIPHER_VERSION: u8 = 0x01;
/// Prefix of the metadata signature input.
const SIGNATURE_PREFIX: [u8; 2] = [0x06, 0x03];
/// `version` written in [`MetadataCipherProto`].
const METADATA_VERSION: u32 = 1;

const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const SALT_LEN: usize = 32;
/// `0x01 || E.u || nonce || ct(32) || tag`.
const SEALED_KEY_LEN: usize = 1 + 32 + NONCE_LEN + 32 + TAG_LEN;
const MESSAGE_OVERHEAD: usize = SALT_LEN + NONCE_LEN + TAG_LEN;

/// Decoded session record (`sessionRecord`), kept by the requester to decrypt
/// the message batches of the same sync.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionRecord {
    /// 32-byte session id.
    pub session_id: Vec<u8>,
    /// 32-byte session key.
    pub session_key: [u8; 32],
    /// Random value bound into the AADs.
    pub session_aad: u64,
}

impl std::fmt::Debug for SessionRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRecord")
            .field("session_id", &self.session_id_base64())
            .field("session_aad", &self.session_aad)
            .finish_non_exhaustive()
    }
}

impl Drop for SessionRecord {
    fn drop(&mut self) {
        self.session_key.zeroize();
    }
}

impl SessionRecord {
    /// Serialises to the [`SessionProto`] bytes the wasm uses.
    pub fn to_bytes(&self) -> Vec<u8> {
        SessionProto {
            session_id: self.session_id.clone(),
            session_key: self.session_key.to_vec(),
            session_aad: self.session_aad,
        }
        .encode_to_vec()
    }

    /// Parses [`SessionProto`] bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let proto =
            SessionProto::decode(bytes).map_err(|_| Error::InvalidEncoding("session record"))?;
        let session_key = proto
            .session_key
            .as_slice()
            .try_into()
            .map_err(|_| Error::InvalidEncoding("session record"))?;
        Ok(Self {
            session_id: proto.session_id,
            session_key,
            session_aad: proto.session_aad,
        })
    }

    /// The session id as the JS API returns it (standard base64).
    pub fn session_id_base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.session_id)
    }
}

/// `zprotoSync2GetSessionId`: `SHA-256(sender_ik.u || receiver_ik.u || receiver_ek.u)`.
pub fn session_id(
    sender_identity: &PublicKey,
    receiver_identity: &PublicKey,
    receiver_ephemeral: &PublicKey,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(sender_identity.as_montgomery());
    h.update(receiver_identity.as_montgomery());
    h.update(receiver_ephemeral.as_montgomery());
    h.finalize().into()
}

/// Output of [`create_metadata_cipher`].
#[derive(Clone)]
pub struct MetadataEncrypted {
    /// Serialised [`MetadataCipherProto`].
    pub ciphertext: Vec<u8>,
    /// Session established by this metadata.
    pub session: SessionRecord,
}

zalo_redact::redacted_debug!(
    struct MetadataEncrypted {}
);

/// Output of [`decrypt_metadata`].
#[derive(Clone)]
pub struct MetadataDecrypted {
    /// Decrypted metadata plaintext.
    pub plaintext: Vec<u8>,
    /// Sender identity key (signature already verified).
    pub sender_identity: PublicKey,
    /// Session to decrypt the message batches with.
    pub session: SessionRecord,
}

zalo_redact::redacted_debug!(
    struct MetadataDecrypted {}
);

/// Inputs of the key-transport HKDF, from either side's point of view.
struct Transport<'a> {
    sender: &'a PublicKey,
    receiver_identity: &'a PublicKey,
    receiver_ephemeral: &'a PublicKey,
    sender_ephemeral: &'a PublicKey,
    dh: [[u8; 32]; 3],
    word0: u64,
}

impl Transport<'_> {
    fn key(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        for dh in &self.dh {
            h.update(dh);
        }
        let mut ikm: [u8; 32] = h.finalize().into();
        let word0 = self.word0.to_le_bytes();
        let key = hkdf_sha256(
            &[0u8; 32],
            &ikm,
            &[
                &[CIPHER_VERSION],
                self.sender.as_montgomery(),
                self.receiver_identity.as_montgomery(),
                self.receiver_ephemeral.as_montgomery(),
                self.sender_ephemeral.as_montgomery(),
                &word0,
            ],
        );
        ikm.zeroize();
        key
    }
}

fn ssk_aad() -> Vec<u8> {
    let mut aad = Vec::with_capacity(1 + SSK_AAD_LABEL.len());
    aad.push(CIPHER_VERSION);
    aad.extend_from_slice(SSK_AAD_LABEL);
    aad
}

fn metadata_aad(session_id: &[u8], word1: u64) -> Vec<u8> {
    let mut aad = Vec::with_capacity(session_id.len() + 9);
    aad.extend_from_slice(session_id);
    aad.extend_from_slice(&word1.to_le_bytes());
    aad.push(CIPHER_VERSION);
    aad
}

fn message_aad(session: &SessionRecord, salt: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(session.session_id.len() + 9 + salt.len());
    aad.extend_from_slice(&session.session_id);
    aad.extend_from_slice(&session.session_aad.to_le_bytes());
    aad.push(CIPHER_VERSION);
    aad.extend_from_slice(salt);
    aad
}

fn seal(key: &[u8; 32], nonce: &[u8; NONCE_LEN], msg: &[u8], aad: &[u8]) -> Vec<u8> {
    ChaCha20Poly1305::new(key.into())
        .encrypt(nonce.into(), Payload { msg, aad })
        .expect("ChaCha20-Poly1305 encryption cannot fail for in-memory input")
}

fn open(key: &[u8; 32], nonce: &[u8], msg: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    ChaCha20Poly1305::new(key.into())
        .decrypt(nonce.into(), Payload { msg, aad })
        .map_err(|_| Error::Decryption)
}

fn random<const N: usize, R: RngCore + CryptoRng>(rng: &mut R) -> [u8; N] {
    let mut out = [0u8; N];
    rng.fill_bytes(&mut out);
    out
}

/// `zprotoSync2CreateMetadataCipher`: the sender (phone) side.
pub fn create_metadata_cipher<R: RngCore + CryptoRng>(
    rng: &mut R,
    plaintext: &[u8],
    sender: &KeyPair,
    receiver_identity: &PublicKey,
    receiver_ephemeral: &PublicKey,
) -> MetadataEncrypted {
    let mut ikm: [u8; 32] = random(rng);
    let salt: [u8; SALT_LEN] = random(rng);
    let session_aad = rng.next_u64();
    let ephemeral = KeyPair::generate(rng);
    let [word0, word1] = session_aad_words(session_aad);

    let transport = Transport {
        sender: &sender.public,
        receiver_identity,
        receiver_ephemeral,
        sender_ephemeral: &ephemeral.public,
        dh: [
            sender.private.agree(receiver_ephemeral),
            sender.private.agree(receiver_identity),
            ephemeral.private.agree(receiver_ephemeral),
        ],
        word0,
    };
    let mut transport_key = transport.key();
    let ssk_nonce: [u8; NONCE_LEN] = random(rng);
    let sealed = seal(&transport_key, &ssk_nonce, &ikm, &ssk_aad());
    transport_key.zeroize();

    let mut ssk = Vec::with_capacity(SALT_LEN + SEALED_KEY_LEN);
    ssk.extend_from_slice(&salt);
    ssk.push(CIPHER_VERSION);
    ssk.extend_from_slice(ephemeral.public.as_montgomery());
    ssk.extend_from_slice(&ssk_nonce);
    ssk.extend_from_slice(&sealed);

    let session_key = hkdf_sha256(&salt, &ikm, &[INFO_SESSION_KEY]);
    ikm.zeroize();
    let session_id = session_id(&sender.public, receiver_identity, receiver_ephemeral).to_vec();

    let data_nonce: [u8; NONCE_LEN] = random(rng);
    let mut encrypted_data = data_nonce.to_vec();
    encrypted_data.extend(seal(
        &session_key,
        &data_nonce,
        plaintext,
        &metadata_aad(&session_id, word1),
    ));

    let signature = sender
        .private
        .sign(rng, &[&SIGNATURE_PREFIX, &session_aad.to_le_bytes(), &ssk]);

    let ciphertext = MetadataCipherProto {
        session_id: session_id.clone(),
        ssk,
        signature: signature.to_vec(),
        identity_key: sender.public.to_bytes().to_vec(),
        encrypted_data,
        version: METADATA_VERSION,
        session_aad,
    }
    .encode_to_vec();

    MetadataEncrypted {
        ciphertext,
        session: SessionRecord {
            session_id,
            session_key,
            session_aad,
        },
    }
}

/// `zprotoSync2DecryptMetadata`: the requester side. `identity` is the key
/// pair sent as `ik`, `ephemeral` the private half of the key sent as `ek`.
pub fn decrypt_metadata(
    ciphertext: &[u8],
    identity: &KeyPair,
    ephemeral: &PrivateKey,
) -> Result<MetadataDecrypted> {
    let proto = MetadataCipherProto::decode(ciphertext)
        .map_err(|_| Error::InvalidEncoding("metadata ciphertext"))?;
    let sender = PublicKey::from_bytes(&proto.identity_key)?;
    if proto.ssk.len() < SALT_LEN {
        return Err(Error::TooShort("ssk"));
    }
    if !sender.verify(
        &[
            &SIGNATURE_PREFIX,
            &proto.session_aad.to_le_bytes(),
            &proto.ssk,
        ],
        &proto.signature,
    ) {
        return Err(Error::InvalidSignature("metadata"));
    }

    let (salt, sealed) = proto.ssk.split_at(SALT_LEN);
    if sealed.len() <= 1 + 32 + NONCE_LEN {
        return Err(Error::TooShort("encrypted data"));
    }
    if sealed[0] != CIPHER_VERSION {
        return Err(Error::InvalidVersion(u32::from(sealed[0])));
    }
    let sender_ephemeral = PublicKey::from_montgomery(sealed[1..33].try_into().expect("32 bytes"));
    let (ssk_nonce, sealed_ikm) = sealed[33..].split_at(NONCE_LEN);

    let [word0, word1] = session_aad_words(proto.session_aad);
    let ephemeral_public = ephemeral.public_key();
    let transport = Transport {
        sender: &sender,
        receiver_identity: &identity.public,
        receiver_ephemeral: &ephemeral_public,
        sender_ephemeral: &sender_ephemeral,
        dh: [
            ephemeral.agree(&sender),
            identity.private.agree(&sender),
            ephemeral.agree(&sender_ephemeral),
        ],
        word0,
    };
    let mut transport_key = transport.key();
    let ikm = open(&transport_key, ssk_nonce, sealed_ikm, &ssk_aad());
    transport_key.zeroize();
    let mut ikm = ikm?;
    let session_key = hkdf_sha256(salt, &ikm, &[INFO_SESSION_KEY]);
    ikm.zeroize();

    if proto.encrypted_data.len() < NONCE_LEN + TAG_LEN {
        return Err(Error::TooShort("encrypted metadata"));
    }
    let (nonce, body) = proto.encrypted_data.split_at(NONCE_LEN);
    let plaintext = open(
        &session_key,
        nonce,
        body,
        &metadata_aad(&proto.session_id, word1),
    )?;

    Ok(MetadataDecrypted {
        plaintext,
        sender_identity: sender,
        session: SessionRecord {
            session_id: proto.session_id,
            session_key,
            session_aad: proto.session_aad,
        },
    })
}

fn message_key(session: &SessionRecord, salt: &[u8]) -> [u8; 32] {
    hkdf_sha256(salt, &session.session_key, &[INFO_MESSAGE_KEY])
}

/// `zprotoSync2EncryptMessage`.
pub fn encrypt_message<R: RngCore + CryptoRng>(
    rng: &mut R,
    session: &SessionRecord,
    plaintext: &[u8],
) -> Vec<u8> {
    let salt: [u8; SALT_LEN] = random(rng);
    let nonce: [u8; NONCE_LEN] = random(rng);
    let mut key = message_key(session, &salt);
    let mut out = Vec::with_capacity(MESSAGE_OVERHEAD + plaintext.len());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend(seal(&key, &nonce, plaintext, &message_aad(session, &salt)));
    key.zeroize();
    out
}

/// `zprotoSync2DecryptMessage`.
pub fn decrypt_message(session: &SessionRecord, ciphertext: &[u8]) -> Result<Vec<u8>> {
    if ciphertext.len() < MESSAGE_OVERHEAD {
        return Err(Error::TooShort("message ciphertext"));
    }
    let (salt, rest) = ciphertext.split_at(SALT_LEN);
    let (nonce, body) = rest.split_at(NONCE_LEN);
    let mut key = message_key(session, salt);
    let plaintext = open(&key, nonce, body, &message_aad(session, salt));
    key.zeroize();
    plaintext
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn metadata_and_message_round_trip() {
        let phone = KeyPair::generate(&mut OsRng);
        let me = KeyPair::generate(&mut OsRng);
        let eph = KeyPair::generate(&mut OsRng);
        let enc = create_metadata_cipher(&mut OsRng, b"meta", &phone, &me.public, &eph.public);
        let dec = decrypt_metadata(&enc.ciphertext, &me, &eph.private).unwrap();
        assert_eq!(dec.plaintext, b"meta");
        assert_eq!(dec.sender_identity, phone.public);
        assert_eq!(dec.session, enc.session);
        assert_eq!(
            dec.session.session_id,
            session_id(&phone.public, &me.public, &eph.public)
        );

        let record = SessionRecord::from_bytes(&dec.session.to_bytes()).unwrap();
        for len in [0, 1, 100, 5000] {
            let pt = vec![0xA5; len];
            let ct = encrypt_message(&mut OsRng, &enc.session, &pt);
            assert_eq!(ct.len(), len + MESSAGE_OVERHEAD);
            assert_eq!(decrypt_message(&record, &ct).unwrap(), pt);
        }
    }

    #[test]
    fn metadata_rejects_tampering() {
        let phone = KeyPair::generate(&mut OsRng);
        let me = KeyPair::generate(&mut OsRng);
        let eph = KeyPair::generate(&mut OsRng);
        let enc = create_metadata_cipher(&mut OsRng, b"meta", &phone, &me.public, &eph.public);
        let mut proto = MetadataCipherProto::decode(enc.ciphertext.as_slice()).unwrap();
        proto.session_aad ^= 1;
        assert_eq!(
            decrypt_metadata(&proto.encode_to_vec(), &me, &eph.private).unwrap_err(),
            Error::InvalidSignature("metadata")
        );
        let other = KeyPair::generate(&mut OsRng);
        assert_eq!(
            decrypt_metadata(&enc.ciphertext, &me, &other.private).unwrap_err(),
            Error::Decryption
        );
    }

    #[test]
    fn message_rejects_short_and_tampered_input() {
        let session = SessionRecord {
            session_id: vec![1; 32],
            session_key: [2; 32],
            session_aad: 3,
        };
        assert_eq!(
            decrypt_message(&session, &[0; 59]).unwrap_err(),
            Error::TooShort("message ciphertext")
        );
        let mut ct = encrypt_message(&mut OsRng, &session, b"x");
        ct[0] ^= 1;
        assert_eq!(
            decrypt_message(&session, &ct).unwrap_err(),
            Error::Decryption
        );
    }
}
