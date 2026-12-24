//! Request bodies of cmd 590/591/592 and the 590/591 answer.
//!
//! Shapes verified by capture web-1 (`docs/re/capture-2026-12-06-web-1-ws.md` §3.5, §3.6):
//! 590 `{data:{syncId, syncType, ek, ik, toDevice, tempKey, deviceName, req:{type, priority,
//! queries:[{partition, from, to, limit}], batchSize}, ver, ussidx}, reqId}`, 591
//! `{data:{syncId, toDevice, reason}, reqId}`, answers `{reqId, err, ts}`. The `{data, reqId}`
//! wrapping is added by `zalo-realtime` (`wraps_in_data`). 592 `{syncId, toDevice, reqId}` comes
//! from the bundle only.

use base64::Engine as _;
use rand_core::{OsRng, RngCore as _};
use serde::Serialize;
use serde_json::{Value, json};
use zalo_sync::chunks::DisposeReason;
use zalo_sync::keys::PublicKey;

use super::SyncError;

pub const CMD_REQUEST: u16 = 590;
pub const CMD_DISPOSE: u16 = 591;
pub const CMD_WAKE_UP: u16 = 592;

/// `toDevice`: `TargetDevice.Mobile`.
pub const TO_MOBILE: i64 = 0;
/// `syncType`: `SyncFull`.
const SYNC_FULL: i64 = 0;
/// `ver`.
const VERSION: i64 = 1;
/// `limit` meaning "everything" (zca-js `UNLIMITED`).
pub const UNLIMITED: u64 = 2_147_483_647;
/// `to` of the conversation query (JS `Number.MAX_SAFE_INTEGER`).
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
/// 590 answer code for `ClientNotSupport`.
pub const NOT_SUPPORTED: i64 = 211;

/// One `req.queries[]` entry.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Query {
    /// `""` for the conversation list, else `oneone/<gid>` or `group/<gid>`.
    pub partition: String,
    pub from: u64,
    pub to: u64,
    pub limit: u64,
}

zalo_redact::redacted_debug!(struct Query { from, to, limit });

/// A fresh `syncId`: 32 base62 characters (the official `generateRandomString(32)`; hex is
/// reported to be rejected).
pub fn new_sync_id() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect()
}

/// A key as sent in `ik`/`ek`: standard base64 of `0x05 || u`.
pub fn key_b64(key: &PublicKey) -> String {
    base64::engine::general_purpose::STANDARD.encode(key.to_bytes())
}

/// The 590 body (inside `data`).
#[allow(clippy::too_many_arguments)]
pub fn request_body(
    sync_id: &str,
    ek: &PublicKey,
    ik: &PublicKey,
    temp_key: &str,
    device_name: &str,
    req_type: &str,
    priority: i64,
    queries: &[Query],
    batch_size: u32,
    ussidx: u32,
) -> Value {
    json!({
        "syncId": sync_id,
        "syncType": SYNC_FULL,
        "ek": key_b64(ek),
        "ik": key_b64(ik),
        "toDevice": TO_MOBILE,
        "tempKey": temp_key,
        "deviceName": device_name,
        "req": {
            "type": req_type,
            "priority": priority,
            "queries": queries,
            "batchSize": batch_size,
        },
        "ver": VERSION,
        "ussidx": ussidx,
    })
}

/// The 591 body (inside `data`). `reason` must be a JSON integer.
pub fn dispose_body(sync_id: &str, reason: DisposeReason) -> Value {
    json!({"syncId": sync_id, "toDevice": TO_MOBILE, "reason": reason.code()})
}

/// The 592 body (flat; `reqId` is added next to these fields).
pub fn wake_up_body(sync_id: &str) -> Value {
    json!({"syncId": sync_id, "toDevice": TO_MOBILE})
}

/// The `err` of a 590/591 answer (`{reqId, err, ts}`), also accepted as `error_code` or a
/// numeric string. Absent means 0.
pub fn answer_code(answer: &Value) -> i64 {
    ["err", "error_code", "code"]
        .iter()
        .find_map(|k| {
            let v = answer.get(*k)?;
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .unwrap_or(0)
}

/// Checks a 590 answer.
pub fn check_request_answer(answer: &Value) -> Result<(), SyncError> {
    match answer_code(answer) {
        0 => Ok(()),
        NOT_SUPPORTED => Err(SyncError::NotSupported),
        code => Err(SyncError::Refused(code)),
    }
}

/// The first characters of a `syncId`, for logs.
pub fn short(sync_id: &str) -> &str {
    sync_id.get(..6).unwrap_or(sync_id)
}

/// Top-level keys of a JSON object, for logs (never values).
pub fn keys_of(v: &Value) -> String {
    v.as_object().map_or_else(
        || format!("<{}>", json_type(v)),
        |o| o.keys().cloned().collect::<Vec<_>>().join(","),
    )
}

fn json_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// `scheme://host/<n path segments>` of a URL, for logs: the query carries a signature.
pub fn url_shape(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => format!(
            "{}://{}/<{} segment(s)>{}",
            u.scheme(),
            u.host_str().unwrap_or("?"),
            u.path_segments().map_or(0, Iterator::count),
            if u.query().is_some() { "?<query>" } else { "" }
        ),
        Err(_) => "<not a URL>".to_owned(),
    }
}
