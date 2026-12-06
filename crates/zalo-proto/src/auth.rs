//! Pre-login request protection: `ParamCipher` (`enc_ver = "v2"`) and `signkey`.
//!
//! Ported from zca-js@7d514b9c1b761521d5763a391858efe64b291430
//! `src/utils.ts` (`ParamsEncryptor`, `getSignKey`, `decryptResp`) and
//! `src/apis/login.ts` (`getEncryptParam`)
//! (MIT, Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, `JustKemForFun`).
//! Checked against the official client: `docs/re/pc-network.md` §2.3
//! (Zalo PC 26.11.20, DLMS module `fBUP` class `C`, `getSignKey`, `decryptResp`).
//!
//! ```text
//! zcid       = UPPER(hex(AES-256-CBC(PARAM_CIPHER_KEY, iv=0, "<type>,<imei>,<ts_ms>")))
//! h          = UPPER(md5_hex(zcid_ext))
//! encryptKey = even(h)[0:8] + even(zcid)[0:12] + reverse(odd(zcid))[0:12]
//! params     = base64(AES-256-CBC(utf8(encryptKey), iv=0, JSON))
//! signkey    = md5_hex("zsecure" + api_name + values sorted by key)
//! ```
//!
//! Randomness and time are inputs: the caller supplies `zcid_ext` (the client
//! uses `Math.random().toString(16)`, 6..12 hex chars) and the millisecond
//! timestamp (`Date.now()`).
//!
//! Differences from zca-js: zca-js hard-codes `type = 30` (web) for `zcid` and
//! `type`; Zalo PC 26.11.20 uses its per-OS `apiType` (23/24/25, see
//! [`crate::ZpwType`]), so `zpw_type` is a parameter here.
//!
//! Plaintext field order: the official client `JSON.stringify`s the params
//! object in insertion order (reqqr `{language, client_time, imei,
//! computer_name, logged_uids, self_g, qr_form}`, getLoginInfo `{imei,
//! computer_name, language, ts}`, `docs/re/capture-2026-12-06-qr-login.md`
//! §2.2). [`ParamCipher::encrypt`] takes the text as given; build it in that
//! order.

use serde::Serialize;
use serde_json::Value;

use crate::crypto::{CbcKey, CipherError, md5_hex};
use crate::session::{ResponseError, decode_envelope};

/// `zsecureSecrets().getParamCipherKey()` (VLMS module `5NUA`): 32 ASCII
/// bytes used directly as an AES-256 key.
pub const PARAM_CIPHER_KEY: &[u8; 32] = b"3FC4F0D2AB50057BCE0D90D9187A22B1";

/// Value of the `enc_ver` request field.
pub const ENC_VER: &str = "v2";

/// Errors from [`ParamCipher::new`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ParamCipherError {
    /// The official `createZcid` refuses a falsy `type`, `imei` or timestamp.
    #[error("ParamCipher needs a non-zero type, a non-empty imei and a non-zero timestamp")]
    MissingInput,
    /// [`ParamCipher::from_parts`] got a `zcid` too short (or not ASCII) to
    /// derive a 32-byte key from.
    #[error("zcid does not yield a 32-byte key")]
    InvalidZcid,
}

/// `zcid = UPPER(hex(AES-256-CBC(PARAM_CIPHER_KEY, iv=0, "type,imei,ts")))`.
pub fn zcid(zpw_type: u32, imei: &str, ts_ms: u64) -> String {
    let key = CbcKey::K256(*PARAM_CIPHER_KEY);
    let ct = key.encrypt(format!("{zpw_type},{imei},{ts_ms}").as_bytes());
    crate::crypto::hex_lower(&ct).to_ascii_uppercase()
}

/// The per-request AES-256 key (32 ASCII characters):
/// `even(UPPER(md5(zcid_ext)))[0:8] + even(zcid)[0:12] + reverse(odd(zcid))[0:12]`.
///
/// Like the JS original, this works on characters and silently yields a shorter
/// key if `zcid` has fewer than 24 characters; a real `zcid` is at least 32.
pub fn derive_encrypt_key(zcid: &str, zcid_ext: &str) -> String {
    let h = md5_hex(zcid_ext.as_bytes()).to_ascii_uppercase();
    let zcid: Vec<char> = zcid.chars().collect();
    let even_h = h.chars().step_by(2).take(8);
    let even_z = zcid.iter().step_by(2).take(12);
    let odd_z: Vec<char> = zcid.iter().skip(1).step_by(2).copied().collect();
    even_h
        .chain(even_z.copied())
        .chain(odd_z.into_iter().rev().take(12))
        .collect()
}

/// `getSignKey(apiName, params)`: `md5_hex("zsecure" + api_name + concat(values sorted by key))`.
///
/// `api_name` is the lower-case tag (`getserverinfo`, `getlogininfo`, `reqqr`, …).
/// `params` must be exactly the fields that are sent and signed; for a
/// `ParamCipher` request those are `zcid, zcid_ext, enc_ver, params, type,
/// client_version` (fields appended later, such as `nretry`, `ref`, `zpw_ver`,
/// `zpw_type`, are not signed). Values are given as the strings JavaScript
/// would concatenate (numbers in decimal). Keys are ordered like JS
/// `Array.prototype.sort` (UTF-16 code units); duplicate keys keep their input order.
pub fn signkey<I, K, V>(api_name: &str, params: I) -> String
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut pairs: Vec<(K, V)> = params.into_iter().collect();
    pairs.sort_by(|a, b| a.0.as_ref().encode_utf16().cmp(b.0.as_ref().encode_utf16()));
    let mut s = String::from("zsecure");
    s.push_str(api_name);
    for (_, v) in &pairs {
        s.push_str(v.as_ref());
    }
    md5_hex(s.as_bytes())
}

/// One request's `ParamCipher` state (`new C({type, imei, firstLaunchTime})`).
///
/// The official client builds a fresh one per request, with `Date.now()` as the
/// timestamp, and decrypts that request's response with the same key.
#[derive(Clone)]
pub struct ParamCipher {
    zcid: String,
    zcid_ext: String,
    encrypt_key: String,
    key: CbcKey,
}

impl std::fmt::Debug for ParamCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // zcid encrypts `type,imei,time` under a public key, and zcid plus
        // zcid_ext derive the request key: neither belongs in logs.
        f.debug_struct("ParamCipher")
            .field(
                "zcid",
                &format_args!("<redacted, {} chars>", self.zcid.len()),
            )
            .field(
                "zcid_ext",
                &format_args!("<redacted, {} chars>", self.zcid_ext.len()),
            )
            .finish_non_exhaustive()
    }
}

impl ParamCipher {
    /// `zpw_type` is the client's `apiType` (e.g. [`crate::ZpwType::Linux`]`.code()`),
    /// `ts_ms` the request time in milliseconds, `zcid_ext` a random hex string.
    pub fn new(
        zpw_type: u32,
        imei: &str,
        ts_ms: u64,
        zcid_ext: &str,
    ) -> Result<Self, ParamCipherError> {
        if zpw_type == 0 || imei.is_empty() || ts_ms == 0 {
            return Err(ParamCipherError::MissingInput);
        }
        Self::from_parts(zcid(zpw_type, imei, ts_ms), zcid_ext.to_owned())
    }

    /// Rebuild from an existing `zcid` / `zcid_ext` pair (e.g. one seen in a capture).
    ///
    /// Fails unless the derived key is exactly 32 bytes, which needs a `zcid` of
    /// at least 24 ASCII characters (a real one has 32 or more).
    pub fn from_parts(zcid: String, zcid_ext: String) -> Result<Self, ParamCipherError> {
        let encrypt_key = derive_encrypt_key(&zcid, &zcid_ext);
        let key: [u8; 32] = encrypt_key
            .as_bytes()
            .try_into()
            .map_err(|_| ParamCipherError::InvalidZcid)?;
        Ok(Self {
            zcid,
            zcid_ext,
            encrypt_key,
            key: CbcKey::K256(key),
        })
    }

    pub fn zcid(&self) -> &str {
        &self.zcid
    }

    pub fn zcid_ext(&self) -> &str {
        &self.zcid_ext
    }

    /// The derived per-request key (`enk` in the JS), as ASCII.
    pub fn encrypt_key(&self) -> &str {
        &self.encrypt_key
    }

    /// `base64(AES-256-CBC(encryptKey, iv=0, plaintext))`: the `params` value.
    pub fn encrypt(&self, plaintext: &str) -> String {
        self.key.encrypt_b64(plaintext)
    }

    /// `encrypt(JSON.stringify(value))`.
    pub fn encrypt_json<T: Serialize + ?Sized>(
        &self,
        value: &T,
    ) -> Result<String, serde_json::Error> {
        Ok(self.encrypt(&serde_json::to_string(value)?))
    }

    /// Decrypt a response `data` string (percent-escapes allowed) with this
    /// request's key. Official `decryptResp(enk, …)` and zca-js both use the
    /// per-request `encryptKey` here, not `zpw_enk`.
    pub fn decrypt(&self, data: &str) -> Result<String, CipherError> {
        self.key.decrypt_b64(data)
    }

    /// Decode a full response body with [`crate::session::decode_envelope`].
    ///
    /// The official client maps a decryption failure to error 18060
    /// (`INVALID_ENCRYPTION_PROTOCOL`); here it is a [`ResponseError::Cipher`].
    pub fn decode_response(&self, body: &[u8]) -> Result<Value, ResponseError> {
        decode_envelope(body, |data| self.decrypt(data))
    }

    /// The signed field set for an encrypted request
    /// (`encryptParam(params, apiName)`): `zcid, zcid_ext, enc_ver, params,
    /// type, client_version, signkey`, in that order. Append unsigned extras
    /// (`nretry`, `zpw_ver`, …) after these.
    pub fn request_params(
        &self,
        api_name: &str,
        plaintext: &str,
        zpw_type: u32,
        zpw_ver: u32,
    ) -> Vec<(&'static str, String)> {
        let mut out = vec![
            ("zcid", self.zcid.clone()),
            ("zcid_ext", self.zcid_ext.clone()),
            ("enc_ver", ENC_VER.to_owned()),
            ("params", self.encrypt(plaintext)),
            ("type", zpw_type.to_string()),
            ("client_version", zpw_ver.to_string()),
        ];
        let sig = signkey(api_name, out.iter().map(|(k, v)| (*k, v.as_str())));
        out.push(("signkey", sig));
        out
    }
}
