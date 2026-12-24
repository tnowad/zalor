//! Post-login session cipher keyed by `zpw_enk`, plus decoding of the
//! `{error_code, error_message, data}` response envelope.
//!
//! Ported from zca-js@7d514b9c1b761521d5763a391858efe64b291430
//! `src/utils.ts` (`encodeAES`, `decodeAES`, `handleZaloResponse`)
//! (MIT, Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, `JustKemForFun`).
//! Checked against the official client: `docs/re/pc-network.md` §2.2
//! (`encodeAES` / `decodeAES`; the module id is build-specific: `z0WU` in the
//! static analysis, `z/wE` in the 26.11.20 build captured on 2026-12-06).
//!
//! ```text
//! key    = base64decode(zpw_enk)                 // 16 B in practice, 24/32 accepted
//! params = base64(AES-CBC(key, iv=0, PKCS7, utf8(JSON)))
//! resp   = {error_code, error_message, data: urlenc(base64(AES-CBC(key, iv=0, JSON)))}
//! ```

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::crypto::{BASE64, CbcKey, CipherError};
use base64::Engine as _;

/// Errors from building a [`SessionCipher`].
#[derive(Debug, thiserror::Error)]
pub enum SessionKeyError {
    #[error("zpw_enk is not base64: {0}")]
    Base64(#[from] base64::DecodeError),
    /// pc-network.md §2.2: `CryptoJS` picks AES-128/192/256 from the key size.
    #[error("session key must be 16, 24 or 32 bytes, got {0}")]
    Length(usize),
}

/// Errors from decoding an API response envelope.
#[derive(thiserror::Error)]
pub enum ResponseError {
    /// The body is not JSON.
    #[error("invalid response JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// JSON, but not an envelope (not an object, no usable `error_code`).
    #[error("malformed response envelope: {0}")]
    Envelope(String),
    #[error("cannot decrypt response data: {0}")]
    Cipher(#[from] CipherError),
    /// A non-zero `error_code`, from either the outer or the decrypted inner envelope.
    #[error("server error {code}: {message}")]
    Server {
        code: i64,
        message: String,
        /// The envelope's `data`, if any (e.g. `time_left` on rate limits).
        data: Option<Value>,
    },
}

zalo_redact::redacted_debug!(
    enum ResponseError {
        Json,
        Envelope,
        Cipher,
        Server,
    }
);

/// AES-CBC cipher for every post-login request (`params=`) and response (`data`).
#[derive(Clone)]
pub struct SessionCipher {
    key: CbcKey,
}

impl std::fmt::Debug for SessionCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionCipher")
            .field("key_len", &self.key.len())
            .finish_non_exhaustive()
    }
}

impl SessionCipher {
    /// Build from the base64 `zpw_enk` returned by `getLoginInfo`.
    pub fn from_enk(zpw_enk: &str) -> Result<Self, SessionKeyError> {
        let raw = BASE64.decode(zpw_enk.trim())?;
        Self::from_key(&raw)
    }

    /// Build from raw key bytes (16, 24 or 32).
    pub fn from_key(key: &[u8]) -> Result<Self, SessionKeyError> {
        CbcKey::from_slice(key)
            .map(|key| Self { key })
            .ok_or(SessionKeyError::Length(key.len()))
    }

    /// Key length in bytes.
    pub fn key_len(&self) -> usize {
        self.key.len()
    }

    /// Encrypt a plaintext (normally a JSON string) into the base64 `params`
    /// value. The caller URL-encodes it when placing it in a query or form body.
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

    /// Decrypt a response `data` string. Percent-escapes are decoded first
    /// (`decodeURIComponent`), so the raw value from the body can be passed.
    pub fn decrypt(&self, data: &str) -> Result<String, CipherError> {
        self.key.decrypt_b64(data)
    }

    /// [`Self::decrypt`] followed by `JSON.parse`.
    pub fn decrypt_json<T: DeserializeOwned>(&self, data: &str) -> Result<T, CipherError> {
        Ok(serde_json::from_str(&self.decrypt(data)?)?)
    }

    /// Decode a full HTTP response body; see [`decode_envelope`].
    pub fn decode_response(&self, body: &[u8]) -> Result<Value, ResponseError> {
        decode_envelope(body, |data| self.decrypt(data))
    }
}

/// Decode a `{error_code, error_message, data}` response body.
///
/// 1. The body must be a JSON object. Its code is checked by
///    [`check_envelope`]; a non-zero code is returned as
///    [`ResponseError::Server`].
/// 2. If `data` is a string it is decrypted with `decrypt` and handed to
///    [`decode_inner`]: a second envelope (zca-js `handleZaloResponse`) is
///    checked the same way and its `data` (or `null`) returned, other JSON is
///    returned whole, and text that is not JSON comes back as a string.
/// 3. Any other `data` is returned unchanged: a few endpoints (e.g. `keepalive`)
///    answer in plain JSON (the official client's `isJSONString` check).
///
/// This is the one envelope decoder; `zalo-client` uses [`decode_outer`] and
/// [`decode_inner`] around its own codecs.
pub fn decode_envelope(
    body: &[u8],
    decrypt: impl FnOnce(&str) -> Result<String, CipherError>,
) -> Result<Value, ResponseError> {
    match decode_outer(body)? {
        Value::String(enc) => decode_inner(&decrypt(&enc)?),
        data => Ok(data),
    }
}

/// Parses a response body and checks its outer envelope ([`check_envelope`]),
/// returning `data` (still encrypted if it is a string).
pub fn decode_outer(body: &[u8]) -> Result<Value, ResponseError> {
    check_envelope(serde_json::from_slice(body)?)
}

/// Interprets decrypted `data` text: an object with an `error_code` is an
/// inner envelope and goes through [`check_envelope`]; other JSON is returned
/// whole; text that is not JSON is returned as [`Value::String`] (some
/// endpoints encrypt a bare string).
pub fn decode_inner(text: &str) -> Result<Value, ResponseError> {
    match serde_json::from_str::<Value>(text) {
        Ok(inner @ Value::Object(_)) if inner.get("error_code").is_some() => check_envelope(inner),
        Ok(inner) => Ok(inner),
        Err(_) => Ok(Value::String(text.to_owned())),
    }
}

/// Checks one envelope layer and returns its `data` (`null` if absent).
///
/// Lenient in the ways the server is inconsistent:
/// - `error_code` may be a number or a numeric string (`"19000"`);
/// - without `error_code`, `error` is used instead, with `errorMsg` as the
///   message. The QR confirm long-poll answers "not confirmed yet" as
///   `{error:-10, errorMsg}` (`docs/re/capture-2026-12-06-qr-login.md` §2.3),
///   and the official client reads `error` before `error_code` there.
///
/// An object with neither field, or a code that is not an integer, is
/// [`ResponseError::Envelope`].
pub fn check_envelope(v: Value) -> Result<Value, ResponseError> {
    let Value::Object(mut map) = v else {
        return Err(ResponseError::Envelope("not an object".into()));
    };
    let code = match (map.get("error_code"), map.get("error")) {
        (Some(c), _) => parse_code("error_code", c)?,
        (None, Some(c)) => parse_code("error", c)?,
        (None, None) => return Err(ResponseError::Envelope("missing error_code".into())),
    };
    let data = map.remove("data").unwrap_or(Value::Null);
    if code != 0 {
        let message = ["error_message", "errorMsg"]
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned();
        return Err(ResponseError::Server {
            code,
            message,
            data: (!data.is_null()).then_some(data),
        });
    }
    Ok(data)
}

fn parse_code(field: &str, v: &Value) -> Result<i64, ResponseError> {
    let bad = || ResponseError::Envelope(format!("bad {field} {v}"));
    match v {
        Value::Number(n) => n.as_i64().ok_or_else(bad),
        Value::String(s) => s.trim().parse().map_err(|_| bad()),
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_decrypt(_: &str) -> Result<String, CipherError> {
        unreachable!("plain data is not decrypted")
    }

    #[test]
    fn lenient_codes() {
        let ok = decode_envelope(br#"{"error_code":"0","data":{"a":1}}"#, no_decrypt).unwrap();
        assert_eq!(ok, json!({"a": 1}));
        match decode_envelope(br#"{"error_code":"19000","error_message":"x"}"#, no_decrypt) {
            Err(ResponseError::Server {
                code: 19000,
                message,
                data: None,
            }) => {
                assert_eq!(message, "x");
            }
            other => panic!("{other:?}"),
        }
        // The QR confirm "still waiting" shape.
        match decode_envelope(br#"{"error":-10,"errorMsg":"wait"}"#, no_decrypt) {
            Err(ResponseError::Server {
                code: -10, message, ..
            }) => assert_eq!(message, "wait"),
            other => panic!("{other:?}"),
        }
        // error_code wins over error.
        assert!(decode_envelope(br#"{"error_code":0,"error":-10}"#, no_decrypt).is_ok());
        // The rate-limit data comes back with the error.
        match check_envelope(json!({"error_code": 7, "data": {"time_left": 3}})) {
            Err(ResponseError::Server { data: Some(d), .. }) => assert_eq!(d["time_left"], 3),
            other => panic!("{other:?}"),
        }
        for bad in [
            &b"{}"[..],
            br#"{"error_code":"x"}"#,
            br#"{"error":true}"#,
            b"[]",
        ] {
            assert!(
                matches!(
                    decode_envelope(bad, no_decrypt),
                    Err(ResponseError::Envelope(_))
                ),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        assert!(matches!(
            decode_outer(b"<html>"),
            Err(ResponseError::Json(_))
        ));
    }

    #[test]
    fn inner_text_shapes() {
        assert_eq!(decode_inner("not json").unwrap(), json!("not json"));
        assert_eq!(decode_inner("[1]").unwrap(), json!([1]));
        assert_eq!(decode_inner(r#"{"uid":"1"}"#).unwrap(), json!({"uid": "1"}));
        assert_eq!(
            decode_inner(r#"{"error_code":0,"data":{"x":2}}"#).unwrap(),
            json!({"x": 2})
        );
    }
}
