//! What the composer needs beyond plain text: formatted text (`textProperties`), mentions
//! (`mentionInfo`), replies (`qmsg*`), the sticker catalogue and quick messages.
//!
//! **Unverified** (behind `unverified-api`): none of these sends was captured on the wire. The
//! shapes come from the official Zalo PC bundle's request layer (`sendMentionMessage`,
//! `sendQuoteMessage`, `sendGroupQuoteMessage`, `transformQuoteMessage`, `buildParams`, the
//! sticker and quick-message callers; docs/re/rich-text.md) and agree with zca-js
//! (`sendMessage.ts`, `getQuickMessageList.ts`, `searchSticker.ts`, ...; MIT, Copyright (c)
//! 2024 - 2025 RFS-ADRENO, truong9c2208, `JustKemForFun`). The sticker catalogue *requests*
//! were captured (web-api-catalog.md §3.4, §4.6); their responses are typed leniently.
//!
//! Offsets (`pos`/`len`, `start`/`len`) are UTF-16 code units of `message`: the PC client takes
//! them from JavaScript string lengths and DOM offsets.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::group::now_ms;
use super::types::NumStr;
use super::{ApiCall, NRETRY, SendResult};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

// ---- important / urgent marks ------------------------------------------------------------------

/// A text send marked important (1) or urgent (2): PC adds `metaData: {urgency}` to the send's
/// params (`transformMessageParams`, `transformQuoteMessage`). `None` changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithUrgency<C>(pub C, pub Option<i64>);

impl<C: ApiCall> ApiCall for WithUrgency<C> {
    const COMMAND_ID: u32 = C::COMMAND_ID;
    const DOMAIN: DomainType = C::DOMAIN;
    const PATH: &'static str = C::PATH;
    const METHOD: Method = C::METHOD;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = C::EXTRA_QUERY;
    type Response = C::Response;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut params = self.0.params(info)?;
        if let Some(urgency) = self.1 {
            params.set("metaData", serde_json::json!({ "urgency": urgency }));
        }
        Some(params)
    }

    fn request(&self, info: &ClientInfo) -> crate::http::ApiRequest {
        let mut req = self.0.request(info);
        req.params = self.params(info);
        req
    }
}

// ---- wire pieces -------------------------------------------------------------------------------

/// One `mentionInfo[]` entry, in PC's key order (`getRealListMention`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MentionWire {
    pub pos: u32,
    pub len: u32,
    pub uid: String,
    /// 0 a member, 1 `@All` (uid `"-1"`).
    #[serde(rename = "type", default)]
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct MentionWire { pos, len, kind });

/// One `textProperties.styles[]` entry: `st` is one code or several joined with `,`
/// (`"b,i,c_db342e"`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleWire {
    pub start: u32,
    pub len: u32,
    pub st: String,
}

zalo_redact::redacted_debug!(struct StyleWire { start, len });

impl StyleWire {
    /// The single codes of `st`.
    pub fn codes(&self) -> impl Iterator<Item = &str> {
        self.st.split(',').map(str::trim).filter(|c| !c.is_empty())
    }
}

/// `textProperties` / rtf `params`: `{"styles":[...],"ver":N}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextProperties {
    pub styles: Vec<StyleWire>,
    pub ver: i64,
}

impl TextProperties {
    /// The JSON text for the `textProperties` param (`ver` 0, as PC's send path and zca-js).
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Parses `textProperties` JSON; `None` if it is not that shape.
    pub fn parse(json: &str) -> Option<Self> {
        serde_json::from_str(json).ok()
    }
}

/// The JSON text of `mentionInfo`.
pub fn mention_info_json(mentions: &[MentionWire]) -> String {
    serde_json::to_string(mentions).unwrap_or_default()
}

/// A received formatted text: `content` is `{action:"rtf", title, params}` with the plain text
/// in `title` and [`TextProperties`] JSON in `params`. `None` for any other content.
pub fn parse_rtf_content(content: &Value) -> Option<(String, TextProperties)> {
    let obj = content.as_object()?;
    if obj.get("action").and_then(Value::as_str) != Some("rtf") {
        return None;
    }
    let title = obj.get("title").and_then(Value::as_str)?.to_owned();
    let props = obj
        .get("params")
        .and_then(|p| match p {
            Value::String(s) => TextProperties::parse(s),
            other => serde_json::from_value(other.clone()).ok(),
        })
        .unwrap_or_default();
    Some((title, props))
}

/// The `mentions` of a received group message (top level of the message item).
pub fn parse_mentions(item: &Map<String, Value>) -> Vec<MentionWire> {
    item.get("mentions")
        .and_then(|m| match m {
            Value::String(s) => serde_json::from_str(s).ok(),
            other => serde_json::from_value(other.clone()).ok(),
        })
        .map(|list: Vec<Value>| {
            list.into_iter()
                .filter_map(|v| {
                    Some(MentionWire {
                        pos: u32::try_from(v.get("pos")?.as_u64()?).ok()?,
                        len: u32::try_from(v.get("len")?.as_u64()?).ok()?,
                        uid: match v.get("uid")? {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            _ => return None,
                        },
                        kind: v.get("type").and_then(Value::as_i64).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The quoted message of a reply (`qmsg*` params).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct QuoteWire {
    /// `qmsgOwner`: the quoted message's sender uid.
    pub owner: String,
    /// `qmsgId`: its server id.
    pub msg_id: String,
    /// `qmsgCliId`: its client id.
    pub cli_msg_id: String,
    /// `qmsgType`: PC's client message type (`CLI_MSG_TYPE_*`: text 1, photo 32, sticker 36, video 44, file 46).
    pub msg_type: i64,
    /// `qmsgTs`.
    pub ts: i64,
    /// `qmsg`: its text (rtf `title`; `""` for attachments).
    pub text: String,
    /// `qmsgAttach`: JSON text of the quoted attachment. PC sends it for groups when it has
    /// one and always for non-text quotes.
    pub attach: Option<String>,
    /// `qmsgPartialQuote`: `(pos, len)` in UTF-16 units of the selected part of `text`.
    pub partial: Option<(u32, u32)>,
}

zalo_redact::redacted_debug!(struct QuoteWire { msg_type, ts });

/// What every formatted send can carry on top of its base params.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RichExtras {
    pub styles: Vec<StyleWire>,
    pub mentions: Vec<MentionWire>,
}

impl RichExtras {
    fn text_properties(&self) -> Option<String> {
        (!self.styles.is_empty()).then(|| {
            TextProperties {
                styles: self.styles.clone(),
                ver: 0,
            }
            .to_json()
        })
    }
}

/// Client message type of a text, PC `MSG_TEXT`.
pub const CLIENT_MSG_TEXT: i64 = 1;

// ---- sends -------------------------------------------------------------------------------------

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group}/api/group/mention` (11198), query `nretry`: a group text with mentions.
/// Params (PC `sendMentionMessage` + `buildParams`): `grid, message, clientId, mentionInfo,
/// visibility, ttl` and `textProperties` when styled. PC also sends `language`; zca-js does not.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGroupMention {
    pub grid: String,
    pub message: String,
    pub client_id: i64,
    pub extras: RichExtras,
}

zalo_redact::redacted_debug!(struct SendGroupMention { client_id });

impl ApiCall for SendGroupMention {
    const COMMAND_ID: u32 = 11198;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/mention";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut p = Params::new()
            .with("grid", self.grid.as_str())
            .with("message", self.message.as_str())
            .with("clientId", self.client_id)
            .with("mentionInfo", mention_info_json(&self.extras.mentions))
            .with("language", info.language.as_str())
            .with("visibility", 0)
            .with("ttl", 0);
        if let Some(tp) = self.extras.text_properties() {
            p.set("textProperties", tp);
        }
        Some(p)
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group}/api/group/sendmsg` (11163) with `textProperties`: a styled group text without
/// mentions. The base keys are the captured `sendmsg` ones.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGroupStyled {
    pub grid: String,
    pub message: String,
    pub client_id: i64,
    pub styles: Vec<StyleWire>,
}

zalo_redact::redacted_debug!(struct SendGroupStyled { client_id });

impl ApiCall for SendGroupStyled {
    const COMMAND_ID: u32 = 11163;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/sendmsg";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut p = Params::new()
            .with("message", self.message.as_str())
            .with("clientId", self.client_id)
            .with("imei", info.imei.as_str())
            .with("ttl", 0)
            .with("visibility", 0)
            .with("grid", self.grid.as_str());
        let extras = RichExtras {
            styles: self.styles.clone(),
            mentions: Vec::new(),
        };
        if let Some(tp) = extras.text_properties() {
            p.set("textProperties", tp);
        }
        Some(p)
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {chat}/api/message/sms` (11151) with `textProperties`: a styled 1-1 text.
#[derive(Clone, PartialEq, Eq)]
pub struct SendUserStyled {
    pub toid: String,
    pub message: String,
    pub client_id: i64,
    pub styles: Vec<StyleWire>,
}

zalo_redact::redacted_debug!(struct SendUserStyled { client_id });

impl ApiCall for SendUserStyled {
    const COMMAND_ID: u32 = 11151;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/sms";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut p = Params::new()
            .with("message", self.message.as_str())
            .with("clientId", self.client_id)
            .with("imei", info.imei.as_str())
            .with("ttl", 0)
            .with("toid", self.toid.as_str());
        let extras = RichExtras {
            styles: self.styles.clone(),
            mentions: Vec::new(),
        };
        if let Some(tp) = extras.text_properties() {
            p.set("textProperties", tp);
        }
        Some(p)
    }
}

/// `transformQuoteMessage`: styles, the attachment and mentions after the base keys.
fn quote_tail(p: &mut Params, quote: &QuoteWire, extras: &RichExtras, group: bool) {
    if let Some(tp) = extras.text_properties() {
        p.set("textProperties", tp);
    }
    match &quote.attach {
        Some(a) if group || quote.msg_type != CLIENT_MSG_TEXT => p.set("qmsgAttach", a.as_str()),
        None if quote.msg_type != CLIENT_MSG_TEXT => p.set("qmsgAttach", ""),
        _ => {}
    }
    if group && !extras.mentions.is_empty() {
        p.set("mentionInfo", mention_info_json(&extras.mentions));
    }
    if let Some((pos, len)) = quote.partial {
        p.set(
            "qmsgPartialQuote",
            format!(r#"{{"pos":{pos},"len":{len}}}"#),
        );
    }
    p.set("ttl", 0);
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {chat}/api/message/quote` (11771), query `nretry`: a 1-1 reply.
/// Params (PC `sendQuoteMessage`): `toid, message, clientId, qmsgOwner, qmsgId, qmsgCliId,
/// qmsgType, qmsgTs, qmsg, imei`, then `textProperties`, `qmsgAttach` (non-text quotes), `ttl`.
#[derive(Clone, PartialEq, Eq)]
pub struct SendUserQuote {
    pub toid: String,
    pub message: String,
    pub client_id: i64,
    pub quote: QuoteWire,
    pub extras: RichExtras,
}

zalo_redact::redacted_debug!(struct SendUserQuote { client_id });

impl ApiCall for SendUserQuote {
    const COMMAND_ID: u32 = 11771;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/quote";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let q = &self.quote;
        let mut p = Params::new()
            .with("toid", self.toid.as_str())
            .with("message", self.message.as_str())
            .with("clientId", self.client_id)
            .with("qmsgOwner", q.owner.as_str())
            .with("qmsgId", q.msg_id.as_str())
            .with("qmsgCliId", q.cli_msg_id.as_str())
            .with("qmsgType", q.msg_type)
            .with("qmsgTs", q.ts)
            .with("qmsg", q.text.as_str())
            .with("imei", info.imei.as_str());
        quote_tail(&mut p, q, &self.extras, false);
        Some(p)
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `POST {group}/api/group/quote` (11197), query `nretry`: a group reply.
/// Params (PC `sendGroupQuoteMessage`): `grid, message, clientId, qmsgOwner, qmsgId, qmsgCliId,
/// qmsgType, qmsg, qmsgTs, visibility`, then `textProperties`, `qmsgAttach`, `mentionInfo`,
/// `ttl`.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGroupQuote {
    pub grid: String,
    pub message: String,
    pub client_id: i64,
    pub quote: QuoteWire,
    pub extras: RichExtras,
}

zalo_redact::redacted_debug!(struct SendGroupQuote { client_id });

impl ApiCall for SendGroupQuote {
    const COMMAND_ID: u32 = 11197;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/quote";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let q = &self.quote;
        let mut p = Params::new()
            .with("grid", self.grid.as_str())
            .with("message", self.message.as_str())
            .with("clientId", self.client_id)
            .with("language", info.language.as_str())
            .with("qmsgOwner", q.owner.as_str())
            .with("qmsgId", q.msg_id.as_str())
            .with("qmsgCliId", q.cli_msg_id.as_str())
            .with("qmsgType", q.msg_type)
            .with("qmsg", q.text.as_str())
            .with("qmsgTs", q.ts)
            .with("visibility", 0);
        quote_tail(&mut p, q, &self.extras, true);
        Some(p)
    }
}

/// `clientId` for a send: the caller's (a model local id) or now.
pub fn client_id_or_now(id: Option<u64>) -> i64 {
    id.and_then(|i| i64::try_from(i).ok())
        .unwrap_or_else(now_ms)
}

// ---- sticker catalogue -------------------------------------------------------------------------

/// A catalogue sticker (`sticker_detail`, `category/sticker_detail` items).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StickerDetail {
    pub id: NumStr,
    pub cate_id: NumStr,
    #[serde(rename = "type")]
    pub kind: i64,
    pub text: String,
    pub uri: String,
    pub sticker_url: String,
    pub sticker_sprite_url: String,
    pub sticker_webp_url: Option<String>,
    pub total_frames: i64,
    /// Milliseconds one sprite frame stays (PC's `setInterval(.., duration || 250)`).
    pub duration: i64,
    /// The frame shown at rest.
    pub fkey: Option<i64>,
    pub checksum: String,
    pub version: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct StickerDetail { kind, total_frames, duration });

impl StickerDetail {
    /// The still picture PC shows in the panel: `stickerWebpUrl`, else `stickerUrl`.
    pub fn still_url(&self) -> Option<&str> {
        self.sticker_webp_url
            .as_deref()
            .filter(|u| !u.is_empty())
            .or_else(|| Some(self.sticker_url.as_str()).filter(|u| !u.is_empty()))
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {sticker}/api/message/sticker/personalized/list` (11745): the user's sticker packs.
/// Params `{imei}` → `{sticker_cates:[int], version, removeSticker, expired_time}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetMyStickerPacks;

/// `personalized/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MyStickerPacks {
    pub sticker_cates: Vec<NumStr>,
    pub version: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct MyStickerPacks {}
);

impl ApiCall for GetMyStickerPacks {
    const COMMAND_ID: u32 = 11745;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/personalized/list";
    const METHOD: Method = Method::Get;
    type Response = MyStickerPacks;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {sticker}/api/message/sticker/category/detail` (11156): a pack's name and icons.
/// Params `{cid}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetStickerPackInfo {
    pub cid: u64,
}

/// `category/detail` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StickerPackInfo {
    pub id: NumStr,
    pub name: String,
    pub desc: String,
    pub total_image: i64,
    pub thumb_url: String,
    pub icon_url: String,
    pub icon_preview: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct StickerPackInfo { total_image });

impl ApiCall for GetStickerPackInfo {
    const COMMAND_ID: u32 = 11156;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/category/detail";
    const METHOD: Method = Method::Get;
    type Response = StickerPackInfo;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("cid", self.cid))
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {sticker}/api/message/sticker/category/sticker_detail` (11284): the stickers of a pack.
/// Params `{"cid":"<id>"}` (a string, as PC builds it by hand) → `[Sticker]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetPackStickers {
    pub cid: u64,
}

impl ApiCall for GetPackStickers {
    const COMMAND_ID: u32 = 11284;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/category/sticker_detail";
    const METHOD: Method = Method::Get;
    type Response = Vec<StickerDetail>;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("cid", self.cid.to_string()))
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {sticker}/api/message/sticker/sticker_detail` (11279): one sticker. Params `{sid}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetStickerDetail {
    pub sid: u64,
}

impl ApiCall for GetStickerDetail {
    const COMMAND_ID: u32 = 11279;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/sticker_detail";
    const METHOD: Method = Method::Get;
    type Response = StickerDetail;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("sid", self.sid))
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {sticker}/api/message/sticker/category/list/v2` (12020): every pack the client offers, as
/// a JSON file's URL with an inline copy. PC sends an encrypted empty string as `params`; an
/// empty object is sent here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetStickerCatalogue;

/// `category/list/v2` data: `{dataUrl, cs, data, exCateIds}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StickerCatalogue {
    pub data_url: String,
    pub data: Value,
    /// Packs PC leaves out of the list.
    pub ex_cate_ids: Vec<NumStr>,
}

zalo_redact::redacted_debug!(
    struct StickerCatalogue {}
);

impl StickerCatalogue {
    /// The packs in `list` (the file's or the inline array), without the excluded ones. Entries
    /// without an id are skipped.
    pub fn packs(&self, list: &Value) -> Vec<StickerPackInfo> {
        let excluded: Vec<u64> = self.ex_cate_ids.iter().filter_map(NumStr::as_u64).collect();
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| crate::api::from_value_lenient::<StickerPackInfo>(v.clone()).ok())
            .filter(|p| p.id.as_u64().is_some_and(|id| !excluded.contains(&id)))
            .collect()
    }
}

impl ApiCall for GetStickerCatalogue {
    const COMMAND_ID: u32 = 12020;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/category/list/v2";
    const METHOD: Method = Method::Get;
    type Response = StickerCatalogue;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new())
    }
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {sticker}/api/message/sticker/personalized/update` (11746): replaces the account's pack
/// list. Params `{version, sticker_cates, imei}`, `version` as `personalized/list` gave it.
#[derive(Clone, PartialEq)]
pub struct UpdateMyStickerPacks {
    pub version: Value,
    pub cates: Vec<u64>,
}

zalo_redact::redacted_debug!(
    struct UpdateMyStickerPacks {}
);

impl ApiCall for UpdateMyStickerPacks {
    const COMMAND_ID: u32 = 11746;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/personalized/update";
    const METHOD: Method = Method::Get;
    type Response = MyStickerPacks;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("version", self.version.clone())
                .with("sticker_cates", self.cates.clone())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// A search hit: `{sticker_id, cate_id, type}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StickerHit {
    pub sticker_id: NumStr,
    pub cate_id: NumStr,
    #[serde(rename = "type")]
    pub kind: i64,
}

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {sticker}/api/message/sticker/search` (11747): stickers by keyword.
/// Params `{keyword, limit, srcType:0, imei}` → `[{sticker_id, cate_id, type}]`.
#[derive(Clone, PartialEq, Eq)]
pub struct SearchStickers {
    pub keyword: String,
    pub limit: u32,
}

zalo_redact::redacted_debug!(struct SearchStickers { limit });

impl ApiCall for SearchStickers {
    const COMMAND_ID: u32 = 11747;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/search";
    const METHOD: Method = Method::Get;
    type Response = Vec<StickerHit>;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("keyword", self.keyword.as_str())
                .with("limit", self.limit)
                .with("srcType", 0)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[doc = "UNVERIFIED: from the PC bundle"]
///
/// `GET {sticker}/api/message/sticker/suggest/keywords` (11740): the words PC suggests stickers
/// for while the user types (`getStickerListKeyWords`, PC@15508389). Params `{imei}` →
/// `{keywords:[string], word_search:int}`; `word_search` is the most words a typed text may have
/// (`initSuggestStickerData`, PC@20722219).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetStickerSuggestKeywords;

/// `suggest/keywords` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StickerSuggestKeywords {
    pub keywords: Vec<String>,
    pub word_search: u32,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct StickerSuggestKeywords { word_search });

impl ApiCall for GetStickerSuggestKeywords {
    const COMMAND_ID: u32 = 11740;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/suggest/keywords";
    const METHOD: Method = Method::Get;
    type Response = StickerSuggestKeywords;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

#[doc = "UNVERIFIED: from the PC bundle"]
///
/// `GET {sticker}/api/message/sticker/suggest/stickers` (11741): stickers for a typed keyword
/// (`getStickerSuggestion`, PC@15508610). Params `{keyword, gif:1, guggy:0, imei}` →
/// `{sugg_sticker:[{sticker_id, cate_id, ..}], sugg_gif, sugg_guggy, expired_time}`.
#[derive(Clone, PartialEq, Eq)]
pub struct SuggestStickers {
    pub keyword: String,
}

zalo_redact::redacted_debug!(
    struct SuggestStickers {}
);

/// `suggest/stickers` data: only the stickers are used.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StickerSuggestions {
    pub sugg_sticker: Vec<StickerHit>,
    pub expired_time: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct StickerSuggestions {}
);

impl ApiCall for SuggestStickers {
    const COMMAND_ID: u32 = 11741;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/sticker/suggest/stickers";
    const METHOD: Method = Method::Get;
    type Response = StickerSuggestions;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("keyword", self.keyword.as_str())
                .with("gif", 1)
                .with("guggy", 0)
                .with("imei", info.imei.as_str()),
        )
    }
}

// ---- quick messages ----------------------------------------------------------------------------

/// A quick message: `{id, keyword, type, message:{title, params}, media, ...}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QuickMessageItem {
    pub id: NumStr,
    pub keyword: String,
    #[serde(rename = "type")]
    pub kind: i64,
    pub message: QuickMessageText,
    pub media: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct QuickMessageItem { kind });

/// `message` of a quick message.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickMessageText {
    pub title: String,
    pub params: Option<Value>,
}

zalo_redact::redacted_debug!(
    struct QuickMessageText {}
);

/// `quickmessage/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickMessageList {
    pub cursor: Value,
    pub version: Value,
    pub items: Vec<QuickMessageItem>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct QuickMessageList {}
);

#[doc = "UNVERIFIED: from the PC bundle / prior art"]
///
/// `GET {quick_message}/api/quickmessage/list` (12025). Params `{version:0, lang:0, imei}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetQuickMessages;

impl ApiCall for GetQuickMessages {
    const COMMAND_ID: u32 = 12025;
    const DOMAIN: DomainType = DomainType::QuickMessage;
    const PATH: &'static str = "/api/quickmessage/list";
    const METHOD: Method = Method::Get;
    type Response = QuickMessageList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("version", 0)
                .with("lang", 0)
                .with("imei", info.imei.as_str()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_properties_json_shape() {
        let tp = TextProperties {
            styles: vec![StyleWire {
                start: 0,
                len: 4,
                st: "b,c_db342e".into(),
            }],
            ver: 0,
        };
        assert_eq!(
            tp.to_json(),
            r#"{"styles":[{"start":0,"len":4,"st":"b,c_db342e"}],"ver":0}"#
        );
        assert_eq!(TextProperties::parse(&tp.to_json()), Some(tp.clone()));
        assert_eq!(tp.styles[0].codes().collect::<Vec<_>>(), ["b", "c_db342e"]);
    }

    #[test]
    fn mention_info_key_order() {
        let m = [MentionWire {
            pos: 0,
            len: 4,
            uid: "-1".into(),
            kind: 1,
        }];
        assert_eq!(
            mention_info_json(&m),
            r#"[{"pos":0,"len":4,"uid":"-1","type":1}]"#
        );
    }

    #[test]
    fn rtf_content_and_mentions_parse() {
        let content = json!({
            "action": "rtf",
            "title": "Chào @An",
            "params": "{\"styles\":[{\"start\":0,\"len\":4,\"st\":\"b\"}],\"ver\":1}",
            "childnumber": 0, "description": "", "href": "", "type": ""
        });
        let (title, props) = parse_rtf_content(&content).unwrap();
        assert_eq!(title, "Chào @An");
        assert_eq!(props.ver, 1);
        assert_eq!(props.styles[0].st, "b");
        assert!(parse_rtf_content(&json!("plain")).is_none());
        assert!(parse_rtf_content(&json!({"action": "recommened.link"})).is_none());

        let item = json!({"mentions": [{"uid": "123", "pos": 5, "len": 3, "type": 0}, {"uid": 7, "pos": 0, "len": 1}]});
        let m = parse_mentions(item.as_object().unwrap());
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].uid, "123");
        assert_eq!(m[1].uid, "7");
        assert_eq!(m[1].kind, 0);
    }

    #[test]
    fn the_sticker_catalogue_skips_excluded_and_unreadable_entries() {
        let catalogue: StickerCatalogue = crate::api::from_value_lenient(
            json!({"dataUrl": "https://c.test/l.json", "cs": "x", "data": [], "exCateIds": [2]}),
        )
        .unwrap();
        let list = json!([{"id": 1, "name": "A", "totalImage": 8}, {"id": 2}, {"name": "?"}, 5]);
        let packs = catalogue.packs(&list);
        assert_eq!(packs.len(), 1);
        assert_eq!((packs[0].name.as_str(), packs[0].total_image), ("A", 8));
    }

    #[test]
    fn sticker_responses_parse() {
        let s: StickerDetail = crate::api::from_value_lenient(json!({
            "id": 21979, "cateId": 10307, "type": 7, "text": "", "uri": "",
            "stickerUrl": "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=21979&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=21979&size=130",
            "stickerWebpUrl": null, "totalFrames": 12, "duration": 1200, "checksum": "x",
            "version": 1, "fssInfo": null, "extInfo": null
        }))
        .unwrap();
        assert_eq!(s.id, "21979");
        assert_eq!(s.cate_id, "10307");
        assert_eq!(s.kind, 7);
        assert!(s.still_url().unwrap().contains("webpc"));

        let hits: Vec<StickerHit> =
            crate::api::from_value_lenient(json!([{"sticker_id": 1, "cate_id": 2, "type": 7}]))
                .unwrap();
        assert_eq!(hits[0].sticker_id, "1");
        let mine: MyStickerPacks = crate::api::from_value_lenient(
            json!({"sticker_cates": [10307, 10308], "version": 3, "expired_time": 0, "removeSticker": []}),
        )
        .unwrap();
        assert_eq!(mine.sticker_cates.len(), 2);
        let kw: StickerSuggestKeywords = crate::api::from_value_lenient(
            json!({"keywords": ["chào", "hello"], "word_search": 3}),
        )
        .unwrap();
        assert_eq!((kw.keywords.len(), kw.word_search), (2, 3));
        let sug: StickerSuggestions = crate::api::from_value_lenient(json!({
            "sugg_sticker": [{"sticker_id": 5, "cate_id": 9, "type": 7}], "sugg_gif": [], "expired_time": 600
        }))
        .unwrap();
        assert_eq!(sug.sugg_sticker[0].sticker_id, "5");
        let q: QuickMessageList = crate::api::from_value_lenient(json!({
            "cursor": 0, "version": 1,
            "items": [{"id": 9, "keyword": "chao", "type": 0, "createdTime": 1, "lastModified": 1,
                       "message": {"title": "Xin chào!", "params": null}, "media": null}]
        }))
        .unwrap();
        assert_eq!(q.items[0].keyword, "chao");
        assert_eq!(q.items[0].message.title, "Xin chào!");
    }
}
