//! Serde helpers for the shapes Zalo's JSON uses (`docs/re/web-api-catalog.md` §9):
//!
//! - [`JsonString`]: a field whose value is a JSON document inside a string
//!   (`gridVerMap`, `msgInfos`, `threadIdLocalMsgId`, `globalUids`, the
//!   `getrecentv2` `data`, ...).
//! - [`NumStr`]: ids and message ids, sent as decimal strings but sometimes as
//!   numbers; kept as text, parsed on demand.
//! - [`IntOrStr`]: fields that are an int in one call and a string in another
//!   (`dob`, `lastActionTime`, `lastUpdateTime`, `createdTs`, ...).

use std::fmt;
use std::ops::{Deref, DerefMut};

use serde::de::{self, DeserializeOwned, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// Removes object members whose value is `null`, recursively.
///
/// Response structs are `#[serde(default)]`; serde applies the default only
/// to *missing* fields, so a `null` where a `String` or `Vec` is expected
/// would otherwise fail the whole response. `Option` fields come back `None`
/// either way. `null`s inside arrays are kept.
pub fn strip_nulls(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

/// Deserializes a response value leniently: nulls are dropped first (see
/// [`strip_nulls`]).
pub fn from_value_lenient<T: DeserializeOwned>(mut v: Value) -> serde_json::Result<T> {
    strip_nulls(&mut v);
    serde_json::from_value(v)
}

/// A JSON document carried as a string (double-encoded).
///
/// Serializes as the compact JSON text of the inner value (struct fields and
/// [`crate::Params`] keep their order). Deserializes from such a string, or,
/// leniently, from the bare value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsonString<T>(pub T);

impl<T> JsonString<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T: Serialize> JsonString<T> {
    /// The JSON text, as it goes on the wire.
    pub fn to_json(&self) -> String {
        // Our request payloads are plain structs, strings and numbers.
        serde_json::to_string(&self.0).unwrap_or_default()
    }
}

impl<T> Deref for JsonString<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for JsonString<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: Serialize> Serialize for JsonString<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let text = serde_json::to_string(&self.0).map_err(serde::ser::Error::custom)?;
        s.serialize_str(&text)
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for JsonString<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = match Value::deserialize(d)? {
            Value::String(s) => serde_json::from_str(&s).map_err(de::Error::custom)?,
            other => other,
        };
        from_value_lenient(v).map(Self).map_err(de::Error::custom)
    }
}

/// An id or message id: a decimal string on the wire, sometimes a number.
///
/// Kept as text (64-bit ids and the 2^63 "newest" sentinel do not fit every
/// integer type, and some ids are not numeric at all); [`NumStr::as_u64`]
/// and [`NumStr::as_i64`] parse it. Serializes as a string; `null`
/// deserializes as the empty string.
#[derive(Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NumStr(pub String);

impl std::fmt::Debug for NumStr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NumStr(..)")
    }
}

impl NumStr {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_u64(&self) -> Option<u64> {
        self.0.trim().parse().ok()
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.0.trim().parse().ok()
    }
}

impl fmt::Display for NumStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for NumStr {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl From<String> for NumStr {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<u64> for NumStr {
    fn from(n: u64) -> Self {
        Self(n.to_string())
    }
}

impl From<i64> for NumStr {
    fn from(n: i64) -> Self {
        Self(n.to_string())
    }
}

impl PartialEq<str> for NumStr {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for NumStr {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl Serialize for NumStr {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for NumStr {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = NumStr;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string or a number")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<NumStr, E> {
                Ok(NumStr(v.to_owned()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<NumStr, E> {
                Ok(NumStr(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<NumStr, E> {
                Ok(NumStr(v.to_string()))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<NumStr, E> {
                Ok(NumStr(v.to_string()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<NumStr, E> {
                Ok(NumStr(v.to_string()))
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<NumStr, E> {
                Ok(NumStr(v.to_string()))
            }
            fn visit_unit<E: de::Error>(self) -> Result<NumStr, E> {
                Ok(NumStr::default())
            }
            fn visit_none<E: de::Error>(self) -> Result<NumStr, E> {
                Ok(NumStr::default())
            }
        }
        d.deserialize_any(V)
    }
}

/// A field that is an integer in some responses and a string in others
/// (`dob`, `lastActionTime`, `lastUpdateTime`, `createdTs`: strings in
/// `me-v2`/`getprofiles/v2`, ints in `getfriends`). Serializes back as it
/// came. The default is the empty string.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum IntOrStr {
    Int(i64),
    Str(String),
}

zalo_redact::redacted_debug!(
    enum IntOrStr {
        Int,
        Str,
    }
);

impl Default for IntOrStr {
    fn default() -> Self {
        Self::Str(String::new())
    }
}

impl IntOrStr {
    /// The integer value; a string is parsed.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            Self::Str(s) => s.trim().parse().ok(),
        }
    }
}

impl fmt::Display for IntOrStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(n) => write!(f, "{n}"),
            Self::Str(s) => f.write_str(s),
        }
    }
}

impl From<i64> for IntOrStr {
    fn from(n: i64) -> Self {
        Self::Int(n)
    }
}

impl From<&str> for IntOrStr {
    fn from(s: &str) -> Self {
        Self::Str(s.to_owned())
    }
}

impl Serialize for IntOrStr {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Int(n) => s.serialize_i64(*n),
            Self::Str(v) => s.serialize_str(v),
        }
    }
}

impl<'de> Deserialize<'de> for IntOrStr {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = IntOrStr;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an integer or a string")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<IntOrStr, E> {
                Ok(IntOrStr::Int(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<IntOrStr, E> {
                Ok(i64::try_from(v).map_or_else(|_| IntOrStr::Str(v.to_string()), IntOrStr::Int))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<IntOrStr, E> {
                Ok(IntOrStr::Str(v.to_string()))
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<IntOrStr, E> {
                Ok(IntOrStr::Int(i64::from(v)))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<IntOrStr, E> {
                Ok(IntOrStr::Str(v.to_owned()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<IntOrStr, E> {
                Ok(IntOrStr::Str(v))
            }
            fn visit_unit<E: de::Error>(self) -> Result<IntOrStr, E> {
                Ok(IntOrStr::default())
            }
            fn visit_none<E: de::Error>(self) -> Result<IntOrStr, E> {
                Ok(IntOrStr::default())
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn json_string_round_trip() {
        #[derive(Debug, Serialize, Deserialize, PartialEq, Default)]
        #[serde(default)]
        struct Inner {
            b: u32,
            a: Vec<String>,
        }
        let v = JsonString(Inner {
            b: 1,
            a: vec!["x".into()],
        });
        let s = serde_json::to_value(&v).unwrap();
        assert_eq!(s, json!(r#"{"b":1,"a":["x"]}"#));
        let back: JsonString<Inner> = serde_json::from_value(s).unwrap();
        assert_eq!(back, v);
        // A bare value is accepted too, and nulls fall back to defaults.
        let bare: JsonString<Inner> = serde_json::from_value(json!({"b": 2, "a": null})).unwrap();
        assert_eq!(bare.b, 2);
        assert!(bare.a.is_empty());
        let bad: Result<JsonString<Inner>, _> = serde_json::from_value(json!("{nope"));
        assert!(bad.is_err());
    }

    #[test]
    fn num_str_accepts_strings_numbers_and_null() {
        let v: Vec<NumStr> =
            serde_json::from_value(json!(["12", 34, null, 9_223_372_036_854_775_808_u64])).unwrap();
        assert_eq!(v[0].as_u64(), Some(12));
        assert_eq!(v[1], "34");
        assert!(v[2].is_empty());
        assert_eq!(v[3].as_u64(), Some(1 << 63));
        assert_eq!(v[3].as_i64(), None);
        assert_eq!(serde_json::to_value(&v[1]).unwrap(), json!("34"));
        let m: BTreeMap<String, NumStr> = serde_json::from_value(json!({"g1": 5})).unwrap();
        assert_eq!(m["g1"].as_str(), "5");
    }

    #[test]
    fn int_or_str_keeps_its_form() {
        let v: Vec<IntOrStr> = serde_json::from_value(json!([7, "8", "", null, true])).unwrap();
        assert_eq!(v[0], IntOrStr::Int(7));
        assert_eq!(v[1].as_i64(), Some(8));
        assert_eq!(v[2].as_i64(), None);
        assert_eq!(v[3], IntOrStr::default());
        assert_eq!(v[4], IntOrStr::Int(1));
        assert_eq!(serde_json::to_value(&v[1]).unwrap(), json!("8"));
        assert_eq!(serde_json::to_value(&v[0]).unwrap(), json!(7));
    }

    #[test]
    fn strip_nulls_recurses() {
        let mut v = json!({"a": null, "b": {"c": null, "d": 1}, "e": [null, {"f": null}]});
        strip_nulls(&mut v);
        assert_eq!(v, json!({"b": {"d": 1}, "e": [null, {}]}));
    }
}
