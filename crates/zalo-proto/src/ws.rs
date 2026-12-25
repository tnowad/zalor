//! Realtime websocket (`zpw_ws`) framing and payload decoding.
//!
//! Ported from zca-js@7d514b9c1b761521d5763a391858efe64b291430
//! `src/apis/listen.ts` (`sendWs`, `getHeader`, cipher-key handling) and
//! `src/utils.ts` (`decodeEventData`)
//! (MIT, Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, `JustKemForFun`),
//! and from rs-ctdozlite@67fda61ecee3e02009c70bc9716c8a2736b1a7ae
//! `src/socket.rs` (`gcm_decrypt`, gzip/zlib sniffing in `inflate`)
//! (MIT OR Apache-2.0, used under MIT, Copyright (c) 2026 ctdoteam1110 / thanhdo1110).
//! Checked against the official client: `docs/re/pc-network.md` §3.1–3.2 and
//! the Zalo PC 26.11.20 socket class (`_getHeader`, `_onRawData`, `_decrypt`,
//! `_decompress`), and against a Zalo Web capture
//! (`docs/re/capture-2026-12-06-web-1-ws.md` §2).
//!
//! ```text
//! frame   = u8 version (1) | u16 LE cmd | u8 subCmd | UTF-8 JSON payload
//! payload = {error_code, error_message?, key?, encrypt, data}      (envelope)
//!         | {eventId} (cmd 2 pong) | {} (cmd 4 reply)              (bare, no envelope)
//! encrypt 0: data is a JSON string holding the inner envelope (as captured)
//!         1: base64 → gunzip → UTF-8 JSON
//!         2: decodeURIComponent → base64 → AES-GCM → gunzip → UTF-8 JSON
//!         3: decodeURIComponent → base64 → AES-GCM → UTF-8 JSON (never captured)
//! decoded = {error_code, error_message, data}                      (inner envelope)
//! AES-GCM blob = iv[0..16] | aad[16..32] | ciphertext ‖ tag(16); key = base64(cmd 1 `key`)
//! ```
//!
//! [`decode_inbound`] is the full path: bare frames, the outer envelope, the
//! encrypt-0 string and the inner envelope. [`Payload::decode_data`] is the
//! lower-level outer step only.

use std::io::Read as _;

use aes::{Aes128, Aes192, Aes256};
use aes_gcm::AesGcm;
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{Aead, KeyInit, Payload as AeadPayload};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::crypto::{BASE64, percent_decode};

/// Header length in bytes.
pub const HEADER_LEN: usize = 4;

/// The only frame version the client sends or accepts.
pub const FRAME_VERSION: u8 = 1;

/// Minimum AES-GCM blob: 16 B iv + 16 B aad + 16 B tag (`_decrypt` rejects `< 48`).
pub const GCM_MIN_LEN: usize = 48;

/// Errors from frame and payload decoding.
#[derive(Debug, thiserror::Error)]
pub enum WsError {
    #[error("frame is {0} bytes, shorter than the 4-byte header")]
    TooShort(usize),
    #[error("invalid payload JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("server error {code}: {message}")]
    Server { code: i64, message: String },
    /// `encrypt` missing or not 0..=3 (the official client logs and drops these).
    #[error("unsupported encrypt type {0:?}")]
    UnsupportedEncrypt(Option<i64>),
    #[error("data must be a string for encrypt 1..=3")]
    DataNotString,
    #[error("invalid percent-encoding in data")]
    PercentEncoding,
    #[error("invalid base64: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("no cipher key (cmd 1 handshake not seen yet)")]
    NoCipherKey,
    #[error("cmd {0} is not the AUTHEN handshake")]
    NotAuthFrame(u16),
    #[error("AUTHEN payload has no key")]
    MissingKey,
    #[error("AES-GCM key must be 16, 24 or 32 bytes, got {0}")]
    KeyLength(usize),
    #[error("AES-GCM blob is {0} bytes, need at least 48")]
    BlobTooShort(usize),
    #[error("AES-GCM authentication failed")]
    Decrypt,
    #[error("inflate failed: {0}")]
    Inflate(std::io::Error),
    #[error("inflated payload exceeds {MAX_INFLATED} bytes")]
    InflateTooLarge,
    /// Reading the frame panicked (an overflow check, for one).
    #[error("the frame could not be read")]
    Unreadable,
}

/// Upper bound on a decompressed websocket payload. Real frames are a few
/// hundred KiB at most; this stops a hostile server from zip-bombing us.
pub const MAX_INFLATED: u64 = 32 * 1024 * 1024;

/// One websocket binary message.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub version: u8,
    pub cmd: u16,
    pub sub_cmd: u8,
    pub payload: Vec<u8>,
}

zalo_redact::redacted_debug!(struct Frame { version, cmd, sub_cmd });

impl Frame {
    /// A version-1 frame.
    pub fn new(cmd: u16, sub_cmd: u8, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            version: FRAME_VERSION,
            cmd,
            sub_cmd,
            payload: payload.into(),
        }
    }

    /// A version-1 frame whose payload is `JSON.stringify(data)`.
    pub fn json<T: Serialize + ?Sized>(
        cmd: u16,
        sub_cmd: u8,
        data: &T,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self::new(cmd, sub_cmd, serde_json::to_vec(data)?))
    }

    /// Keep-alive ping `{version:1, cmd:2, subCmd:1, data:{eventId}}`; the client
    /// uses `Date.now()` as `event_id` and matches the pong on it.
    pub fn ping(event_id: u64) -> Self {
        Self::new(
            cmd::PING,
            sub_cmd::KEEP_CONNECTION,
            format!("{{\"eventId\":{event_id}}}"),
        )
    }

    /// Keep-active `{at, reqId}` on cmd 4. On the wire it uses subCmd 1
    /// ([`sub_cmd::KEEP_CONNECTION`]), not [`sub_cmd::KEEP_ACTIVE`]; the reply
    /// is a bare `{}` (capture web-1 §2.5). The official client sends it on
    /// user activity, not on a timer.
    pub fn keep_active(at: i64, req_id: &str) -> Self {
        #[derive(Serialize)]
        struct KeepActive<'a> {
            at: i64,
            #[serde(rename = "reqId")]
            req_id: &'a str,
        }
        Self::json(
            cmd::PING_ACTIVE,
            sub_cmd::PING_ACTIVE_WIRE,
            &KeepActive { at, req_id },
        )
        .expect("serializing an integer and a string cannot fail")
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len());
        out.push(self.version);
        out.extend_from_slice(&self.cmd.to_le_bytes());
        out.push(self.sub_cmd);
        out.extend_from_slice(&self.payload);
        out
    }

    /// Split a received message into header and payload. The version is not
    /// checked (neither does `_getHeader`).
    pub fn decode(bytes: &[u8]) -> Result<Self, WsError> {
        let [version, c0, c1, sub_cmd, payload @ ..] = bytes else {
            return Err(WsError::TooShort(bytes.len()));
        };
        Ok(Self {
            version: *version,
            cmd: u16::from_le_bytes([*c0, *c1]),
            sub_cmd: *sub_cmd,
            payload: payload.to_vec(),
        })
    }

    /// Parse the JSON payload. Invalid UTF-8 is replaced, not rejected, like the
    /// official `TextDecoder("utf-8")`. An empty payload is a JSON error
    /// (`JSON.parse("")` throws in the official client; zca-js ignores it).
    pub fn parse_payload(&self) -> Result<Payload, WsError> {
        Ok(serde_json::from_str(&String::from_utf8_lossy(
            &self.payload,
        ))?)
    }

    /// Parse the payload as untyped JSON (same UTF-8 handling as
    /// [`Self::parse_payload`]).
    pub fn parse_json(&self) -> Result<Value, WsError> {
        Ok(serde_json::from_str(&String::from_utf8_lossy(
            &self.payload,
        ))?)
    }
}

/// Keys that make a payload an envelope. A payload with none of them is bare.
const ENVELOPE_KEYS: [&str; 3] = ["encrypt", "error_code", "data"];

/// `true` when `payload` is not an envelope: the cmd 2 pong `{eventId}` and
/// the cmd 4 reply `{}` (capture web-1 §2.5), or any non-object JSON.
pub fn is_bare(payload: &Value) -> bool {
    payload
        .as_object()
        .is_none_or(|o| ENVELOPE_KEYS.iter().all(|k| !o.contains_key(*k)))
}

/// A decoded inbound frame.
#[derive(Clone, PartialEq)]
pub enum Inbound {
    /// No envelope (cmd 2 pong, cmd 4 reply): the payload JSON as sent.
    Bare(Value),
    /// An envelope, decoded down to the event: the inner envelope's `data`
    /// (see [`unwrap_inner`]).
    Data(Value),
}

zalo_redact::redacted_debug!(enum Inbound {}, nested { Bare, Data });

/// Decode a received frame all the way: bare payloads are returned as-is;
/// envelopes go through [`Payload::decode_json`] and [`unwrap_inner`].
///
/// Errors: invalid JSON, a non-zero outer or inner `error_code`
/// ([`WsError::Server`]), an unknown `encrypt`, or a decoding failure.
pub fn decode_inbound(frame: &Frame, key: Option<&CipherKey>) -> Result<Inbound, WsError> {
    let json = frame.parse_json()?;
    if is_bare(&json) {
        return Ok(Inbound::Bare(json));
    }
    let payload: Payload = serde_json::from_value(json)?;
    unwrap_inner(payload.decode_json(key)?).map(Inbound::Data)
}

/// Check and strip the inner envelope `{error_code, error_message, data}`
/// that every decoded body carries (capture web-1 §2.6).
///
/// A non-zero `error_code` becomes [`WsError::Server`]; otherwise `data` is
/// returned (`null` if absent). A value that is not an inner envelope (an
/// object with neither `error_code` nor only envelope keys plus `data`, or a
/// non-object) is returned unchanged, so prior-art shapes still pass.
/// `data` itself is not unwrapped again (cmd 621 nests a third envelope).
pub fn unwrap_inner(decoded: Value) -> Result<Value, WsError> {
    let Value::Object(mut o) = decoded else {
        return Ok(decoded);
    };
    let only_envelope_keys = o
        .keys()
        .all(|k| matches!(k.as_str(), "error_code" | "error_message" | "data"));
    let is_envelope =
        o.contains_key("error_code") || (only_envelope_keys && o.contains_key("data"));
    if !is_envelope {
        return Ok(Value::Object(o));
    }
    let code = match o.get("error_code") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(-1),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(-1),
        _ => 0,
    };
    if code != 0 {
        return Err(WsError::Server {
            code,
            message: o
                .get("error_message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        });
    }
    Ok(o.remove("data").unwrap_or(Value::Null))
}

/// Incoming payload envelope.
#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Payload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// Only on the cmd 1 handshake: the base64 AES-GCM key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypt: Option<i64>,
    #[serde(default)]
    pub data: Value,
}

zalo_redact::redacted_debug!(struct Payload { encrypt });

impl Payload {
    /// Decode `data` per `encrypt`; see [`decode_data`].
    ///
    /// A non-zero `error_code` is returned as [`WsError::Server`]. The official
    /// client only decodes when `error_code == 0`; a missing `error_code` is
    /// tolerated here.
    pub fn decode_data(&self, key: Option<&CipherKey>) -> Result<Value, WsError> {
        if let Some(code) = self.error_code.filter(|c| *c != 0) {
            return Err(WsError::Server {
                code,
                message: self.error_message.clone().unwrap_or_default(),
            });
        }
        let encrypt = self
            .encrypt
            .and_then(Encrypt::from_code)
            .ok_or(WsError::UnsupportedEncrypt(self.encrypt))?;
        decode_data(encrypt, &self.data, key)
    }

    /// [`Self::decode_data`], then for encrypt 0 parse a string `data` as
    /// JSON: on the wire it is a JSON string holding the inner envelope
    /// (capture web-1, cmd 537). A string that is not JSON is kept.
    pub fn decode_json(&self, key: Option<&CipherKey>) -> Result<Value, WsError> {
        let v = self.decode_data(key)?;
        if self.encrypt == Some(Encrypt::Plain as i64)
            && let Value::String(s) = &v
            && let Ok(parsed) = serde_json::from_str::<Value>(s)
        {
            return Ok(parsed);
        }
        Ok(v)
    }
}

/// The `encrypt` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Encrypt {
    /// 0: `data` is used as-is.
    Plain = 0,
    /// 1: base64, then inflate (gzip on the wire).
    Base64Inflate = 1,
    /// 2: URL-decode, base64, AES-GCM, inflate.
    AesGcmInflate = 2,
    /// 3: URL-decode, base64, AES-GCM.
    AesGcm = 3,
}

impl Encrypt {
    pub const fn from_code(code: i64) -> Option<Self> {
        match code {
            0 => Some(Self::Plain),
            1 => Some(Self::Base64Inflate),
            2 => Some(Self::AesGcmInflate),
            3 => Some(Self::AesGcm),
            _ => None,
        }
    }
}

/// Decode a payload's `data` field.
///
/// For [`Encrypt::Plain`] `data` is returned unchanged, as the official
/// client does. On the wire it is a JSON string holding the inner envelope
/// (capture web-1, cmd 537); zca-js and zcago `JSON.parse` it, and so does
/// [`Payload::decode_json`].
///
/// For 1..=3 the decoded bytes are read as UTF-8 (invalid sequences replaced,
/// like `TextDecoder`; zcago rejects them instead) and parsed as JSON.
pub fn decode_data(
    encrypt: Encrypt,
    data: &Value,
    key: Option<&CipherKey>,
) -> Result<Value, WsError> {
    let s = match (encrypt, data) {
        (Encrypt::Plain, _) => return Ok(data.clone()),
        (_, Value::String(s)) => s,
        _ => return Err(WsError::DataNotString),
    };
    let bytes = if encrypt == Encrypt::Base64Inflate {
        // No URL-decoding for type 1, in both the official `_decrypt` and zca-js.
        inflate(&BASE64.decode(s.trim())?)?
    } else {
        let key = key.ok_or(WsError::NoCipherKey)?;
        let unescaped = percent_decode(s).map_err(|_| WsError::PercentEncoding)?;
        let plain = key.decrypt(&BASE64.decode(unescaped.trim())?)?;
        if encrypt == Encrypt::AesGcm {
            plain
        } else {
            inflate(&plain)?
        }
    };
    Ok(serde_json::from_str(&String::from_utf8_lossy(&bytes))?)
}

/// `pako.inflate`, which auto-detects a zlib or gzip header.
///
/// The server sends gzip (`1f 8b`) on every compressed frame of capture web-1
/// (72 of 72; ctdozlite and zcago agree). pako's default `inflate` also
/// accepts zlib, so we sniff the gzip magic and otherwise use zlib.
/// Raw deflate (ctdozlite's last-resort fallback) is not accepted, since pako
/// would not accept it either.
fn inflate(input: &[u8]) -> Result<Vec<u8>, WsError> {
    let mut out = Vec::new();
    // Read one byte past the limit so an over-limit stream is detectable.
    let res = if input.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(input)
            .take(MAX_INFLATED + 1)
            .read_to_end(&mut out)
    } else {
        flate2::read::ZlibDecoder::new(input)
            .take(MAX_INFLATED + 1)
            .read_to_end(&mut out)
    };
    res.map_err(WsError::Inflate)?;
    if out.len() as u64 > MAX_INFLATED {
        return Err(WsError::InflateTooLarge);
    }
    Ok(out)
}

/// AES-GCM key from the cmd 1 handshake, with a 16-byte IV and 128-bit tag.
#[derive(Clone)]
pub struct CipherKey(GcmKey);

#[derive(Clone)]
enum GcmKey {
    K128(AesGcm<Aes128, U16>),
    K192(AesGcm<Aes192, U16>),
    K256(AesGcm<Aes256, U16>),
}

impl std::fmt::Debug for CipherKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bits = match self.0 {
            GcmKey::K128(_) => 128,
            GcmKey::K192(_) => 192,
            GcmKey::K256(_) => 256,
        };
        write!(f, "CipherKey(AES-{bits}-GCM)")
    }
}

impl CipherKey {
    /// From the base64 `key` of the AUTHEN payload (`WebCrypto` raw import:
    /// 16, 24 or 32 bytes).
    pub fn from_base64(key: &str) -> Result<Self, WsError> {
        Self::from_bytes(&BASE64.decode(key.trim())?)
    }

    pub fn from_bytes(key: &[u8]) -> Result<Self, WsError> {
        let bad = |_| WsError::KeyLength(key.len());
        Ok(Self(match key.len() {
            16 => GcmKey::K128(AesGcm::new_from_slice(key).map_err(bad)?),
            24 => GcmKey::K192(AesGcm::new_from_slice(key).map_err(bad)?),
            32 => GcmKey::K256(AesGcm::new_from_slice(key).map_err(bad)?),
            n => return Err(WsError::KeyLength(n)),
        }))
    }

    /// Decrypt `iv[0..16] | aad[16..32] | ciphertext ‖ tag`.
    pub fn decrypt(&self, blob: &[u8]) -> Result<Vec<u8>, WsError> {
        if blob.len() < GCM_MIN_LEN {
            return Err(WsError::BlobTooShort(blob.len()));
        }
        let (iv, rest) = blob.split_at(16);
        let (aad, msg) = rest.split_at(16);
        let nonce = iv.try_into().map_err(|_| WsError::Decrypt)?;
        let payload = AeadPayload { msg, aad };
        match &self.0 {
            GcmKey::K128(c) => c.decrypt(nonce, payload),
            GcmKey::K192(c) => c.decrypt(nonce, payload),
            GcmKey::K256(c) => c.decrypt(nonce, payload),
        }
        .map_err(|_| WsError::Decrypt)
    }

    /// Inverse of [`Self::decrypt`] (what the server does), for tests and
    /// tooling. `iv` and `aad` are inputs; never reuse an `iv` with one key.
    pub fn encrypt(&self, iv: &[u8; 16], aad: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
        let nonce = iv.into();
        let payload = AeadPayload {
            msg: plaintext,
            aad,
        };
        let ct = match &self.0 {
            GcmKey::K128(c) => c.encrypt(nonce, payload),
            GcmKey::K192(c) => c.encrypt(nonce, payload),
            GcmKey::K256(c) => c.encrypt(nonce, payload),
        }
        .expect("AES-GCM encryption of an in-memory buffer cannot fail");
        let mut out = Vec::with_capacity(32 + ct.len());
        out.extend_from_slice(iv);
        out.extend_from_slice(aad);
        out.extend_from_slice(&ct);
        out
    }
}

/// Extract the AES-GCM key from the first server frame (`cmd 1`, AUTHEN).
///
/// The official `_onRawData` checks only `cmd`; zca-js also requires
/// `version == 1 && subCmd == 1`. We follow the official client.
pub fn cipher_key_from_auth(frame: &Frame) -> Result<CipherKey, WsError> {
    if frame.cmd != cmd::AUTHEN {
        return Err(WsError::NotAuthFrame(frame.cmd));
    }
    let payload = frame.parse_payload()?;
    match payload.key.as_deref() {
        Some(k) if !k.is_empty() => CipherKey::from_base64(k),
        _ => Err(WsError::MissingKey),
    }
}

/// `subCmd` values (DLMS module `Qtro`, search `KEEP_CONNECTION:1,KEEP_ACTIVE:2`).
pub mod sub_cmd {
    /// With [`super::cmd::PING`]; also the default `subCmd`.
    pub const KEEP_CONNECTION: u8 = 1;
    /// In the bundle's enum next to [`KEEP_CONNECTION`], but **not** what
    /// [`super::cmd::PING_ACTIVE`] uses on the wire: capture web-1 has cmd 4
    /// with subCmd 1 in both directions (4 + 4 frames) and never subCmd 2.
    /// Use [`PING_ACTIVE_WIRE`] (or [`super::Frame::keep_active`]).
    pub const KEEP_ACTIVE: u8 = 2;
    /// The subCmd of cmd 4 (`PING_ACTIVE`) on the wire (capture web-1 §2.3).
    pub const PING_ACTIVE_WIRE: u8 = 1;
}

/// A message queue `(cmd, subCmd)`, written `"<cmd>_<subCmd>"` in AUTHEN
/// `bk_cmds` and in `queueStatus` (capture web-1 §2.4, §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QueueId {
    pub cmd: u16,
    pub sub_cmd: u8,
}

impl QueueId {
    pub const fn new(cmd: u16, sub_cmd: u8) -> Self {
        Self { cmd, sub_cmd }
    }

    /// Parse `"510_1"`.
    pub fn parse(key: &str) -> Option<Self> {
        let (c, s) = key.split_once('_')?;
        Some(Self::new(c.parse().ok()?, s.parse().ok()?))
    }
}

impl std::fmt::Display for QueueId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}_{}", self.cmd, self.sub_cmd)
    }
}

/// The queues the server listed in AUTHEN on capture web-1, and which the
/// client then pulled with `{first, reqId, lastId, preIds}`. The server's
/// list (AUTHEN `qCmds`/`ctrl_qCmds`/`bk_cmds`) is authoritative; these are
/// for reference and tests.
pub mod queue {
    use super::{QueueId, cmd};

    /// `qCmds`: 1-1 message queue (zca-js: "old messages", user).
    pub const MSG_1_1: QueueId = QueueId::new(cmd::PULL_MSG_1_1, 1);
    /// `qCmds`: group message queue (zca-js: "old messages", group). 521 pushes
    /// also report `511_0`.
    pub const MSG_GROUP: QueueId = QueueId::new(cmd::PULL_MSG_GROUP, 1);
    /// `qCmds`: answered with the message container; purpose unknown.
    pub const Q515: QueueId = QueueId::new(cmd::PULL_QUEUE_515, 0);
    /// `qCmds`: offline E2EE sessions for web (answer carries `eesession[]`).
    pub const SESSION_OFFLINE_WEB: QueueId = QueueId::new(cmd::signal::SESSION_OFFLINE_WEB, 0);
    /// `qCmds`: offline 1-1 E2EE acks (answer has no `lastActionId`/`queueStatus`).
    pub const OFFLINE_ACK_ONE_ONE: QueueId = QueueId::new(cmd::signal::OFFLINE_ACK_ONE_ONE, 0);
    /// `ctrl_qCmds`: controls (601 pushes report `603_0`, `603_1`, `604_0`).
    pub const CTRL: QueueId = QueueId::new(cmd::CTRL_PULL_CTRL, 1);
    /// `ctrl_qCmds`: reactions.
    pub const REACT: QueueId = QueueId::new(cmd::CTRL_PULL_REACT, 1);
    /// `ctrl_qCmds`: reactions in big groups.
    pub const REACT_BIG_GROUP: QueueId = QueueId::new(cmd::CTRL_PULL_REACT_BIG_GR, 1);

    /// All eight, in the order the capture sent them.
    pub const CAPTURED: [QueueId; 8] = [
        MSG_1_1,
        MSG_GROUP,
        Q515,
        SESSION_OFFLINE_WEB,
        OFFLINE_ACK_ONE_ONE,
        REACT,
        REACT_BIG_GROUP,
        CTRL,
    ];
}

/// `cmd` values from `docs/re/pc-network.md` §3.2 (DLMS module `Qtro`), plus
/// the queue-pull cmds seen in capture web-1 (`docs/re/capture-2026-12-06-web-1-ws.md`).
pub mod cmd {
    /// First server frame: `key` plus the queue lists (`qCmds`, `ctrl_qCmds`,
    /// `bk_cmds`) in `data` (encrypt 2, with the key of the same frame).
    pub const AUTHEN: u16 = 1;
    /// Ping/pong, subCmd 1; both are a bare `{eventId}`, no envelope.
    pub const PING: u16 = 2;
    /// Keep-active, subCmd 1 on the wire: `{at, reqId}`, reply bare `{}`.
    pub const PING_ACTIVE: u16 = 4;

    pub const PUSH_MSG_1_1: u16 = 501;
    pub const PUSH_STATUS_1_1: u16 = 502;
    /// Clear-unread push (`clearUnreads[]`); captured for a group (`isGroup`)
    /// despite the name. Encrypt 1.
    pub const CLEAR_UNREADS_1_1: u16 = 504;
    /// Queue pull 510/1 (in AUTHEN `qCmds`): 1-1 messages (zca-js: old 1-1
    /// messages). Not in the bundle's table. Answer: message container.
    pub const PULL_MSG_1_1: u16 = 510;
    /// Queue pull 511/1 (in AUTHEN `qCmds`): group messages (zca-js: old
    /// group messages). Not in the bundle's table. Answer: message container.
    pub const PULL_MSG_GROUP: u16 = 511;
    /// Queue pull 515/0 (in AUTHEN `qCmds`). Purpose unknown; answered with
    /// the message container (empty in the capture). Not in the bundle's table.
    pub const PULL_QUEUE_515: u16 = 515;
    pub const PUSH_MSG_GROUP: u16 = 521;
    pub const PUSH_STATUS_GROUP: u16 = 522;
    pub const CLEAR_UNREADS_GROUP: u16 = 524;
    pub const PUSH_LIST_INTERACTIVE_FILE: u16 = 530;
    pub const VERIFY_MSG: u16 = 532;
    pub const HAS_MSG: u16 = 533;
    pub const PUSH_MISS_MSG: u16 = 534;
    pub const SUBMIT_LIST_INTERACTIVE_FILE: u16 = 536;
    /// Request `{lastId, maxItem, reqId}`; answer is encrypt 0 with `data` a
    /// JSON string: `{error_code, error_message, data:{hasMore, actions[], reqId}}`.
    pub const PULL_LIST_INTERACTIVE_FILE: u16 = 537;

    pub const GET_MSG: u16 = 570;
    pub const PRELOAD: u16 = 571;
    pub const GET_STATUS_MSG: u16 = 575;
    pub const GET_STATUS_MSG_GROUP: u16 = 576;
    pub const GET_LAST_DELIVER_SEEN: u16 = 577;
    pub const GET_LAST_SEEN_CHAT_CONTAINER: u16 = 578;

    /// Sync V2 request.
    pub const SYNC_MESSAGE_REQUEST: u16 = 590;
    pub const SYNC_MESSAGE_ACK_DELETE_SYNC_SESSION: u16 = 591;
    pub const SYNC_MESSAGE_REQUEST_MOBILE_WAKE_UP: u16 = 592;

    pub const CTRL_TESTING: u16 = 600;
    /// Same number as [`CTRL_TESTING`].
    pub const ERR_KICKOUT: u16 = 600;
    /// Control push: `{lastActionId, more, controls[], reacts[], reactGroups[],
    /// queueStatus}`; carries all sync-v2 progress (`transfer_sync2`).
    pub const CTRL_PUSH_CTRL: u16 = 601;
    pub const CTRL_ACTION: u16 = 602;
    /// Queue pull 603/1 (in AUTHEN `ctrl_qCmds`): controls, same container as 601.
    pub const CTRL_PULL_CTRL: u16 = 603;
    pub const CTRL_PULL_VOIP: u16 = 604;
    /// Queue pull 610/1 (in AUTHEN `ctrl_qCmds`): reactions.
    pub const CTRL_PULL_REACT: u16 = 610;
    /// Queue pull 611/1 (in AUTHEN `ctrl_qCmds`): reactions in big groups.
    pub const CTRL_PULL_REACT_BIG_GR: u16 = 611;
    pub const CTRL_PUSH_REACT: u16 = 612;
    pub const PUSH_CLEAR_REACT: u16 = 613;
    pub const GET_LAST_SEEN_REACT: u16 = 614;

    pub const CLOUD_PUSH: u16 = 620;
    /// Push; its `data` is a third envelope whose `data` is a JSON string
    /// `{mycloudMedia:{..}}`.
    pub const CLOUD_NEED_VERIFY: u16 = 621;
    pub const CLOUD_DONE_MIGRATE: u16 = 623;

    pub const BACKUP_MSG_INIT: u16 = 630;
    pub const BACKUP_MSG_CREATE_SESSION: u16 = 631;
    pub const BACKUP_MSG_GET_METADATA: u16 = 632;
    pub const BACKUP_MSG_SIGNAL_RESTORE: u16 = 633;
    pub const BACKUP_MSG_GET_CONFIGS: u16 = 634;

    pub const GET_IN_APP_PAYMENT_LINK: u16 = 701;
    pub const GET_MEDIA_UPLOAD_URL: u16 = 800;

    /// Another web/PC realtime session opened; this one is closed.
    pub const MAX_CONNECTION: u16 = 3000;

    /// E2EE signal commands (DLMS, search `SignalCommands:{INIT:`).
    pub mod signal {
        // INIT
        pub const SESSION_OFFLINE: u16 = 516;
        /// Also queue pull 517/0 (AUTHEN `qCmds`); answer carries `eesession[]`.
        pub const SESSION_OFFLINE_WEB: u16 = 517;
        /// Also queue pull 518/0 (AUTHEN `qCmds`); answer has no cursor.
        pub const OFFLINE_ACK_ONE_ONE: u16 = 518;
        pub const OFFLINE_ACK_GROUP: u16 = 519;
        pub const SUBMIT_BUNDLE: u16 = 540;
        pub const GET_BUNDLE: u16 = 541;
        pub const SUBMIT_PREKEYS: u16 = 542;
        pub const INIT_SESSION: u16 = 543;
        pub const ACK_INIT_SESSION: u16 = 544;
        pub const INIT_SESSION_MOBILE: u16 = 545;
        pub const ACK_GROUP_SESSIONS_STALE: u16 = 546;
        pub const DELETE_KEY: u16 = 547;
        pub const NOTIFY_DELETE_KEY: u16 = 548;
        pub const REQUEST_PREKEYS: u16 = 549;
        pub const ACK_PROCESS_INIT_GROUP_FAILED: u16 = 559;
        pub const CHECK_COMPATIBLE: u16 = 560;
        pub const INIT_SESSION_GROUP: u16 = 561;
        pub const CHECK_COMPATIBLE_GROUP: u16 = 562;
        pub const GET_LIST_USER_E2EE: u16 = 563;
        pub const GET_KEY_ID: u16 = 564;
        pub const DISABLE_E2EE: u16 = 580;
        pub const ENABLE_E2EE: u16 = 581;
        pub const DOWNGRADE_E2EE_GROUP: u16 = 582;
        // MSG / MSG_OFFLINE
        pub const RECEIVE_GROUP_OFFLINE: u16 = 514;
        pub const PUSH_MISS: u16 = 535;
        pub const RECEIVE_ONEONE: u16 = 551;
        pub const RECEIVE_GROUP: u16 = 552;
        // ACK
        /// Same number as [`INIT_SESSION_MOBILE`] (different group in the bundle).
        pub const DONE_PROCESS_SESSION: u16 = 545;
        pub const SUBDEVICE_UNSUPPORT: u16 = 550;
        pub const DELIVER_SEEN_ONEONE: u16 = 553;
        pub const DELIVER_SEEN_GROUP: u16 = 554;
        pub const DELETE_QUEUE_ACK_ONEONE: u16 = 557;
        pub const DELETE_QUEUE_ACK_GROUP: u16 = 558;
    }
}
