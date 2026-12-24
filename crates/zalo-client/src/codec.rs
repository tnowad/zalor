//! The seam between the transport and `zalo-proto`'s ciphers.
//!
//! [`ApiClient`](crate::ApiClient) never touches key material. It hands the
//! plaintext JSON of a request to a [`RequestCodec`], puts the returned
//! fields on the wire, and gives the response's `data` string back to the
//! same codec together with the fields it produced.
//!
//! The implementations, over `zalo-proto`'s ciphers:
//!
//! | Codec | Used for | `encode_params` | `decode_response` |
//! |---|---|---|---|
//! | [`ParamCodec`] | `reqqr`, `getLoginInfo`, `loginByPasswv2`, ... (docs/re/pc-network.md §2.3) | a fresh `ParamCipher` per call: `zcid, zcid_ext, enc_ver, params, type, client_version, signkey` (signed with the `api` tag) | rebuild the per-request key from the `zcid`/`zcid_ext` in `request.fields` and AES-256-CBC decrypt |
//! | [`SignedPlainCodec`] | `getServerInfo`, and the retry after error 19000 | the JSON object's fields as strings (the caller includes `type` and `client_version`), plus `signkey` | never called in practice (`data` is an object); identity |
//! | [`SessionCodec`] | everything after login (§2.2) | `params = base64(AES-CBC(zpw_enk, iv0, json))` | AES-CBC decrypt with `zpw_enk` |

use thiserror::Error;

mod param;
mod plain;
mod session;

#[cfg(test)]
mod proto_tests;

pub use param::{ParamCodec, ParamEntropy, SystemEntropy, ZCID_EXT_LEN, decrypt_request_params};
pub use plain::SignedPlainCodec;
pub use session::SessionCodec;

/// Failure inside a [`RequestCodec`].
#[derive(Debug, Error)]
pub enum CodecError {
    /// The payload could not be encrypted or signed.
    #[error("encode failed: {0}")]
    Encode(String),
    /// The response `data` could not be decrypted (official client: 18060).
    #[error("decode failed: {0}")]
    Decode(String),
    /// The codec needs state it does not have (no session key, no imei, ...).
    #[error("codec not ready: {0}")]
    NotReady(String),
}

/// The wire fields produced by [`RequestCodec::encode_params`].
///
/// `fields` go into the query string for GET and into the
/// `application/x-www-form-urlencoded` body for POST, in order. Fields that
/// must stay unsigned (`nretry`, `zpw_ver`, ...) are added by the caller after
/// these, never by the codec.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EncodedParams {
    pub fields: Vec<(String, String)>,
}

zalo_redact::redacted_debug!(
    struct EncodedParams {}
);

impl EncodedParams {
    pub fn new(fields: Vec<(String, String)>) -> Self {
        Self { fields }
    }

    /// The value of the first field called `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Encrypts request parameters and decrypts response `data`.
///
/// `api` is the lower-case signkey tag (`reqqr`, `getlogininfo`,
/// `getserverinfo`, ...); session codecs ignore it. `json` is the plaintext
/// JSON object (`JSON.stringify(params)` in the official client).
///
/// `decode_response` receives the [`EncodedParams`] returned for the same
/// request, because the pre-login cipher derives a new key per request and
/// the response is encrypted with that key. `data` is the raw `data` string of
/// the outer envelope (it may still be percent-encoded). The result is the
/// decrypted UTF-8 text, usually JSON.
pub trait RequestCodec: Send + Sync {
    fn encode_params(&self, api: &str, json: &str) -> Result<EncodedParams, CodecError>;
    fn decode_response(&self, request: &EncodedParams, data: &str) -> Result<String, CodecError>;
}

impl<C: RequestCodec + ?Sized> RequestCodec for &C {
    fn encode_params(&self, api: &str, json: &str) -> Result<EncodedParams, CodecError> {
        (**self).encode_params(api, json)
    }
    fn decode_response(&self, request: &EncodedParams, data: &str) -> Result<String, CodecError> {
        (**self).decode_response(request, data)
    }
}

impl<C: RequestCodec + ?Sized> RequestCodec for std::sync::Arc<C> {
    fn encode_params(&self, api: &str, json: &str) -> Result<EncodedParams, CodecError> {
        (**self).encode_params(api, json)
    }
    fn decode_response(&self, request: &EncodedParams, data: &str) -> Result<String, CodecError> {
        (**self).decode_response(request, data)
    }
}

/// The codecs the login flow needs.
///
/// `pre_login` is the `ParamCipher` codec. `signed_plain` signs plaintext
/// fields; it is used for `getServerInfo` and as the fallback when the server
/// answers 19000 ("encryption refused", docs/re/pc-network.md §2.3).
pub struct LoginCodecs<'a> {
    pub pre_login: &'a dyn RequestCodec,
    pub signed_plain: &'a dyn RequestCodec,
}

/// A JSON object that keeps its fields in insertion order.
///
/// The official client builds request params as JS object literals and
/// `JSON.stringify`s them, so the plaintext keeps the literal's order
/// (`docs/re/capture-2026-12-06-qr-login.md` §2.2). `serde_json::Value`
/// sorts object keys (the workspace does not enable `preserve_order`), so
/// requests are built with this type instead. Nested values added with
/// [`Params::with`] are plain [`serde_json::Value`]s (their object keys come
/// out sorted); use [`Params::with_ordered`] for a nested value whose key
/// order matters (e.g. a list of `Params`).
#[derive(Clone, Default, PartialEq)]
pub struct Params(Vec<(String, Field)>);

impl std::fmt::Debug for Params {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Params(..)")
    }
}

/// One field's value: a [`serde_json::Value`], or JSON text serialized up
/// front so that nested objects keep their field order (with its parsed
/// `Value`, for [`Params::get`]).
#[derive(Clone)]
enum Field {
    Value(serde_json::Value),
    Raw(Box<serde_json::value::RawValue>, serde_json::Value),
}

zalo_redact::redacted_debug!(
    enum Field {
        Raw,
    },
    nested { Value }
);

impl Field {
    fn raw(text: Box<serde_json::value::RawValue>) -> Result<Self, serde_json::Error> {
        let value = serde_json::from_str(text.get())?;
        Ok(Field::Raw(text, value))
    }

    fn value(&self) -> &serde_json::Value {
        match self {
            Field::Value(v) | Field::Raw(_, v) => v,
        }
    }
}

impl PartialEq for Field {
    /// Equal when they serialize to the same JSON text (key order counts).
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Field::Value(a), Field::Value(b)) => a == b,
            (Field::Raw(a, _), Field::Raw(b, _)) => a.get() == b.get(),
            (Field::Raw(r, _), Field::Value(v)) | (Field::Value(v), Field::Raw(r, _)) => {
                serde_json::to_string(v).is_ok_and(|s| s == r.get())
            }
        }
    }
}

impl serde::Serialize for Field {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Field::Value(v) => v.serialize(s),
            Field::Raw(r, _) => r.serialize(s),
        }
    }
}

impl Params {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `key` (builder style). See [`Params::set`].
    #[must_use]
    pub fn with(mut self, key: impl Into<String>, value: impl Into<serde_json::Value>) -> Self {
        self.set(key, value);
        self
    }

    /// Appends `key` with a value whose nested key order is kept (builder
    /// style). See [`Params::set_ordered`].
    #[must_use]
    pub fn with_ordered(
        mut self,
        key: impl Into<String>,
        value: &(impl serde::Serialize + ?Sized),
    ) -> Self {
        self.set_ordered(key, value);
        self
    }

    /// Replaces `key`'s value in place, or appends it at the end.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<serde_json::Value>) {
        self.put(key.into(), Field::Value(value.into()));
    }

    /// Like [`Params::set`], but `value` is serialized now and sent as is,
    /// so nested objects keep the order their `Serialize` impl writes
    /// (`Params`, structs, ...) instead of being sorted. A value that fails
    /// to serialize is sent as `null`.
    pub fn set_ordered(
        &mut self,
        key: impl Into<String>,
        value: &(impl serde::Serialize + ?Sized),
    ) {
        let field = serde_json::value::to_raw_value(value)
            .and_then(Field::raw)
            .unwrap_or(Field::Value(serde_json::Value::Null));
        self.put(key.into(), field);
    }

    fn put(&mut self, key: String, value: Field) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => *v = value,
            None => self.0.push((key, value)),
        }
    }

    /// `key`'s value. For ordered fields this is the parsed copy, whose
    /// nested objects are key-sorted; the wire text keeps the order.
    pub fn get(&self, key: &str) -> Option<&serde_json::Value> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.value())
    }

    /// The field names, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(k, _)| k.as_str())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `JSON.stringify(params)`: compact, fields in order.
    pub fn to_json(&self) -> String {
        // Serializing strings, numbers and `Value`s into a `Vec` cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Parses a JSON object, keeping its field order; nested objects and
    /// arrays are kept as text, so their order survives too.
    pub fn from_json(json: &str) -> Result<Self, CodecError> {
        let raw: RawParams =
            serde_json::from_str(json).map_err(|e| CodecError::Encode(e.to_string()))?;
        let mut p = Params::new();
        for (k, v) in raw.0 {
            let field = if v.get().starts_with(['{', '[']) {
                Field::raw(v)
            } else {
                serde_json::from_str(v.get()).map(Field::Value)
            }
            .map_err(|e| CodecError::Encode(e.to_string()))?;
            p.put(k, field);
        }
        Ok(p)
    }
}

impl From<serde_json::Map<String, serde_json::Value>> for Params {
    fn from(map: serde_json::Map<String, serde_json::Value>) -> Self {
        Self(map.into_iter().map(|(k, v)| (k, Field::Value(v))).collect())
    }
}

impl<K: Into<String>, V: Into<serde_json::Value>> FromIterator<(K, V)> for Params {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut p = Self::new();
        for (k, v) in iter {
            p.set(k, v);
        }
        p
    }
}

impl serde::Serialize for Params {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap as _;
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

impl<'de> serde::Deserialize<'de> for Params {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Params;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Params, A::Error> {
                let mut p = Params::new();
                while let Some((k, v)) = map.next_entry::<String, serde_json::Value>()? {
                    p.set(k, v);
                }
                Ok(p)
            }
        }
        d.deserialize_map(Visitor)
    }
}

/// A JSON object's fields as unparsed text, in order (`serde_json` only).
struct RawParams(Vec<(String, Box<serde_json::value::RawValue>)>);

impl<'de> serde::Deserialize<'de> for RawParams {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = RawParams;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<RawParams, A::Error> {
                let mut fields = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    fields.push(entry);
                }
                Ok(RawParams(fields))
            }
        }
        d.deserialize_map(Visitor)
    }
}

/// Flatten a JSON object into string fields the way the official client's
/// `_constructUrlParams` does: strings as-is, everything else as JSON text.
/// Fields keep the object's order.
///
/// Handy for signed-plain codecs. Non-objects are an error.
pub fn json_object_fields(json: &str) -> Result<Vec<(String, String)>, CodecError> {
    let params = Params::from_json(json)
        .map_err(|_| CodecError::Encode("params must be a JSON object".into()))?;
    Ok(params
        .0
        .into_iter()
        .map(|(k, v)| {
            let s = match v {
                Field::Value(serde_json::Value::String(s)) => s,
                Field::Value(other) => other.to_string(),
                Field::Raw(r, _) => r.get().to_owned(),
            };
            (k, s)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_fields_stringify_like_js() {
        let f = json_object_fields(r#"{"a":"x","b":1,"c":true,"d":null}"#).unwrap();
        assert_eq!(
            f,
            vec![
                ("a".into(), "x".into()),
                ("b".into(), "1".into()),
                ("c".into(), "true".into()),
                ("d".into(), "null".into()),
            ]
        );
        assert!(json_object_fields("[1]").is_err());
        // Insertion order, not alphabetical (getServerInfo's official order).
        let f = json_object_fields(
            r#"{"imei":"i","type":25,"client_version":698,"computer_name":"c","sp_mtn":-1,"bkt":-1}"#,
        )
        .unwrap();
        let keys: Vec<_> = f.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "imei",
                "type",
                "client_version",
                "computer_name",
                "sp_mtn",
                "bkt"
            ]
        );
    }

    #[test]
    fn params_keep_insertion_order() {
        let mut p = Params::new()
            .with("language", "vi")
            .with("client_time", 1)
            .with("imei", "x");
        p.set("client_time", 2);
        p.set("a", true);
        assert_eq!(
            p.to_json(),
            r#"{"language":"vi","client_time":2,"imei":"x","a":true}"#
        );
        assert_eq!(Params::from_json(&p.to_json()).unwrap(), p);
        assert_eq!(p.get("imei"), Some(&serde_json::json!("x")));
        assert_eq!(p.len(), 4);
        assert!(Params::from_json("1").is_err());
    }

    #[test]
    fn ordered_nested_values_keep_their_order() {
        let item = Params::new().with("message", "m").with("clientId", 5);
        let mut p = Params::new()
            .with_ordered("list", std::slice::from_ref(&item))
            .with("toid", "u1");
        assert_eq!(
            p.to_json(),
            r#"{"list":[{"message":"m","clientId":5}],"toid":"u1"}"#
        );
        // A plain `Value` sorts the nested keys.
        let sorted =
            Params::new().with("list", serde_json::json!([{"message": "m", "clientId": 5}]));
        assert_eq!(
            sorted.to_json(),
            r#"{"list":[{"clientId":5,"message":"m"}]}"#
        );
        assert_eq!(
            p.get("list"),
            Some(&serde_json::json!([{"message": "m", "clientId": 5}]))
        );
        // Parsing and flattening keep the nested order too.
        assert_eq!(Params::from_json(&p.to_json()).unwrap(), p);
        assert_eq!(
            json_object_fields(&p.to_json()).unwrap()[0].1,
            r#"[{"message":"m","clientId":5}]"#
        );
        // Replacing keeps the slot.
        p.set_ordered("list", &item);
        assert_eq!(p.keys().collect::<Vec<_>>(), ["list", "toid"]);
        assert_eq!(
            p.to_json(),
            r#"{"list":{"message":"m","clientId":5},"toid":"u1"}"#
        );
    }

    #[test]
    fn encoded_params_lookup() {
        let p = EncodedParams::new(vec![("zcid".into(), "AB".into())]);
        assert_eq!(p.get("zcid"), Some("AB"));
        assert_eq!(p.get("params"), None);
    }
}
