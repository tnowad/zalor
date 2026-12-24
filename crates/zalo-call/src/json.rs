//! JSON helpers for the signalling layer.
//!
//! Zalo's call signalling mixes three JSON dialects:
//!
//! - `JsonCpp` output (`extendData`, the group `data` strings): keys sorted,
//!   no whitespace, a trailing newline. [`jsoncpp`] writes it.
//! - HTTP `params` objects, written by the web bundle with `JSON.stringify`
//!   in a fixed key order. [`Ordered`] keeps that order whatever features
//!   `serde_json` was built with.
//! - Lenient reads: ids are numbers in one message and strings in the next,
//!   and nested objects arrive either as objects or as JSON text.

use serde_json::{Map, Value};

/// Serialize like the engine's `jsonCpp`: keys sorted at every level, no
/// whitespace, then `\n`.
pub fn jsoncpp(v: &Value) -> String {
    let mut out = String::new();
    write_sorted(v, &mut out);
    out.push('\n');
    out
}

fn write_sorted(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                write_sorted(&m[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_sorted(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// A JSON object that serializes its keys in insertion order.
#[derive(Default)]
pub struct Ordered(Vec<(&'static str, Value)>);

impl std::fmt::Debug for Ordered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ordered(..)")
    }
}

impl Ordered {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(mut self, k: &'static str, v: impl Into<Value>) -> Self {
        self.0.push((k, v.into()));
        self
    }

    pub fn put_if(self, cond: bool, k: &'static str, v: impl Into<Value>) -> Self {
        if cond { self.put(k, v) } else { self }
    }

    /// `JSON.stringify` of the object.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{");
        for (i, (k, v)) in self.0.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&Value::String((*k).to_owned()).to_string());
            out.push(':');
            out.push_str(&v.to_string());
        }
        out.push('}');
        out
    }
}

/// `parseMaybeJson`: an object as is, a string parsed as JSON (an object or
/// nothing), anything else an empty object.
pub fn maybe_json(v: Option<&Value>) -> Map<String, Value> {
    match v {
        Some(Value::Object(m)) => m.clone(),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        },
        _ => Map::new(),
    }
}

/// An integer given as a JSON number or a decimal string.
pub fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

/// A `u32` id (media UIDs, call ids); out-of-range values give `None`.
pub fn uint32(v: Option<&Value>) -> Option<u32> {
    int(v).and_then(|n| u32::try_from(n).ok())
}

/// A string given as a JSON string or number (Zalo ids). Empty strings and
/// `null` give `None`.
pub fn string(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// [`string`] or the empty string.
pub fn string_or_empty(v: Option<&Value>) -> String {
    string(v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jsoncpp_sorts_recursively_and_ends_with_newline() {
        let v = json!({"b": 1, "a": {"z": [ {"y": 1, "x": "é/\""} ], "c": null}});
        assert_eq!(
            jsoncpp(&v),
            "{\"a\":{\"c\":null,\"z\":[{\"x\":\"é/\\\"\",\"y\":1}]},\"b\":1}\n"
        );
    }

    #[test]
    fn ordered_keeps_insertion_order() {
        let o = Ordered::new()
            .put("z", 1)
            .put("a", "x")
            .put_if(false, "no", 0);
        assert_eq!(o.to_json(), r#"{"z":1,"a":"x"}"#);
    }

    #[test]
    fn lenient_reads() {
        assert_eq!(int(Some(&json!("42"))), Some(42));
        assert_eq!(int(Some(&json!(42.0))), Some(42));
        assert_eq!(int(Some(&json!("x"))), None);
        assert_eq!(uint32(Some(&json!(-1))), None);
        assert_eq!(string(Some(&json!(123))), Some("123".into()));
        assert_eq!(string(Some(&json!(""))), None);
        assert_eq!(maybe_json(Some(&json!("{\"a\":1}")))["a"], json!(1));
        assert!(maybe_json(Some(&json!("[1]"))).is_empty());
        assert!(maybe_json(None).is_empty());
    }
}
