//! Calls the catalogue marks **not captured** (`docs/re/web-api-catalog.md`
//! §0, §9 priorities 3 and 4): 1-1 text, 1-1 typing, stickers, reactions and
//! recall. Behind the `unverified-api` feature (off by default).
//!
//! Domains, paths and command ids come from `endpoints_table.rs`
//! (`pc-network.md` Appendix A); parameter names, order and constants from
//! zca-js@7d514b9c1b761521d5763a391858efe64b291430 (`src/apis/sendMessage.ts`,
//! `sendTypingEvent.ts`, `sendSticker.ts`, `addReaction.ts`, `undo.ts`; MIT,
//! Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, `JustKemForFun`).
//! None of this has been seen on the wire by zalor; check it against a
//! capture (catalogue §10) before relying on it.
//!
//! The request shapes were then audited against the official Zalo PC bundle
//! (`docs/re/api-verification.md`): key names, order and types follow PC
//! where it differs from zca-js (sticker `ttl`, reaction `gMsgID`/`msgType`,
//! recall key order, `seenv2` with `imei`). Response shapes are still unknown.
//!
//! Image and file upload, contact and bank cards are in [`super::upload`]
//! (multipart bodies; `docs/re/attachments.md`).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::group::{DeliveredItem, now_ms};
use super::models::UserMsg;
use super::types::{JsonString, NumStr};
use super::{ApiCall, NRETRY, SendResult};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// zca-js `sendSticker` sends `zsource: 101` (PC `SUGGESTION_DEFAULT`).
pub const STICKER_ZSOURCE: i64 = 101;

/// `destType` for a user thread (PC `DEST_TYPING.USER`).
pub const DEST_TYPE_USER: i64 = 3;
/// `destType` for an OA/page thread (PC `DEST_TYPING.PAGE`).
pub const DEST_TYPE_PAGE: i64 = 5;

/// `error_code` 211 from `undo`/`undomsg`: recall not allowed or expired
/// (PC `STR_ERR_UNDO_211`).
pub const UNDO_REFUSED: i64 = 211;

/// Whether `err` is the server refusing a recall ([`UNDO_REFUSED`]).
pub fn is_undo_refused(err: &crate::Error) -> bool {
    err.api_code().map(crate::ApiCode::code) == Some(UNDO_REFUSED)
}

/// Most items PC puts in one `seenv2` request.
pub const MAX_SEEN_ITEMS: usize = 50;

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {chat}/api/message/sms` (11151), query `nretry`: a 1-1 text.
/// Params (zca-js): `message, clientId, imei, ttl, toid`.
#[derive(Clone, PartialEq, Eq)]
pub struct SendText {
    pub message: String,
    pub client_id: i64,
    pub ttl: i64,
    pub toid: String,
}

zalo_redact::redacted_debug!(struct SendText { client_id, ttl });

impl SendText {
    pub fn new(toid: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            client_id: now_ms(),
            ttl: 0,
            toid: toid.into(),
        }
    }
}

impl ApiCall for SendText {
    const COMMAND_ID: u32 = 11151;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/sms";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("message", self.message.as_str())
                .with("clientId", self.client_id)
                .with("imei", info.imei.as_str())
                .with("ttl", self.ttl)
                .with("toid", self.toid.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {chat}/api/message/typing` (11144): 1-1 typing.
/// Params (PC `sendIsTyping`): `toid, destType, imei`. `destType` is
/// [`DEST_TYPE_USER`] for people, [`DEST_TYPE_PAGE`] for OA/page threads.
#[derive(Clone, PartialEq, Eq)]
pub struct UserTyping {
    pub toid: String,
    pub dest_type: i64,
}

zalo_redact::redacted_debug!(struct UserTyping { dest_type });

impl UserTyping {
    /// Typing to user `toid` ([`DEST_TYPE_USER`]).
    pub fn new(toid: impl Into<String>) -> Self {
        Self {
            toid: toid.into(),
            dest_type: DEST_TYPE_USER,
        }
    }
}

impl ApiCall for UserTyping {
    const COMMAND_ID: u32 = 11144;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/typing";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("toid", self.toid.as_str())
                .with("destType", self.dest_type)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// A sticker reference (`{id, cateId, type}` of a catalogue Sticker).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StickerRef {
    pub id: i64,
    pub cate_id: i64,
    pub kind: i64,
}

/// Where a sent sticker came from: PC's tracking transform (`transform`, PC@4063153) adds the
/// source as `zsource` and, for a suggested sticker, the typed keyword as `suggestKeyword`
/// (between `zsource` and `ttl`).
#[derive(Clone, PartialEq, Eq)]
pub struct StickerSource {
    /// `zsource`: the sticker-source enum of PC (`Anfm`, 100 + n).
    pub zsource: i64,
    pub suggest_keyword: Option<String>,
}

zalo_redact::redacted_debug!(struct StickerSource { zsource });

impl Default for StickerSource {
    /// A suggestion without detail (`SUGGESTION_DEFAULT`, 101), what zca-js sends.
    fn default() -> Self {
        Self {
            zsource: STICKER_ZSOURCE,
            suggest_keyword: None,
        }
    }
}

fn sticker_params(
    s: StickerRef,
    source: &StickerSource,
    client_id: i64,
    info: &ClientInfo,
) -> Params {
    let params = Params::new()
        .with("stickerId", s.id)
        .with("cateId", s.cate_id)
        .with("type", s.kind)
        .with("clientId", client_id)
        .with("imei", info.imei.as_str())
        .with("zsource", source.zsource);
    match &source.suggest_keyword {
        Some(k) => params.with("suggestKeyword", k.as_str()),
        None => params,
    }
    .with("ttl", 0)
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {chat}/api/message/sticker` (11154), query `nretry`.
/// Params (PC `sendSticker`): `stickerId, cateId, type, clientId, imei,
/// zsource, ttl, toid` (zca-js omits `ttl`).
#[derive(Clone, PartialEq, Eq)]
pub struct SendSticker {
    pub sticker: StickerRef,
    pub source: StickerSource,
    pub client_id: i64,
    pub toid: String,
}

zalo_redact::redacted_debug!(struct SendSticker { client_id });

impl ApiCall for SendSticker {
    const COMMAND_ID: u32 = 11154;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/sticker";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            sticker_params(self.sticker, &self.source, self.client_id, info)
                .with("toid", self.toid.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {group}/api/group/sticker` (11165), query `nretry`.
/// Params (PC `sendSticker`): `stickerId, cateId, type, clientId, imei,
/// zsource, ttl, grid`.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGroupSticker {
    pub sticker: StickerRef,
    pub source: StickerSource,
    pub client_id: i64,
    pub grid: String,
}

zalo_redact::redacted_debug!(struct SendGroupSticker { client_id });

impl ApiCall for SendGroupSticker {
    const COMMAND_ID: u32 = 11165;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/sticker";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            sticker_params(self.sticker, &self.source, self.client_id, info)
                .with("grid", self.grid.as_str()),
        )
    }
}

/// A reaction: icon text plus zca-js' `rType` (e.g. 3 = like, 5 = heart)
/// and `source` (6).
#[derive(Clone, PartialEq, Eq)]
pub struct Reaction {
    pub icon: String,
    pub r_type: i64,
    pub source: i64,
}

zalo_redact::redacted_debug!(struct Reaction { r_type, source });

/// The client message type of a reaction target (`rMsg[].msgType`): PC's
/// numeric type, not the wire `msgType` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientMsgType {
    /// `webchat`: 1.
    Text,
    /// `chat.photo`: 2.
    Photo,
    /// `chat.sticker`: 4.
    Sticker,
    /// `share.file`: 19.
    File,
    /// Any other PC client type, as its number.
    Other(i64),
}

impl ClientMsgType {
    /// The number sent as `msgType`.
    pub fn code(self) -> i64 {
        match self {
            Self::Text => 1,
            Self::Photo => 2,
            Self::Sticker => 4,
            Self::File => 19,
            Self::Other(n) => n,
        }
    }

    /// The type for a wire `msgType` string (zca-js
    /// `getClientMessageType`), if known.
    pub fn from_wire(msg_type: &str) -> Option<Self> {
        Some(match msg_type {
            "webchat" => Self::Text,
            "chat.photo" => Self::Photo,
            "chat.sticker" => Self::Sticker,
            "share.file" => Self::File,
            _ => return None,
        })
    }
}

/// The message reacted to.
#[derive(Clone, PartialEq, Eq)]
pub struct ReactTarget {
    /// The server `msgId`, sent as a string (`""` if not acked yet).
    pub msg_id: String,
    pub cli_msg_id: u64,
    pub msg_type: ClientMsgType,
}

zalo_redact::redacted_debug!(struct ReactTarget { cli_msg_id });

impl ReactTarget {
    /// The target for `m`, if its `cliMsgId` is numeric and its `msgType`
    /// is one [`ClientMsgType::from_wire`] knows.
    pub fn for_message(m: &UserMsg) -> Option<Self> {
        msg_ref(
            &m.msg_id,
            &m.cli_msg_id,
            ClientMsgType::from_wire(&m.msg_type)?,
        )
    }
}

#[derive(Serialize)]
struct ReactMsgRef {
    #[serde(rename = "gMsgID")]
    g_msg_id: String,
    #[serde(rename = "cMsgID")]
    c_msg_id: u64,
    #[serde(rename = "msgType")]
    msg_type: i64,
}

#[derive(Serialize)]
struct ReactMessage {
    #[serde(rename = "rMsg")]
    r_msg: Vec<ReactMsgRef>,
    #[serde(rename = "rIcon")]
    r_icon: String,
    #[serde(rename = "rType")]
    r_type: i64,
    source: i64,
}

fn react_list(target: &ReactTarget, reaction: &Reaction, client_id: i64) -> [Params; 1] {
    let message = JsonString(ReactMessage {
        r_msg: vec![ReactMsgRef {
            g_msg_id: target.msg_id.clone(),
            c_msg_id: target.cli_msg_id,
            msg_type: target.msg_type.code(),
        }],
        r_icon: reaction.icon.clone(),
        r_type: reaction.r_type,
        source: reaction.source,
    })
    .to_json();
    // PC writes `message` then `clientId`; sent with `with_ordered`, so the
    // order survives.
    [Params::new()
        .with("message", message)
        .with("clientId", client_id)]
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {reaction}/api/message/reaction` (12410).
/// Params (PC `sendReactionMessage`): `react_list: [{message: json<{rMsg:
/// [{gMsgID, cMsgID, msgType}], rIcon, rType, source}>, clientId}], toid`; no
/// `imei`.
#[derive(Clone, PartialEq, Eq)]
pub struct React {
    pub target: ReactTarget,
    pub reaction: Reaction,
    pub client_id: i64,
    pub toid: String,
}

zalo_redact::redacted_debug!(struct React { client_id });

impl ApiCall for React {
    const COMMAND_ID: u32 = 12410;
    const DOMAIN: DomainType = DomainType::Reaction;
    const PATH: &'static str = "/api/message/reaction";
    const METHOD: Method = Method::Post;
    type Response = ReactResult;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with_ordered(
                    "react_list",
                    &react_list(&self.target, &self.reaction, self.client_id),
                )
                .with("toid", self.toid.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {reaction}/api/group/reaction` (12411).
/// Params (PC): `react_list, grid, imei`.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupReact {
    pub target: ReactTarget,
    pub reaction: Reaction,
    pub client_id: i64,
    pub grid: String,
}

zalo_redact::redacted_debug!(struct GroupReact { client_id });

impl ApiCall for GroupReact {
    const COMMAND_ID: u32 = 12411;
    const DOMAIN: DomainType = DomainType::Reaction;
    const PATH: &'static str = "/api/group/reaction";
    const METHOD: Method = Method::Post;
    type Response = ReactResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with_ordered(
                    "react_list",
                    &react_list(&self.target, &self.reaction, self.client_id),
                )
                .with("grid", self.grid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// Reaction answer (zca-js: `{msgIds}`, sometimes a JSON string).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReactResult {
    pub msg_ids: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct ReactResult {}
);

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {chat}/api/message/undo` (11281): recall a 1-1 message.
/// Params (PC `undoMessage`): `msgId, toid, clientId, cliMsgIdUndo`; no
/// `imei`. Error [`UNDO_REFUSED`] means the recall is not allowed or expired.
#[derive(Clone, PartialEq, Eq)]
pub struct Undo {
    pub msg_id: String,
    pub client_id: i64,
    pub cli_msg_id_undo: String,
    pub toid: String,
}

zalo_redact::redacted_debug!(struct Undo { client_id });

impl ApiCall for Undo {
    const COMMAND_ID: u32 = 11281;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/undo";
    const METHOD: Method = Method::Post;
    type Response = UndoResult;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("msgId", self.msg_id.as_str())
                .with("toid", self.toid.as_str())
                .with("clientId", self.client_id)
                .with("cliMsgIdUndo", self.cli_msg_id_undo.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {group}/api/group/undomsg` (11192): recall a group message.
/// Params (PC): `msgId, grid, clientId, visibility, cliMsgIdUndo, imei`.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupUndo {
    pub msg_id: String,
    pub client_id: i64,
    pub cli_msg_id_undo: String,
    pub grid: String,
}

zalo_redact::redacted_debug!(struct GroupUndo { client_id });

impl ApiCall for GroupUndo {
    const COMMAND_ID: u32 = 11192;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/undomsg";
    const METHOD: Method = Method::Post;
    type Response = UndoResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("msgId", self.msg_id.as_str())
                .with("grid", self.grid.as_str())
                .with("clientId", self.client_id)
                .with("visibility", 0)
                .with("cliMsgIdUndo", self.cli_msg_id_undo.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// Recall answer (zca-js: `{status}`).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UndoResult {
    pub status: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct UndoResult { status });

/// The [`ReactTarget`] for a message's `msgId`, `cliMsgId` and client type,
/// if `cliMsgId` is numeric.
pub fn msg_ref(
    msg_id: &NumStr,
    cli_msg_id: &NumStr,
    msg_type: ClientMsgType,
) -> Option<ReactTarget> {
    Some(ReactTarget {
        msg_id: msg_id.to_string(),
        cli_msg_id: cli_msg_id.as_u64()?,
        msg_type,
    })
}

// --- 1-1 receipts ----------------------------------------------------------

/// A 1-1 receipt item: `{cmi, gmi, si, di, mt, st, at, cmd, ts}` with `mt`
/// the wire type (`originMsgType || msgType`) and `di` as given.
fn receipt_item(m: &UserMsg, di: String) -> DeliveredItem {
    let mt = m
        .extra
        .get("originMsgType")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&m.msg_type)
        .to_owned();
    let ts = m.ts.to_string();
    DeliveredItem {
        di,
        mt,
        ts: if ts.is_empty() { "-1".into() } else { ts },
        ..DeliveredItem::for_message(m)
    }
}

/// `msgInfos` of 1-1 `seenv2` (a JSON string, keys in this order).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenInfo {
    pub data: Vec<DeliveredItem>,
    /// The peer's uid.
    #[serde(rename = "senderId")]
    pub sender_id: String,
}

zalo_redact::redacted_debug!(
    struct SeenInfo {}
);

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {chat}/api/message/seenv2` (12118), query `nretry`: mark 1-1
/// messages read. Params (PC `sendSeenV2`): `msgInfos: json<{data:[{cmi, gmi,
/// si, di, mt, st, at, cmd, ts}], senderId}>, imei`. At most
/// [`MAX_SEEN_ITEMS`] items; see [`SeenV2::batches`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenV2 {
    pub msg_infos: SeenInfo,
}

impl SeenV2 {
    /// Read receipts for `messages` (received from `peer`), split into
    /// requests of at most [`MAX_SEEN_ITEMS`]. `di` is the message's `idTo`,
    /// or `"0"` when that equals `uidFrom` (PC).
    pub fn batches(peer: impl Into<String>, messages: &[UserMsg]) -> Vec<Self> {
        let peer = peer.into();
        messages
            .chunks(MAX_SEEN_ITEMS)
            .map(|chunk| Self {
                msg_infos: SeenInfo {
                    data: chunk
                        .iter()
                        .map(|m| {
                            let di = if m.id_to == m.uid_from {
                                "0".to_owned()
                            } else {
                                m.id_to.to_string()
                            };
                            receipt_item(m, di)
                        })
                        .collect(),
                    sender_id: peer.clone(),
                },
            })
            .collect()
    }
}

impl ApiCall for SeenV2 {
    const COMMAND_ID: u32 = 12118;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/seenv2";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("msgInfos", JsonString(&self.msg_infos).to_json())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `msgInfos` of 1-1 `deliveredv2` (a JSON string, keys in this order).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDeliveredInfo {
    /// 1 to also mark the messages seen.
    pub seen: i64,
    pub data: Vec<DeliveredItem>,
}

#[doc = "UNVERIFIED: from endpoints table / prior art"]
///
/// `POST {chat}/api/message/deliveredv2` (12117): ack received 1-1
/// messages. Params (PC `sendDeliveredV2`): `msgInfos: json<{seen, data:[{cmi,
/// gmi, si, di: idTo, mt, st, at, cmd, ts}]}>` only (no `imei`, no `nretry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDelivered {
    pub msg_infos: UserDeliveredInfo,
}

impl UserDelivered {
    /// Delivered (not seen) receipts for `messages`.
    pub fn delivered(messages: &[UserMsg]) -> Self {
        Self {
            msg_infos: UserDeliveredInfo {
                seen: 0,
                data: messages
                    .iter()
                    .map(|m| receipt_item(m, m.id_to.to_string()))
                    .collect(),
            },
        }
    }
}

impl ApiCall for UserDelivered {
    const COMMAND_ID: u32 = 12117;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/deliveredv2";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("msgInfos", JsonString(&self.msg_infos).to_json()))
    }
}
