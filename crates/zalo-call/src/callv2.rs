//! call-v2 IPC framing between Zalo's main process and the call engine; port
//! of `tools/lib/callv2-crypto.js` and the frame splitting in
//! `native-engine/zcall-native.js`.
//!
//! On each of the two loopback TCP sockets:
//! - an optional first line `"<token>\n"` (Zalo-Linux adds it),
//! - then frames `"<hex>$"`, hex = AES-128-CBC(JSON text), IV = 16 zero bytes,
//!   PKCS#7 padding,
//! - a message over 4000 hex characters is split into
//!   `"<hex part>#<msgId>#<total>#<index>#$"` (index 0-based, msgId a
//!   millisecond timestamp).
//!
//! The 16-byte key is `ZPC_SECRET_VALUES.callV2TransportAesKey` from the
//! user's own copy of Zalo's `main.js`; finding it is left to the caller.
//! Frames carry JSON `{ type, command, data }` text; parsing it is left to
//! the caller as well.
//!
//! Unlike the JS, [`FrameParser`] bounds its memory ([`FrameParserLimits`]):
//! incomplete split messages are evicted (oldest first, or by age with
//! [`FrameParser::push_at`]), and parts with a total of 0, an index not below
//! the total, or an oversized total are rejected with an error. Streams the
//! official client writes parse exactly as before.

use std::collections::{BTreeMap, HashMap};

use aes::Aes128;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};

/// Longest hex string sent as one frame.
pub const MAX_FRAME_HEX: usize = 4000;

const ZERO_IV: [u8; 16] = [0; 16];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallV2Error {
    /// The ciphertext is not a whole number of 16-byte blocks.
    #[error("wrong final block length ({0} bytes)")]
    BlockLength(usize),
    /// PKCS#7 padding check failed (wrong key or corrupt frame).
    #[error("bad decrypt")]
    BadDecrypt,
    /// A split part announced a total of 0 parts. (The JS completed such a
    /// message at once, from whatever parts it had.)
    #[error("split message with a total of 0 parts")]
    ZeroTotal,
    /// A split part's index is not below its total. (The JS stored it, or
    /// ignored it past 2^32 - 2, and could complete the message from it.)
    #[error("part index {index} out of range for a total of {total}")]
    PartIndexOutOfRange { index: u64, total: u64 },
    /// A split part announced more parts than [`FrameParserLimits::max_parts`].
    #[error("split message of {total} parts exceeds the limit of {max}")]
    TooManyParts { total: u64, max: u32 },
    /// A part announced a different total than the first part of its message;
    /// the partial message is dropped.
    #[error("part total {got} differs from the message's total {expected}")]
    TotalMismatch { expected: u32, got: u64 },
    /// The parts of one message exceed [`FrameParserLimits::max_message_bytes`];
    /// the partial message is dropped.
    #[error("split message exceeds {max} bytes")]
    MessageTooLarge { max: usize },
    /// More than [`FrameParserLimits::max_frame_bytes`] without a `$`; the
    /// bytes up to the next `$` are discarded.
    #[error("frame exceeds {max} bytes without a terminator")]
    FrameTooLong { max: usize },
    /// The partial message was evicted to make room for a newer one
    /// ([`FrameParserLimits::max_partial_messages`]).
    #[error("partial message evicted (too many incomplete messages)")]
    Evicted,
    /// The partial message was older than
    /// [`FrameParserLimits::max_partial_age_ms`].
    #[error("partial message expired")]
    Expired,
}

/// `encrypt`: AES-128-CBC, zero IV, PKCS#7, lowercase hex.
pub fn encrypt(plain: &[u8], key: &[u8; 16]) -> String {
    let ct = cbc::Encryptor::<Aes128>::new(key.into(), (&ZERO_IV).into())
        .encrypt_padded_vec::<Pkcs7>(plain);
    to_hex(&ct)
}

/// `decrypt`. Hex is decoded as Node's `Buffer.from(hex, 'hex')` does: pairs
/// up to the first invalid character, a trailing odd digit dropped. The
/// plaintext bytes are returned as is (the JS turned them into a UTF-8 string;
/// use [`String::from_utf8_lossy`] for the same result).
pub fn decrypt(hex: &str, key: &[u8; 16]) -> Result<Vec<u8>, CallV2Error> {
    let ct = node_hex_decode(hex.as_bytes());
    if ct.is_empty() || !ct.len().is_multiple_of(16) {
        return Err(CallV2Error::BlockLength(ct.len()));
    }
    cbc::Decryptor::<Aes128>::new(key.into(), (&ZERO_IV).into())
        .decrypt_padded_vec::<Pkcs7>(&ct)
        .map_err(|_| CallV2Error::BadDecrypt)
}

/// What to write on the socket for one message (`emit` in zcall-native.js):
/// `"<hex>$"` when the hex fits in 4000 characters, else 4000-character
/// parts `"<part>#<msg_id>#<total>#<index>#$"`.
pub fn encode_frames(hex: &str, msg_id: u64) -> Vec<String> {
    if hex.len() <= MAX_FRAME_HEX {
        return vec![format!("{hex}$")];
    }
    let parts: Vec<&[u8]> = hex.as_bytes().chunks(MAX_FRAME_HEX).collect();
    let total = parts.len();
    parts
        .into_iter()
        .enumerate()
        .map(|(i, p)| format!("{}#{msg_id}#{total}#{i}#$", String::from_utf8_lossy(p)))
        .collect()
}

/// One event from [`FrameParser::push`].
#[derive(Clone, PartialEq, Eq)]
pub enum Frame {
    /// The token line.
    Token(String),
    /// A decrypted message: plaintext bytes (JSON text) and the hex it came from.
    Message { plain: Vec<u8>, raw: String },
    /// A frame that did not decrypt or was rejected; `raw` is its first 80
    /// characters.
    Error { error: CallV2Error, raw: String },
    /// An incomplete split message was discarded: its parts are freed and
    /// will never produce a [`Frame::Message`]. Parts of the same `msg_id`
    /// arriving later start a new message.
    Dropped { msg_id: String, error: CallV2Error },
}

zalo_redact::redacted_debug!(
    enum Frame {
        Token,
        Message,
        Error,
        Dropped,
    }
);

/// Resource limits of a [`FrameParser`].
///
/// The JS kept every incomplete split message forever and accepted any
/// total, so a peer that never finished its messages (or announced huge
/// totals) grew memory without bound. These limits only reject what the
/// official client never sends: its frames are at most [`MAX_FRAME_HEX`]
/// hex characters plus a short `#id#total#index#` suffix, and a split
/// message's parts arrive back to back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameParserLimits {
    /// Incomplete split messages kept at once; when a new one would exceed
    /// it, the oldest is dropped ([`CallV2Error::Evicted`]). At least 1 is used.
    pub max_partial_messages: usize,
    /// Largest `total` accepted in a split part.
    pub max_parts: u32,
    /// Largest sum of the hex parts of one split message, in bytes.
    pub max_message_bytes: usize,
    /// Largest frame (bytes before its `$`, also the token line); longer
    /// input is discarded up to the next `$`.
    pub max_frame_bytes: usize,
    /// With [`FrameParser::push_at`] or [`FrameParser::expire`]: drop an
    /// incomplete message this many milliseconds after its first part.
    /// `None` disables age-based eviction.
    pub max_partial_age_ms: Option<u64>,
}

impl Default for FrameParserLimits {
    /// 16 partial messages, 1024 parts and 4 MiB of hex (2 MiB of
    /// ciphertext) per message, 64 KiB per frame, 30 s per partial message.
    fn default() -> Self {
        Self {
            max_partial_messages: 16,
            max_parts: 1024,
            max_message_bytes: 4 << 20,
            max_frame_bytes: 64 << 10,
            max_partial_age_ms: Some(30_000),
        }
    }
}

/// An incomplete split message.
#[derive(Clone)]
struct Partial {
    /// Insertion order, for evicting the oldest.
    serial: u64,
    /// `now` of the first part (0 when fed through [`FrameParser::push`]).
    first_ms: u64,
    total: u32,
    bytes: usize,
    parts: BTreeMap<u32, String>,
}

zalo_redact::redacted_debug!(struct Partial { serial, first_ms, total, bytes });

/// Incremental parser for one direction of one socket (`FrameParser`).
#[derive(Debug, Clone)]
pub struct FrameParser {
    key: [u8; 16],
    limits: FrameParserLimits,
    /// Latin-1 view of the stream: one byte per char, as `toString('latin1')`.
    buf: Vec<u8>,
    need_token: bool,
    /// Dropping an over-long frame up to its `$`.
    discarding: bool,
    /// msgId (as written) -> parts.
    chunks: HashMap<String, Partial>,
    next_serial: u64,
    /// Latest `now` seen, stamped on new partial messages.
    now_ms: u64,
}

impl FrameParser {
    /// A parser with [`FrameParserLimits::default`].
    pub fn new(key: [u8; 16], expect_token: bool) -> Self {
        Self::with_limits(key, expect_token, FrameParserLimits::default())
    }

    pub fn with_limits(key: [u8; 16], expect_token: bool, limits: FrameParserLimits) -> Self {
        Self {
            key,
            limits,
            buf: Vec::new(),
            need_token: expect_token,
            discarding: false,
            chunks: HashMap::new(),
            next_serial: 0,
            now_ms: 0,
        }
    }

    pub fn limits(&self) -> &FrameParserLimits {
        &self.limits
    }

    /// Number of incomplete split messages held.
    pub fn partial_messages(&self) -> usize {
        self.chunks.len()
    }

    /// Feed bytes from the socket; returns the frames completed by them.
    /// No age-based eviction happens here (see [`Self::push_at`]).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Frame> {
        let mut out = Vec::new();
        self.feed(chunk, &mut out);
        out
    }

    /// [`Self::push`] at time `now_ms` (any monotonic millisecond clock):
    /// first drops partial messages older than
    /// [`FrameParserLimits::max_partial_age_ms`], then parses.
    pub fn push_at(&mut self, chunk: &[u8], now_ms: u64) -> Vec<Frame> {
        let mut out = self.expire(now_ms);
        self.feed(chunk, &mut out);
        out
    }

    /// Drop the partial messages whose first part is older than
    /// [`FrameParserLimits::max_partial_age_ms`] at `now_ms`, oldest first.
    /// Nothing is dropped when that limit is `None`.
    pub fn expire(&mut self, now_ms: u64) -> Vec<Frame> {
        self.now_ms = self.now_ms.max(now_ms);
        let Some(max_age) = self.limits.max_partial_age_ms else {
            return Vec::new();
        };
        let mut old: Vec<(u64, String)> = self
            .chunks
            .iter()
            .filter(|(_, p)| now_ms.saturating_sub(p.first_ms) > max_age)
            .map(|(id, p)| (p.serial, id.clone()))
            .collect();
        old.sort_unstable();
        old.into_iter()
            .map(|(_, msg_id)| {
                self.chunks.remove(&msg_id);
                Frame::Dropped {
                    msg_id,
                    error: CallV2Error::Expired,
                }
            })
            .collect()
    }

    fn feed(&mut self, chunk: &[u8], out: &mut Vec<Frame>) {
        self.buf.extend_from_slice(chunk);
        if self.need_token {
            match self.buf.iter().position(|&b| b == b'\n') {
                Some(nl) => {
                    // Only treat it as a token if it is not already a hex frame.
                    if !starts_with_hex_frame(&self.buf) && nl <= self.limits.max_frame_bytes {
                        out.push(Frame::Token(latin1(&self.buf[..nl])));
                        self.buf.drain(..=nl);
                    }
                    self.need_token = false;
                }
                // Give up on a token line that never ends; what follows is
                // handled (and capped) as frames.
                None if self.buf.len() > self.limits.max_frame_bytes => self.need_token = false,
                None => return,
            }
        }
        loop {
            let Some(i) = self.buf.iter().position(|&b| b == b'$') else {
                if self.buf.len() > self.limits.max_frame_bytes {
                    if !self.discarding {
                        out.push(self.too_long(&self.buf));
                        self.discarding = true;
                    }
                    self.buf.clear();
                }
                return;
            };
            if self.discarding || i > self.limits.max_frame_bytes {
                if !self.discarding {
                    out.push(self.too_long(&self.buf[..i]));
                }
                self.discarding = false;
                self.buf.drain(..=i);
                continue;
            }
            let raw_bytes: Vec<u8> = js_trim(&self.buf[..i]).to_vec();
            self.buf.drain(..=i);
            if raw_bytes.is_empty() {
                continue;
            }
            let mut raw = latin1(&raw_bytes);
            if let Some((part, id, total, index)) = split_chunk(&raw_bytes) {
                match self.add_part(part, id, total, index, out) {
                    Ok(Some(joined)) => raw = joined,
                    Ok(None) => continue,
                    Err(error) => {
                        out.push(Frame::Error {
                            error,
                            raw: raw.chars().take(80).collect(),
                        });
                        continue;
                    }
                }
            }
            match decrypt(&raw, &self.key) {
                Ok(plain) => out.push(Frame::Message { plain, raw }),
                Err(error) => out.push(Frame::Error {
                    error,
                    raw: raw.chars().take(80).collect(),
                }),
            }
        }
    }

    fn too_long(&self, bytes: &[u8]) -> Frame {
        Frame::Error {
            error: CallV2Error::FrameTooLong {
                max: self.limits.max_frame_bytes,
            },
            raw: latin1(&bytes[..bytes.len().min(80)]),
        }
    }

    /// Store one part. `Ok(Some(hex))` when it completes its message,
    /// `Ok(None)` while incomplete, `Err` when this part is rejected (any
    /// partial message it invalidated is reported as [`Frame::Dropped`]).
    fn add_part(
        &mut self,
        part: String,
        id: String,
        total: u64,
        index: u64,
        out: &mut Vec<Frame>,
    ) -> Result<Option<String>, CallV2Error> {
        let max_parts = self.limits.max_parts;
        if total == 0 {
            return Err(CallV2Error::ZeroTotal);
        }
        let total32 = match u32::try_from(total) {
            Ok(t) if t <= max_parts => t,
            _ => {
                return Err(CallV2Error::TooManyParts {
                    total,
                    max: max_parts,
                });
            }
        };
        if index >= total {
            return Err(CallV2Error::PartIndexOutOfRange { index, total });
        }
        let index = index as u32; // < total <= u32::MAX
        if let Some(p) = self.chunks.get(&id)
            && p.total != total32
        {
            let expected = p.total;
            self.chunks.remove(&id);
            out.push(Frame::Dropped {
                msg_id: id,
                error: CallV2Error::TotalMismatch {
                    expected,
                    got: total,
                },
            });
            return Err(CallV2Error::TotalMismatch {
                expected,
                got: total,
            });
        }
        if !self.chunks.contains_key(&id) {
            while self.chunks.len() >= self.limits.max_partial_messages.max(1) {
                let oldest = self
                    .chunks
                    .iter()
                    .min_by_key(|(_, p)| p.serial)
                    .map(|(k, _)| k.clone())
                    .expect("non-empty");
                self.chunks.remove(&oldest);
                out.push(Frame::Dropped {
                    msg_id: oldest,
                    error: CallV2Error::Evicted,
                });
            }
            self.chunks.insert(
                id.clone(),
                Partial {
                    serial: self.next_serial,
                    first_ms: self.now_ms,
                    total: total32,
                    bytes: 0,
                    parts: BTreeMap::new(),
                },
            );
            self.next_serial += 1;
        }
        let max_bytes = self.limits.max_message_bytes;
        let p = self.chunks.get_mut(&id).expect("inserted above");
        let replaced = p.parts.get(&index).map_or(0, String::len);
        let bytes = p.bytes - replaced + part.len();
        if bytes > max_bytes {
            self.chunks.remove(&id);
            out.push(Frame::Dropped {
                msg_id: id,
                error: CallV2Error::MessageTooLarge { max: max_bytes },
            });
            return Err(CallV2Error::MessageTooLarge { max: max_bytes });
        }
        p.bytes = bytes;
        // A repeated index replaces the earlier part, as in the JS.
        p.parts.insert(index, part);
        if p.parts.len() < total32 as usize {
            return Ok(None);
        }
        let p = self.chunks.remove(&id).expect("present");
        Ok(Some(p.parts.into_values().collect()))
    }
}

/// `/^[0-9a-f]+\$/`
fn starts_with_hex_frame(buf: &[u8]) -> bool {
    let n = buf
        .iter()
        .take_while(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        .count();
    n > 0 && buf.get(n) == Some(&b'$')
}

/// `/^([0-9a-f]*)#(\d+)#(\d+)#(\d+)#$/` -> (part, msgId, total, index).
/// Numbers too large for `u64` saturate to `u64::MAX`, which the limits
/// then reject.
fn split_chunk(raw: &[u8]) -> Option<(String, String, u64, u64)> {
    let mut fields = raw.split(|&b| b == b'#');
    let part = fields.next()?;
    let id = fields.next()?;
    let total = fields.next()?;
    let index = fields.next()?;
    let tail = fields.next()?;
    if !tail.is_empty() || fields.next().is_some() {
        return None;
    }
    if !part.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let digits = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
    if !digits(id) || !digits(total) || !digits(index) {
        return None;
    }
    let num = |s: &[u8]| {
        s.iter().fold(0u64, |acc, &d| {
            acc.saturating_mul(10).saturating_add(u64::from(d - b'0'))
        })
    };
    Some((latin1(part), latin1(id), num(total), num(index)))
}

/// `String.prototype.trim` over Latin-1: tab, LF, VT, FF, CR, space, NBSP.
fn js_trim(b: &[u8]) -> &[u8] {
    let ws = |c: &u8| matches!(c, 0x09..=0x0d | 0x20 | 0xa0);
    let start = b.iter().position(|c| !ws(c)).unwrap_or(b.len());
    let end = b.iter().rposition(|c| !ws(c)).map_or(start, |e| e + 1);
    &b[start..end]
}

fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

fn to_hex(b: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(char::from(DIGITS[usize::from(x >> 4)]));
        s.push(char::from(DIGITS[usize::from(x & 0x0f)]));
    }
    s
}

fn node_hex_decode(s: &[u8]) -> Vec<u8> {
    let val = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in s.as_chunks::<2>().0 {
        match (val(pair[0]), val(pair[1])) {
            (Some(h), Some(l)) => out.push((h << 4) | l),
            _ => break,
        }
    }
    out
}
