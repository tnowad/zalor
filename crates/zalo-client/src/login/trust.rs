//! Trusted-device linking inside the QR login (`docs/re/trusted_device_protocol.md`, "Login
//! flow" section).
//!
//! Zalo PC 26.12.10 does this in `login-startup.*.js` (class `key_sync`, the linking state and
//! `LinkingTrustService`): when `getServerInfo` says `authentication.trusted_device.
//! qr_format_trust_device = 1` the first QR is the companion linking QR (`Z1@...`, made by
//! [`zalo_sync::trust::LinkingQr`]) instead of the server's picture, and the scan poll can answer
//! `-20` with a second QR. After the scan the phone's `link_data` is turned into a proof that is
//! appended to the confirm URL, and the confirm answer carries the signed device list.
//!
//! This module holds the pure parts: the linking state, the confirm-URL parameters, the
//! device-list check and the small store that remembers a link between runs (the official
//! `LinkHistory` and `TrustedIdentity` tables, here one record per account).

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zalo_sync::keys::{KeyPair, PrivateKey, PublicKey};
use zalo_sync::proto::{CompanionDataProto, CompanionDeviceProto, DeviceListProto};
use zalo_sync::trust::{
    CompanionLinkingProof, DeviceType, LinkingQr, create_companion_linking_proof,
    generate_linking_secret, relink_id, verify_device_list,
};

use prost::Message as _;

use crate::error::{Error, Result};
use crate::seal::{read_private, write_secret};
use crate::session::data_dir;

/// File name inside the data directory.
pub const TRUST_FILE: &str = "trust.json";
const FILE_VERSION: u32 = 1;

/// `settings.authentication.trusted_device` of `getServerInfo` (`mergeServerConfig` in the
/// bundle, `PC@login-startup:6778`). All three are off in the 2026-12-06 capture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrustConfig {
    /// `self_g`: the client makes the QR itself (the server sends no picture).
    pub self_g: bool,
    /// `qr_format_trust_device`: the first QR is the companion linking QR.
    pub qr_format_trust_device: bool,
    /// `logo_qr`: draw Zalo's logo in the middle. zalor ignores it.
    pub logo_qr: bool,
}

impl TrustConfig {
    /// Reads the block from a `getServerInfo` `data` object (`setttings`, three t, on that
    /// endpoint; `settings` accepted too). The block is `authentication` in the bundle and
    /// `authen` in the web catalog; both are tried. Missing or non-1 values are off.
    pub fn from_server_info(data: &Value) -> Self {
        let block = ["setttings", "settings"]
            .iter()
            .filter_map(|k| data.get(*k))
            .flat_map(|s| {
                ["authentication", "authen"]
                    .into_iter()
                    .map(move |a| s.get(a))
            })
            .flatten()
            .find_map(|a| a.get("trusted_device").filter(|t| t.is_object()));
        let on = |k: &str| {
            block
                .and_then(|b| b.get(k))
                .is_some_and(|v| v.as_i64() == Some(1) || v.as_bool() == Some(true))
        };
        Self {
            self_g: on("self_g"),
            qr_format_trust_device: on("qr_format_trust_device"),
            logo_qr: on("logo_qr"),
        }
    }
}

/// What the store keeps of one link: the `LinkHistory` row and the `TrustedIdentity` row of the
/// official client in one (`saveNewDeviceLink`, `PC@default-login-startup-main-startup:2141`).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustRecord {
    pub master_id: String,
    pub uid: String,
    pub companion_id: u32,
    /// Base64 of the 32-byte linking secret.
    pub linking_secret: String,
    /// Base64 of the tagged 33-byte companion identity key (public, private 32 bytes).
    pub identity_public: String,
    pub identity_private: String,
    pub primary_identity: String,
    pub link_id: u64,
    pub linking_timestamp: u64,
    /// Base64 of the verified `DeviceListProto`.
    pub device_list: String,
    /// Set when a later login did not use the link (`TrustedIdentity` status DORMANT).
    #[serde(default)]
    pub dormant: bool,
}

impl fmt::Debug for TrustRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrustRecord")
            .field("master_id", &self.master_id)
            .field("uid", &self.uid)
            .field("link_id", &self.link_id)
            .field("dormant", &self.dormant)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct TrustFile {
    version: u32,
    records: Vec<TrustRecord>,
}

/// Where links are remembered: a 0600 JSON file (`<data_dir>/trust.json`) or memory only. The
/// identity private key and the linking secret are in it, like the sync identity key in
/// `sync2.json`.
#[derive(Debug)]
pub struct TrustStore {
    path: Option<PathBuf>,
    records: Mutex<Vec<TrustRecord>>,
}

impl TrustStore {
    /// A store that forgets everything at exit (no re-link, nothing on disk).
    pub fn in_memory() -> Self {
        Self {
            path: None,
            records: Mutex::new(Vec::new()),
        }
    }

    /// `<data_dir>/trust.json`.
    pub fn default_path() -> Result<PathBuf> {
        Ok(data_dir()?.join(TRUST_FILE))
    }

    /// Opens the file at `path`; a missing or unreadable file is an empty store. One that a
    /// phone's key store cannot open for now is left alone: the store is then memory only.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let bytes = match read_private(&path) {
            Ok(bytes) => bytes,
            Err(e) if path.exists() => {
                log::warn!("trusted-device links are kept in memory only: {e}");
                return Self::in_memory();
            }
            Err(_) => None,
        };
        let records = bytes
            .and_then(|b| serde_json::from_slice::<TrustFile>(&b).ok())
            .filter(|f| f.version == FILE_VERSION)
            .map(|f| f.records)
            .unwrap_or_default();
        Self {
            path: Some(path),
            records: Mutex::new(records),
        }
    }

    /// [`Self::open`] at [`Self::default_path`].
    pub fn open_default() -> Result<Self> {
        Ok(Self::open(Self::default_path()?))
    }

    /// Deletes the file at `path` (logout). A missing file is fine.
    pub fn remove(path: &Path) -> Result<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Vec<TrustRecord>) -> R) -> R {
        f(&mut self.records.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn flush(&self, records: &[TrustRecord]) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = TrustFile {
            version: FILE_VERSION,
            records: records.to_vec(),
        };
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|e| Error::Storage(format!("trust store: {e}")))?;
        write_secret(path, &bytes)
    }

    /// The link with the newest `linking_timestamp` (`findByLatestLinkingTimestamp`).
    pub fn latest(&self) -> Option<TrustRecord> {
        self.with(|r| r.iter().max_by_key(|x| x.linking_timestamp).cloned())
    }

    /// The newest link of `uid`.
    pub fn latest_of(&self, uid: &str) -> Option<TrustRecord> {
        self.with(|r| {
            r.iter()
                .filter(|x| x.uid == uid)
                .max_by_key(|x| x.linking_timestamp)
                .cloned()
        })
    }

    pub fn by_master(&self, master_id: &str) -> Option<TrustRecord> {
        self.with(|r| r.iter().find(|x| x.master_id == master_id).cloned())
    }

    /// Adds `record`, replacing the link of the same account.
    pub fn save(&self, record: TrustRecord) -> Result<()> {
        self.with(|r| {
            r.retain(|x| x.master_id != record.master_id);
            r.push(record);
            self.flush(r)
        })
    }

    /// Forgets the links of `uid` (`deleteLinkHistoryByUid`).
    pub fn delete_uid(&self, uid: &str) -> Result<()> {
        self.with(|r| {
            r.retain(|x| x.uid != uid);
            self.flush(r)
        })
    }

    /// Marks the link of `uid` as not used by the login that just happened.
    pub fn set_dormant(&self, uid: &str) -> Result<()> {
        self.with(|r| {
            let mut changed = false;
            for x in r.iter_mut().filter(|x| x.uid == uid && !x.dormant) {
                x.dormant = true;
                changed = true;
            }
            if changed { self.flush(r) } else { Ok(()) }
        })
    }
}

/// The `enc*` values the client appends to the confirm URL (`genUrlWaitingConfirm`).
#[derive(Clone, PartialEq, Eq)]
pub struct ConfirmProof {
    /// `encLinkingMetaData`: base64 of the metadata with our platform.
    pub linking_metadata: String,
    /// `encAccountSign`: the primary's signature, passed through.
    pub account_sign: String,
    /// `encDeviceSign`: our signature.
    pub device_sign: String,
    /// `encPK`: our tagged public identity key.
    pub public_key: String,
}

zalo_redact::redacted_debug!(
    struct ConfirmProof {}
);

impl ConfirmProof {
    /// `url` + `&encLinkingMetaData=&encAccountSign=&encDeviceSign=&encPK=`, URL-encoded.
    pub fn append_to(&self, url: &str) -> String {
        let mut out = url.to_owned();
        for (k, v) in [
            ("encLinkingMetaData", &self.linking_metadata),
            ("encAccountSign", &self.account_sign),
            ("encDeviceSign", &self.device_sign),
            ("encPK", &self.public_key),
        ] {
            out.push('&');
            out.push_str(k);
            out.push('=');
            out.extend(url::form_urlencoded::byte_serialize(v.as_bytes()));
        }
        out
    }
}

fn bad(what: &str) -> Error {
    Error::Login(format!("trusted device: {what}"))
}

fn tagged(b64: &str, what: &str) -> Result<Vec<u8>> {
    B64.decode(b64).map_err(|_| bad(what))
}

/// One try at linking this device: the key pair and linking secret, and (after the scan) the
/// proof. The official `LinkingState` (`PC@login-startup:776`).
pub struct LinkingState {
    keys: KeyPair,
    secret: [u8; 32],
    relink_id: Option<[u8; 32]>,
    /// The account of the stored link when this is a re-link.
    link_uid: Option<String>,
    proof: Option<CompanionLinkingProof>,
}

impl fmt::Debug for LinkingState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkingState")
            .field("relink", &self.relink_id.is_some())
            .field("link_uid", &self.link_uid)
            .field("proof", &self.proof.is_some())
            .finish_non_exhaustive()
    }
}

impl LinkingState {
    /// `createLinkingState(masterId)`: a re-link state from the stored link of `master_id`, else
    /// a new key and secret. When the server names no master id the official client takes the
    /// newest link; here that is only done for `expected_uid`, the account known to be signing
    /// in, so that one account's link is never put in another's QR code.
    pub fn create(store: &TrustStore, master_id: Option<&str>, expected_uid: Option<&str>) -> Self {
        let record = match master_id {
            Some(m) => store.by_master(m),
            None => expected_uid.and_then(|uid| store.latest_of(uid)),
        };
        if let Some(r) = record {
            match Self::from_record(&r) {
                Ok(s) => return s,
                Err(e) => {
                    log::warn!(
                        "trust: dropping an unusable stored link: {}",
                        zalo_redact::scrub(&e.to_string())
                    );
                    let _ = store.delete_uid(&r.uid);
                }
            }
        }
        let keys = KeyPair::generate(&mut OsRng);
        Self {
            keys,
            secret: generate_linking_secret(&mut OsRng),
            relink_id: None,
            link_uid: None,
            proof: None,
        }
    }

    fn from_record(r: &TrustRecord) -> Result<Self> {
        let private = PrivateKey::from_bytes(&tagged(&r.identity_private, "stored key")?)
            .map_err(|_| bad("stored key"))?;
        let keys = KeyPair::from_private(private);
        if keys.public.to_bytes().as_slice() != tagged(&r.identity_public, "stored key")? {
            return Err(bad("stored key does not match its public half"));
        }
        let secret: [u8; 32] = tagged(&r.linking_secret, "stored secret")?
            .try_into()
            .map_err(|_| bad("stored secret"))?;
        let primary = PublicKey::from_bytes(&tagged(&r.primary_identity, "stored primary key")?)
            .map_err(|_| bad("stored primary key"))?;
        let id = relink_id(&secret, r.linking_timestamp, &keys.public, &primary);
        Ok(Self {
            keys,
            secret,
            relink_id: Some(id),
            link_uid: Some(r.uid.clone()),
            proof: None,
        })
    }

    pub fn is_relink(&self) -> bool {
        self.relink_id.is_some()
    }

    /// The uid of the stored link (re-link only); the official `linkingUid`.
    pub fn link_uid(&self) -> Option<&str> {
        self.link_uid.as_deref()
    }

    /// The account the primary named, once the proof exists.
    pub fn master_id(&self) -> Option<&str> {
        self.proof.as_ref().map(|p| p.master_id.as_str())
    }

    /// Our tagged public identity key, base64 (`publicIdentityKey`).
    pub fn public_key_b64(&self) -> String {
        B64.encode(self.keys.public.to_bytes())
    }

    /// `generateQr(token, now)`: `Z1@` + basE91. A re-link carries the re-link id and not the
    /// secret.
    pub fn generate_qr(&self, token: &str, now_ms: u64) -> String {
        LinkingQr {
            token: token.to_owned(),
            identity_key: self.keys.public,
            linking_secret: self.relink_id.is_none().then_some(self.secret),
            timestamp: now_ms,
            device_type: DeviceType::Pc,
            relink_id: self.relink_id.map(|r| r.to_vec()),
        }
        .to_qr_string()
    }

    /// `createCompanionLinkingProof(enc_link_data, enc_link_hmac)` for the base64 values of the
    /// scan answer's `link_data`.
    pub fn create_proof(
        &mut self,
        enc_link_data: &str,
        enc_link_hmac: &str,
    ) -> Result<ConfirmProof> {
        let data = tagged(enc_link_data, "enc_link_data is not base64")?;
        let hmac = tagged(enc_link_hmac, "enc_link_hmac is not base64")?;
        let proof = create_companion_linking_proof(
            &mut OsRng,
            &self.keys,
            &self.secret,
            &data,
            &hmac,
            DeviceType::Pc,
        )
        .map_err(|e| bad(&format!("linking proof: {e}")))?;
        let confirm = ConfirmProof {
            linking_metadata: B64.encode(&proof.linking_metadata),
            account_sign: B64.encode(&proof.account_signature),
            device_sign: B64.encode(proof.device_signature),
            public_key: self.public_key_b64(),
        };
        self.proof = Some(proof);
        Ok(confirm)
    }

    /// `completeDeviceLink(uid, {devices})`: checks the device list of the confirm answer
    /// against the primary's key and stores the link. `devices` is the `devices` object of the
    /// confirm `data` (`masterId, encIdentity, lastUpdateTs, encSignature, companions[]`).
    pub fn complete(&self, store: &TrustStore, uid: &str, devices: &Value) -> Result<()> {
        if uid.is_empty() || self.link_uid.as_deref().is_some_and(|u| u != uid) {
            return Err(bad(
                "the uid of the login does not match the uid of the stored link",
            ));
        }
        let proof = self
            .proof
            .as_ref()
            .ok_or_else(|| bad("no linking proof was made before the confirm"))?;
        let list = verify_server_device_list(devices, &proof.primary_identity)?;
        store.save(TrustRecord {
            master_id: proof.master_id.clone(),
            uid: uid.to_owned(),
            companion_id: proof.companion_id,
            linking_secret: B64.encode(self.secret),
            identity_public: B64.encode(self.keys.public.to_bytes()),
            identity_private: B64.encode(self.keys.private.to_bytes()),
            primary_identity: B64.encode(proof.primary_identity.to_bytes()),
            link_id: proof.link_id,
            linking_timestamp: proof.linking_timestamp,
            device_list: B64.encode(list),
            dormant: false,
        })
    }
}

fn text(v: &Value, k: &str) -> Option<String> {
    match v.get(k)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn int(v: &Value, k: &str) -> Option<u64> {
    match v.get(k)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Builds the `DeviceListProto` the wasm would build from the confirm answer's `devices`
/// (`toQualifiedDeviceList` + `zprotoTrustVerifyDeviceListFromStruct`) and verifies it.
///
/// The struct's `platform` uses the JS enum (`Mobile` 0, `Web` 1, `Pc` 2: the protobuf value is
/// that minus one). That mapping and the field names of `devices` are read from the bundle and
/// were not seen on the wire, so a failing list is tried once more with the protobuf values
/// given as they are. Returns the verified list bytes.
fn verify_server_device_list(devices: &Value, primary: &PublicKey) -> Result<Vec<u8>> {
    let master_id = text(devices, "masterId").ok_or_else(|| bad("device list without masterId"))?;
    let identity = tagged(
        &text(devices, "encIdentity").ok_or_else(|| bad("device list without encIdentity"))?,
        "encIdentity",
    )?;
    let signature = tagged(
        &text(devices, "encSignature").ok_or_else(|| bad("device list without encSignature"))?,
        "encSignature",
    )?;
    let timestamp =
        int(devices, "lastUpdateTs").ok_or_else(|| bad("device list without lastUpdateTs"))?;
    let companions = devices
        .get("companions")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);

    let build = |platform_offset: i32| -> Result<Vec<u8>> {
        let mut entries = Vec::with_capacity(companions.len());
        for c in companions {
            let platform =
                i32::try_from(int(c, "platform").ok_or_else(|| bad("companion without platform"))?)
                    .map_err(|_| bad("companion platform"))?;
            let device = CompanionDeviceProto {
                id: u32::try_from(int(c, "id").ok_or_else(|| bad("companion without id"))?)
                    .map_err(|_| bad("companion id"))?,
                identity_key: tagged(
                    &text(c, "encIdentity").ok_or_else(|| bad("companion without encIdentity"))?,
                    "companion key",
                )?,
                link_id: int(c, "linkId").ok_or_else(|| bad("companion without linkId"))?,
                platform: platform - platform_offset,
                status: i32::try_from(
                    int(c, "status").ok_or_else(|| bad("companion without status"))?,
                )
                .map_err(|_| bad("companion status"))?,
                account_sig: tagged(
                    &text(c, "encAccSign").unwrap_or_default(),
                    "companion account sign",
                )?,
                device_sig: tagged(
                    &text(c, "encDeviceSign")
                        .ok_or_else(|| bad("companion without encDeviceSign"))?,
                    "companion device sign",
                )?,
                expiration: int(c, "expireTs").unwrap_or(0),
            };
            entries.push(CompanionDataProto {
                data: device.encode_to_vec(),
            });
        }
        Ok(DeviceListProto {
            master_id: master_id.clone(),
            identity_key: identity.clone(),
            companion_list: entries,
            timestamp,
            signature: signature.clone(),
        }
        .encode_to_vec())
    };

    let mut last = None;
    for offset in [1, 0] {
        let bytes = build(offset)?;
        match verify_device_list(&bytes, primary) {
            Ok(_) => return Ok(bytes),
            Err(e) => last = Some(e),
        }
    }
    Err(bad(&format!(
        "the device list from the server does not verify: {}",
        last.map_or_else(String::new, |e| e.to_string())
    )))
}

/// A fake primary (the phone), for tests here and in `qr.rs`.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use zalo_sync::proto::{LinkingDataProto, LinkingMetadataProto};
    use zalo_sync::trust::{account_signature_message, device_list_signature_message, linking_mac};

    /// What the primary (phone) would send after scanning `qr`.
    pub(crate) struct Primary {
        pub keys: KeyPair,
        pub master_id: String,
    }

    impl Primary {
        pub fn new() -> Self {
            Self {
                keys: KeyPair::generate(&mut OsRng),
                master_id: "8412345678".into(),
            }
        }

        /// `link_data{enc_link_data, enc_link_hmac}` for the companion in `qr`.
        pub fn link_data(&self, qr: &LinkingQr, link_id: u64) -> (String, String) {
            let metadata = LinkingMetadataProto {
                master_id: self.master_id.clone(),
                primary_ik_public: self.keys.public.to_bytes().to_vec(),
                companion_ik_public: qr.identity_key.to_bytes().to_vec(),
                companion_id: 1,
                link_id,
                platform: 0,
            };
            let msg = account_signature_message(&metadata, &qr.identity_key);
            let account_signature = self.keys.private.sign(&mut OsRng, &[&msg]).to_vec();
            let data = LinkingDataProto {
                linking_metadata: Some(metadata),
                account_signature,
                linking_timestamp: 1_700_000_000_123,
            }
            .encode_to_vec();
            let secret = qr.linking_secret.expect("a first link carries the secret");
            let mac = linking_mac(&secret, &data, &self.keys.public);
            (B64.encode(&data), B64.encode(mac))
        }

        /// The `devices` object of the confirm answer, signed for `proof`'s companion.
        pub fn devices(&self, proof_b64: &ConfirmProof, link_id: u64, companion_pk: &str) -> Value {
            let meta_bytes = B64.decode(&proof_b64.linking_metadata).unwrap();
            let metadata = LinkingMetadataProto::decode(meta_bytes.as_slice()).unwrap();
            let companion = CompanionDeviceProto {
                id: 1,
                identity_key: B64.decode(companion_pk).unwrap(),
                link_id,
                platform: 1,
                status: 1,
                account_sig: B64.decode(&proof_b64.account_sign).unwrap(),
                device_sig: B64.decode(&proof_b64.device_sign).unwrap(),
                expiration: 1_800_000_000_000,
            };
            let mut list = DeviceListProto {
                master_id: metadata.master_id,
                identity_key: self.keys.public.to_bytes().to_vec(),
                companion_list: vec![CompanionDataProto {
                    data: companion.encode_to_vec(),
                }],
                timestamp: 1_700_000_000_500,
                signature: vec![],
            };
            let msg = device_list_signature_message(&list).unwrap();
            list.signature = self.keys.private.sign(&mut OsRng, &[&msg]).to_vec();
            serde_json::json!({
                "masterId": list.master_id,
                "encIdentity": B64.encode(&list.identity_key),
                "lastUpdateTs": list.timestamp,
                "encSignature": B64.encode(&list.signature),
                "companions": [{
                    "id": companion.id,
                    "linkId": companion.link_id.to_string(),
                    "encIdentity": companion_pk,
                    // The JS enum: Pc is 2.
                    "platform": 2,
                    "status": companion.status,
                    "expireTs": companion.expiration,
                    "encAccSign": proof_b64.account_sign,
                    "encDeviceSign": proof_b64.device_sign,
                }],
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::Primary;
    use super::*;

    #[test]
    fn config_reads_both_spellings_and_defaults_to_off() {
        let on = serde_json::json!({"setttings": {"authentication": {"trusted_device":
            {"self_g": 1, "qr_format_trust_device": 1, "logo_qr": 0}}}});
        assert_eq!(
            TrustConfig::from_server_info(&on),
            TrustConfig {
                self_g: true,
                qr_format_trust_device: true,
                logo_qr: false
            }
        );
        let web = serde_json::json!({"settings": {"authen": {"trusted_device":
            {"qr_format_trust_device": 1}}}});
        assert!(TrustConfig::from_server_info(&web).qr_format_trust_device);
        assert_eq!(
            TrustConfig::from_server_info(&serde_json::json!({})),
            TrustConfig::default()
        );
    }

    #[test]
    fn first_link_round_trip_stores_a_link_that_relinks() {
        let store = TrustStore::in_memory();
        let mut state = LinkingState::create(&store, None, None);
        assert!(!state.is_relink());
        let qr_text = state.generate_qr("zaloqr:v2_TOKEN", 1_700_000_000_000);
        assert!(qr_text.starts_with("Z1@"));
        let qr = LinkingQr::parse(&qr_text).unwrap();
        assert_eq!(qr.token, "zaloqr:v2_TOKEN");
        assert_eq!(qr.device_type, DeviceType::Pc);
        assert!(qr.linking_secret.is_some() && qr.relink_id.is_none());

        let primary = Primary::new();
        let (data, mac) = primary.link_data(&qr, 77);
        let proof = state.create_proof(&data, &mac).unwrap();
        assert_eq!(state.master_id(), Some("8412345678"));
        assert!(proof.append_to("https://x/y?code=1").contains("&encPK="));

        let devices = primary.devices(&proof, 77, &proof.public_key);
        state.complete(&store, "555", &devices).unwrap();
        let saved = store.latest().unwrap();
        assert_eq!((saved.uid.as_str(), saved.link_id), ("555", 77));

        // The next state is a re-link: no secret in the QR, a relink id instead.
        let again = LinkingState::create(&store, Some("8412345678"), None);
        assert!(again.is_relink());
        assert_eq!(again.link_uid(), Some("555"));
        let qr2 = LinkingQr::parse(&again.generate_qr("T2", 1)).unwrap();
        assert!(qr2.linking_secret.is_none());
        assert_eq!(qr2.relink_id.unwrap().len(), 32);
        assert_eq!(qr2.identity_key, qr.identity_key);
        // An unknown master id starts a new link.
        assert!(!LinkingState::create(&store, Some("nobody"), None).is_relink());
    }

    #[test]
    fn a_tampered_proof_or_list_is_refused() {
        let store = TrustStore::in_memory();
        let mut state = LinkingState::create(&store, None, None);
        let qr = LinkingQr::parse(&state.generate_qr("T", 1)).unwrap();
        let primary = Primary::new();
        let (data, mac) = primary.link_data(&qr, 5);
        // A wrong MAC.
        let bad_mac = B64.encode([0u8; 32]);
        assert!(state.create_proof(&data, &bad_mac).is_err());
        let proof = state.create_proof(&data, &mac).unwrap();

        // A list signed by another key.
        let other = Primary::new();
        let forged = other.devices(&proof, 5, &proof.public_key);
        assert!(state.complete(&store, "1", &forged).is_err());
        // A uid that differs from a re-link's uid, and a list that does not parse.
        assert!(state.complete(&store, "", &forged).is_err());
        assert!(
            state
                .complete(&store, "1", &serde_json::json!({"masterId": "1"}))
                .is_err()
        );
        assert!(store.latest().is_none());
    }

    #[test]
    fn complete_needs_a_proof() {
        let store = TrustStore::in_memory();
        let state = LinkingState::create(&store, None, None);
        assert!(state.complete(&store, "1", &serde_json::json!({})).is_err());
    }

    #[test]
    fn confirm_url_is_percent_encoded() {
        let p = ConfirmProof {
            linking_metadata: "a+b/c=".into(),
            account_sign: "x".into(),
            device_sign: "y".into(),
            public_key: "BQ==".into(),
        };
        assert_eq!(
            p.append_to("https://h/p?c=1"),
            "https://h/p?c=1&encLinkingMetaData=a%2Bb%2Fc%3D&encAccountSign=x&encDeviceSign=y&encPK=BQ%3D%3D"
        );
    }

    #[test]
    fn file_store_round_trips_with_private_permissions() {
        let dir = crate::testing::TempDir::new("trust");
        let path = dir.path().join("trust.json");
        let store = TrustStore::open(&path);
        let mut state = LinkingState::create(&store, None, None);
        let qr = LinkingQr::parse(&state.generate_qr("T", 1)).unwrap();
        let primary = Primary::new();
        let (data, mac) = primary.link_data(&qr, 9);
        let proof = state.create_proof(&data, &mac).unwrap();
        state
            .complete(&store, "7", &primary.devices(&proof, 9, &proof.public_key))
            .unwrap();

        let reopened = TrustStore::open(&path);
        assert_eq!(reopened.latest().unwrap().uid, "7");
        reopened.set_dormant("7").unwrap();
        assert!(TrustStore::open(&path).latest().unwrap().dormant);
        reopened.delete_uid("7").unwrap();
        assert!(TrustStore::open(&path).latest().is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(!format!("{:?}", reopened.latest()).contains("private"));
    }

    #[test]
    fn a_corrupt_stored_link_is_dropped() {
        let store = TrustStore::in_memory();
        store
            .save(TrustRecord {
                master_id: "m".into(),
                uid: "9".into(),
                companion_id: 1,
                linking_secret: "!!".into(),
                identity_public: String::new(),
                identity_private: String::new(),
                primary_identity: String::new(),
                link_id: 1,
                linking_timestamp: 1,
                device_list: String::new(),
                dormant: false,
            })
            .unwrap();
        assert!(!LinkingState::create(&store, None, Some("9")).is_relink());
        assert!(store.latest().is_none());
    }
}
