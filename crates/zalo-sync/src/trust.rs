//! Trusted-device linking (`zprotoTrust*` in `trusted_device_protocol`).
//!
//! The Linux client is the companion; the phone is the primary. The flow:
//!
//! 1. The companion shows [`LinkingQr::to_qr_string`] (`Z1@` + basE91).
//! 2. After the scan, `chk_wait_scan` returns `enc_link_data` (a base64
//!    [`LinkingDataProto`]) and `enc_link_hmac`.
//!    [`create_companion_linking_proof`] checks the MAC and the primary's
//!    account signature, then signs the metadata with the companion key.
//! 3. The server later pushes a signed [`DeviceListProto`];
//!    [`verify_device_list`] checks the primary's list signature and every
//!    companion's device signature.
//!
//! Signature inputs (all `XEdDSA`, see [`crate::keys`]):
//!
//! ```text
//! account (primary):  "A1" || LinkingMetadataProto (no platform) || companion_ik
//! device (companion): "D2" || LinkingMetadataProto (with platform) || companion_ik || primary_ik
//! list (primary):     "L3" || master_id || primary_ik || le64(timestamp) || CompanionDataProto*
//! linking MAC:        HMAC-SHA256(linking_secret, enc_link_data || primary_ik)
//! relink id:          HMAC-SHA256(linking_secret, le64(linking_timestamp) || companion_ik || primary_ik)
//! ```
//!
//! Keys inside these inputs are the tagged 33-byte form. Protobuf parts are the
//! canonical (prost) re-encoding of the decoded message.

use hmac::{Hmac, Mac};
use prost::Message as _;
use rand_core::{CryptoRng, RngCore};
use sha2::Sha256;

use crate::keys::{KeyPair, PublicKey};
use crate::proto::{
    CompanionDataProto, CompanionDeviceProto, DeviceListProto, LinkingDataProto,
    LinkingMetadataProto, LinkingQrProto,
};
use crate::{Error, Result, base91};

type HmacSha256 = Hmac<Sha256>;

/// QR prefix character.
const QR_PREFIX: char = 'Z';
/// QR format version.
const QR_VERSION: u32 = 1;
/// Separator between the version and the body.
const QR_SEPARATOR: char = '@';

const ACCOUNT_SIGNATURE_PREFIX: &[u8] = b"A1";
const DEVICE_SIGNATURE_PREFIX: &[u8] = b"D2";
const LIST_SIGNATURE_PREFIX: &[u8] = b"L3";

/// Companion device type.
///
/// The wire value is one less than the JS `Platform` enum (`Mobile=0, Web=1,
/// Pc=2`); `Mobile` is the primary and is rejected for companions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceType {
    /// Browser companion (wire 0, JS 1).
    Web,
    /// Desktop companion (wire 1, JS 2).
    Pc,
}

impl DeviceType {
    /// Protobuf value.
    pub fn wire(self) -> i32 {
        match self {
            DeviceType::Web => 0,
            DeviceType::Pc => 1,
        }
    }

    /// Parses the protobuf value.
    pub fn from_wire(value: i32) -> Result<Self> {
        match value {
            0 => Ok(DeviceType::Web),
            1 => Ok(DeviceType::Pc),
            other => Err(Error::InvalidDeviceType(other)),
        }
    }
}

/// Companion device status in a device list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceStatus {
    /// Wire 0.
    Stale,
    /// Wire 1.
    Active,
}

impl DeviceStatus {
    /// Parses the protobuf value (the wasm rejects anything else).
    pub fn from_wire(value: i32) -> Result<Self> {
        match value {
            0 => Ok(DeviceStatus::Stale),
            1 => Ok(DeviceStatus::Active),
            other => Err(Error::InvalidDeviceStatus(other)),
        }
    }
}

/// Contents of the linking QR (`zprotoTrustGenerateLinkingQr`).
#[derive(Clone, PartialEq, Eq)]
pub struct LinkingQr {
    /// Token from the server.
    pub token: String,
    /// Companion identity key.
    pub identity_key: PublicKey,
    /// Linking secret (first link).
    pub linking_secret: Option<[u8; 32]>,
    /// Milliseconds since the Unix epoch.
    pub timestamp: u64,
    /// Companion device type.
    pub device_type: DeviceType,
    /// Re-link id (re-link; Zalo then omits the secret).
    pub relink_id: Option<Vec<u8>>,
}

zalo_redact::redacted_debug!(struct LinkingQr { timestamp });

impl LinkingQr {
    /// `Z1@` + basE91([`LinkingQrProto`]).
    pub fn to_qr_string(&self) -> String {
        let proto = LinkingQrProto {
            token: self.token.clone(),
            identity_key: self.identity_key.to_bytes().to_vec(),
            linking_secret: self.linking_secret.map(|s| s.to_vec()).unwrap_or_default(),
            timestamp: self.timestamp,
            device_type: self.device_type.wire(),
            relink_id: self.relink_id.clone().unwrap_or_default(),
        };
        format!(
            "{QR_PREFIX}{QR_VERSION}{QR_SEPARATOR}{}",
            base91::encode(&proto.encode_to_vec())
        )
    }

    /// Parses a string produced by [`LinkingQr::to_qr_string`] or by Zalo.
    pub fn parse(text: &str) -> Result<Self> {
        let rest = text.strip_prefix(QR_PREFIX).ok_or(Error::InvalidQrPrefix)?;
        let (version, body) = rest
            .split_once(QR_SEPARATOR)
            .ok_or(Error::InvalidQrFormat)?;
        if version.parse::<u32>().ok() != Some(QR_VERSION) {
            return Err(Error::UnsupportedQrVersion(version.to_owned()));
        }
        let bytes = base91::decode(body).ok_or(Error::InvalidEncoding("QR"))?;
        let proto = LinkingQrProto::decode(bytes.as_slice())?;
        let linking_secret = match proto.linking_secret.len() {
            0 => None,
            32 => Some(
                proto
                    .linking_secret
                    .as_slice()
                    .try_into()
                    .expect("32 bytes"),
            ),
            n => return Err(Error::BadKeyLength(n)),
        };
        Ok(Self {
            token: proto.token,
            identity_key: PublicKey::from_bytes(&proto.identity_key)?,
            linking_secret,
            timestamp: proto.timestamp,
            device_type: DeviceType::from_wire(proto.device_type)?,
            relink_id: (!proto.relink_id.is_empty()).then_some(proto.relink_id),
        })
    }
}

/// Draws a 32-byte linking secret (`zprotoTrustGenerateLinkingSecretKey`).
pub fn generate_linking_secret<R: RngCore + CryptoRng>(rng: &mut R) -> [u8; 32] {
    let mut secret = [0u8; 32];
    rng.fill_bytes(&mut secret);
    secret
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    for part in parts {
        mac.update(part);
    }
    mac
}

/// `zprotoTrustGetRelinkId`.
pub fn relink_id(
    linking_secret: &[u8],
    linking_timestamp: u64,
    companion_identity: &PublicKey,
    primary_identity: &PublicKey,
) -> [u8; 32] {
    hmac(
        linking_secret,
        &[
            &linking_timestamp.to_le_bytes(),
            &companion_identity.to_bytes(),
            &primary_identity.to_bytes(),
        ],
    )
    .finalize()
    .into_bytes()
    .into()
}

/// The `enc_link_hmac` the primary attaches to `enc_link_data`.
pub fn linking_mac(
    linking_secret: &[u8],
    enc_link_data: &[u8],
    primary_identity: &PublicKey,
) -> [u8; 32] {
    hmac(
        linking_secret,
        &[enc_link_data, &primary_identity.to_bytes()],
    )
    .finalize()
    .into_bytes()
    .into()
}

/// Input of the primary's account signature.
pub fn account_signature_message(
    metadata: &LinkingMetadataProto,
    companion_identity: &PublicKey,
) -> Vec<u8> {
    let mut msg = ACCOUNT_SIGNATURE_PREFIX.to_vec();
    metadata.encode(&mut msg).expect("Vec grows as needed");
    msg.extend_from_slice(&companion_identity.to_bytes());
    msg
}

/// Input of the companion's device signature. `metadata` must carry the
/// companion's `platform`.
pub fn device_signature_message(
    metadata: &LinkingMetadataProto,
    companion_identity: &PublicKey,
    primary_identity: &PublicKey,
) -> Vec<u8> {
    let mut msg = DEVICE_SIGNATURE_PREFIX.to_vec();
    metadata.encode(&mut msg).expect("Vec grows as needed");
    msg.extend_from_slice(&companion_identity.to_bytes());
    msg.extend_from_slice(&primary_identity.to_bytes());
    msg
}

/// Output of [`create_companion_linking_proof`]
/// (`ZprotoTrustCompanionLinkingData`). The three byte fields are what the
/// client appends to the confirm URL as `encLinkingMetaData`,
/// `encAccountSign` and `encDeviceSign`.
#[derive(Clone, PartialEq, Eq)]
pub struct CompanionLinkingProof {
    /// Link id.
    pub link_id: u64,
    /// Account (master) id.
    pub master_id: String,
    /// Companion slot id.
    pub companion_id: u32,
    /// Milliseconds since the Unix epoch, from the primary.
    pub linking_timestamp: u64,
    /// Primary identity key.
    pub primary_identity: PublicKey,
    /// Serialised [`LinkingMetadataProto`] with the companion's platform set.
    pub linking_metadata: Vec<u8>,
    /// Primary's account signature, passed through.
    pub account_signature: Vec<u8>,
    /// Companion's device signature over `linking_metadata`.
    pub device_signature: [u8; 64],
}

zalo_redact::redacted_debug!(struct CompanionLinkingProof { link_id, companion_id, linking_timestamp });

/// `zprotoTrustCreateCompanionLinkingProof`.
///
/// `enc_link_data`/`enc_link_hmac` are the base64-decoded `link_data` fields
/// returned by `chk_wait_scan`.
pub fn create_companion_linking_proof<R: RngCore + CryptoRng>(
    rng: &mut R,
    companion: &KeyPair,
    linking_secret: &[u8],
    enc_link_data: &[u8],
    enc_link_hmac: &[u8],
    device_type: DeviceType,
) -> Result<CompanionLinkingProof> {
    let data = LinkingDataProto::decode(enc_link_data)?;
    let mut metadata = data
        .linking_metadata
        .ok_or(Error::InvalidEncoding("linking metadata"))?;
    let primary = PublicKey::from_bytes(&metadata.primary_ik_public)?;

    hmac(linking_secret, &[enc_link_data, &primary.to_bytes()])
        .verify_slice(enc_link_hmac)
        .map_err(|_| Error::InvalidLinkingMac)?;

    if !primary.verify(
        &[&account_signature_message(&metadata, &companion.public)],
        &data.account_signature,
    ) {
        return Err(Error::InvalidSignature("account"));
    }

    metadata.platform = device_type.wire();
    let linking_metadata = metadata.encode_to_vec();
    let mut msg = DEVICE_SIGNATURE_PREFIX.to_vec();
    msg.extend_from_slice(&linking_metadata);
    msg.extend_from_slice(&companion.public.to_bytes());
    msg.extend_from_slice(&primary.to_bytes());
    let device_signature = companion.private.sign(rng, &[&msg]);

    Ok(CompanionLinkingProof {
        link_id: metadata.link_id,
        master_id: metadata.master_id,
        companion_id: metadata.companion_id,
        linking_timestamp: data.linking_timestamp,
        primary_identity: primary,
        linking_metadata,
        account_signature: data.account_signature,
        device_signature,
    })
}

/// Input of the primary's device-list signature.
pub fn device_list_signature_message(list: &DeviceListProto) -> Result<Vec<u8>> {
    let mut msg = LIST_SIGNATURE_PREFIX.to_vec();
    msg.extend_from_slice(list.master_id.as_bytes());
    msg.extend_from_slice(&PublicKey::from_bytes(&list.identity_key)?.to_bytes());
    msg.extend_from_slice(&list.timestamp.to_le_bytes());
    for entry in &list.companion_list {
        let device = CompanionDeviceProto::decode(entry.data.as_slice())?;
        CompanionDataProto {
            data: device.encode_to_vec(),
        }
        .encode(&mut msg)
        .expect("Vec grows as needed");
    }
    Ok(msg)
}

/// A companion entry of a verified device list.
#[derive(Clone, PartialEq, Eq)]
pub struct CompanionDevice {
    /// Companion slot id (raw protobuf value; the wasm keeps the low 8 bits).
    pub companion_id: u32,
    /// Link id.
    pub link_id: u64,
    /// Companion identity key.
    pub identity_key: PublicKey,
    /// Device type.
    pub device_type: DeviceType,
    /// Status.
    pub status: DeviceStatus,
    /// Expiry, milliseconds since the Unix epoch.
    pub expiration: u64,
    /// Primary's account signature (not verified here, nor by the wasm).
    pub account_signature: Vec<u8>,
    /// Companion's device signature (verified).
    pub device_signature: Vec<u8>,
}

zalo_redact::redacted_debug!(struct CompanionDevice { companion_id, link_id, expiration });

/// A device list whose signatures all verified.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceList {
    /// Account (master) id.
    pub master_id: String,
    /// Primary identity key.
    pub primary_identity: PublicKey,
    /// Milliseconds since the Unix epoch.
    pub timestamp: u64,
    /// List signature.
    pub signature: Vec<u8>,
    /// Companion entries, in list order.
    pub companions: Vec<CompanionDevice>,
}

zalo_redact::redacted_debug!(struct DeviceList { timestamp });

/// Verifies the signatures of a serialised [`DeviceListProto`]
/// (`zprotoTrustVerifyDeviceListFromBytes`, signature part only).
///
/// Checks that the list is signed by `primary_identity` and that every
/// companion's device signature is valid. Expiry and stale-device policy are
/// not implemented: the timestamps are returned for the caller to judge.
pub fn verify_device_list(bytes: &[u8], primary_identity: &PublicKey) -> Result<DeviceList> {
    let list = DeviceListProto::decode(bytes)?;
    let primary = PublicKey::from_bytes(&list.identity_key)?;
    if &primary != primary_identity {
        return Err(Error::WrongPrimaryIdentityKey);
    }
    if !primary.verify(&[&device_list_signature_message(&list)?], &list.signature) {
        return Err(Error::InvalidSignature("device list"));
    }

    let mut companions = Vec::with_capacity(list.companion_list.len());
    for entry in &list.companion_list {
        let device = CompanionDeviceProto::decode(entry.data.as_slice())?;
        let identity_key = PublicKey::from_bytes(&device.identity_key)?;
        let device_type = DeviceType::from_wire(device.platform)?;
        let status = DeviceStatus::from_wire(device.status)?;
        let metadata = LinkingMetadataProto {
            master_id: list.master_id.clone(),
            primary_ik_public: primary.to_bytes().to_vec(),
            companion_ik_public: identity_key.to_bytes().to_vec(),
            companion_id: device.id,
            link_id: device.link_id,
            platform: device.platform,
        };
        let msg = device_signature_message(&metadata, &identity_key, &primary);
        if !identity_key.verify(&[&msg], &device.device_sig) {
            return Err(Error::InvalidSignature("companion device"));
        }
        companions.push(CompanionDevice {
            companion_id: device.id,
            link_id: device.link_id,
            identity_key,
            device_type,
            status,
            expiration: device.expiration,
            account_signature: device.account_sig,
            device_signature: device.device_sig,
        });
    }

    Ok(DeviceList {
        master_id: list.master_id,
        primary_identity: primary,
        timestamp: list.timestamp,
        signature: list.signature,
        companions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_core::OsRng;

    #[test]
    fn qr_round_trip_and_errors() {
        let kp = KeyPair::generate(&mut OsRng);
        let qr = LinkingQr {
            token: "tok".into(),
            identity_key: kp.public,
            linking_secret: Some([7; 32]),
            timestamp: 1_700_000_000_000,
            device_type: DeviceType::Pc,
            relink_id: None,
        };
        let text = qr.to_qr_string();
        assert!(text.starts_with("Z1@"));
        assert_eq!(LinkingQr::parse(&text).unwrap(), qr);
        assert_eq!(
            LinkingQr::parse("Y1@abc").unwrap_err(),
            Error::InvalidQrPrefix
        );
        assert_eq!(
            LinkingQr::parse("Z1abc").unwrap_err(),
            Error::InvalidQrFormat
        );
        assert_eq!(
            LinkingQr::parse("Z2@abc").unwrap_err(),
            Error::UnsupportedQrVersion("2".into())
        );
    }

    fn signed_link_data(
        primary: &KeyPair,
        companion: &PublicKey,
        secret: &[u8],
    ) -> (Vec<u8>, [u8; 32], LinkingMetadataProto) {
        let metadata = LinkingMetadataProto {
            master_id: "123".into(),
            primary_ik_public: primary.public.to_bytes().to_vec(),
            companion_ik_public: companion.to_bytes().to_vec(),
            companion_id: 2,
            link_id: 99,
            platform: 0,
        };
        let sig = primary.private.sign(
            &mut OsRng,
            &[&account_signature_message(&metadata, companion)],
        );
        let data = LinkingDataProto {
            linking_metadata: Some(metadata.clone()),
            account_signature: sig.to_vec(),
            linking_timestamp: 1_700_000_000_000,
        }
        .encode_to_vec();
        let mac = linking_mac(secret, &data, &primary.public);
        (data, mac, metadata)
    }

    #[test]
    fn linking_proof_and_device_list_round_trip() {
        let primary = KeyPair::generate(&mut OsRng);
        let companion = KeyPair::generate(&mut OsRng);
        let secret = generate_linking_secret(&mut OsRng);
        let (data, mac, _) = signed_link_data(&primary, &companion.public, &secret);

        let proof = create_companion_linking_proof(
            &mut OsRng,
            &companion,
            &secret,
            &data,
            &mac,
            DeviceType::Pc,
        )
        .unwrap();
        assert_eq!(proof.primary_identity, primary.public);
        assert_eq!((proof.link_id, proof.companion_id), (99, 2));

        let mut bad_mac = mac;
        bad_mac[0] ^= 1;
        assert_eq!(
            create_companion_linking_proof(
                &mut OsRng,
                &companion,
                &secret,
                &data,
                &bad_mac,
                DeviceType::Pc
            )
            .unwrap_err(),
            Error::InvalidLinkingMac
        );

        let device = CompanionDeviceProto {
            id: proof.companion_id,
            identity_key: companion.public.to_bytes().to_vec(),
            link_id: proof.link_id,
            platform: DeviceType::Pc.wire(),
            status: 1,
            account_sig: proof.account_signature.clone(),
            device_sig: proof.device_signature.to_vec(),
            expiration: 1_800_000_000_000,
        };
        let mut list = DeviceListProto {
            master_id: proof.master_id.clone(),
            identity_key: primary.public.to_bytes().to_vec(),
            companion_list: vec![CompanionDataProto {
                data: device.encode_to_vec(),
            }],
            timestamp: 1_700_000_000_001,
            signature: Vec::new(),
        };
        list.signature = primary
            .private
            .sign(
                &mut OsRng,
                &[&device_list_signature_message(&list).unwrap()],
            )
            .to_vec();
        let verified = verify_device_list(&list.encode_to_vec(), &primary.public).unwrap();
        assert_eq!(verified.companions[0].identity_key, companion.public);

        let other = KeyPair::generate(&mut OsRng);
        assert_eq!(
            verify_device_list(&list.encode_to_vec(), &other.public).unwrap_err(),
            Error::WrongPrimaryIdentityKey
        );
        list.timestamp += 1;
        assert_eq!(
            verify_device_list(&list.encode_to_vec(), &primary.public).unwrap_err(),
            Error::InvalidSignature("device list")
        );
    }

    #[test]
    fn relink_id_depends_on_every_input() {
        let a = KeyPair::generate(&mut OsRng).public;
        let b = KeyPair::generate(&mut OsRng).public;
        let base = relink_id(&[1; 32], 5, &a, &b);
        assert_ne!(base, relink_id(&[1; 32], 6, &a, &b));
        assert_ne!(base, relink_id(&[1; 32], 5, &b, &a));
        assert_ne!(base, relink_id(&[2; 32], 5, &a, &b));
    }
}
