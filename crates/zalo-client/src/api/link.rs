//! Link previews: fetching the card for a URL (`parselink`) and sending a link message
//! (`message/link`, `group/sendlink`).
//!
//! **Unverified** (behind `unverified-api`): none of the three was captured on the wire. The
//! shapes come from the official Zalo PC bundle (`compact-app-pc.*.js`): `getLinkInformation`
//! (offset 15506756), `sendLinkMessage` (14975071 area, `15537471`) and `buildParams`
//! (15532998); the response keys from `LinkParser` / `_H.transformResponse` in
//! `lazy/main-startup.*.js` (1510500..1513700), which read `data.{title, desc, thumb, src, media,
//! stream_icon}` and `error_maps`. See docs/re/link-preview.md.

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{ApiCall, NRETRY, SendResult};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `error_maps` key of the thumbnail (`bH.META_THUMB`).
const ERR_THUMB: &str = "2";
/// `error_maps` key of the document itself (`bH.DOCUMENT`).
const ERR_DOCUMENT: &str = "3";
/// `error_maps` value "download error" (`yH.DOWNLOAD_ERROR`).
const DOWNLOAD_ERROR: i64 = 2;

/// JavaScript `encodeURI`: percent-encodes everything but the characters it keeps.
pub fn encode_uri(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b";,/?:@&=+$-_.!~*'()#".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// PC's `isURIEncoded`: `decodeURIComponent(s) !== s`, which holds when `s` has a valid
/// `%XX` escape that makes up UTF-8 (a malformed escape makes the decode throw, so `false`).
pub fn is_uri_encoded(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok());
            let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) else {
                return false;
            };
            decoded.push(v);
            changed = true;
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    changed && String::from_utf8(decoded).is_ok()
}

/// `GET {file}/api/message/parselink` (11285): what the server knows about `link`.
/// Params (PC `getLinkInformation`): `{link, version: 1, imei}`; `link` is `encodeURI`d unless
/// it already is URI-encoded.
#[derive(Clone, PartialEq, Eq)]
pub struct ParseLink {
    pub link: String,
}

zalo_redact::redacted_debug!(
    struct ParseLink {}
);

impl ParseLink {
    pub fn new(link: impl Into<String>) -> Self {
        Self { link: link.into() }
    }
}

/// The `data` of a `parselink` answer.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LinkData {
    pub title: String,
    pub desc: String,
    pub thumb: String,
    /// The site (host) the card shows under the title.
    pub src: String,
    pub href: String,
    /// Media details (`type`, `mediaTitle`, ...); sent back verbatim in a link message.
    pub media: Value,
    pub stream_icon: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct LinkData {}
);

/// The decrypted envelope of `parselink`: `{data: {...}, error_maps: {...}}`.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LinkInfo {
    pub data: LinkData,
    pub error_maps: Value,
}

zalo_redact::redacted_debug!(
    struct LinkInfo {}
);

impl LinkInfo {
    /// The card, or `None` when PC would drop the preview (`_H.transformResponse`): a download
    /// error of the document, or neither a thumbnail nor both a title and a description. A
    /// thumbnail the server could not fetch (`error_maps[2]` in 0..=2) is blanked.
    pub fn card(&self) -> Option<LinkData> {
        let err = |key: &str| {
            self.error_maps
                .get(key)
                .and_then(Value::as_i64)
                .filter(|v| (0..=2).contains(v))
        };
        if err(ERR_DOCUMENT) == Some(DOWNLOAD_ERROR) {
            return None;
        }
        let d = &self.data;
        if d.thumb.is_empty() && (d.title.is_empty() || d.desc.is_empty()) {
            return None;
        }
        let mut data = d.clone();
        if err(ERR_THUMB).is_some() {
            data.thumb.clear();
        }
        Some(data)
    }
}

impl ApiCall for ParseLink {
    const COMMAND_ID: u32 = 11285;
    const DOMAIN: DomainType = DomainType::File;
    const PATH: &'static str = "/api/message/parselink";
    const METHOD: Method = Method::Get;
    type Response = LinkInfo;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let link = if is_uri_encoded(&self.link) {
            self.link.clone()
        } else {
            encode_uri(&self.link)
        };
        Some(
            Params::new()
                .with("link", link)
                .with("version", 1)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// The card of a link message (PC `content.link` of an `MSG_LINK_CLIENT`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LinkWire {
    pub href: String,
    /// The site; the card's third line.
    pub src: String,
    /// Falls back to `href` when empty (`r || a`).
    pub title: String,
    pub desc: String,
    pub thumb: String,
    /// `media.type` (0 for a plain link).
    pub kind: i64,
    /// The media object as JSON text (`JSON.stringify(media)`).
    pub media: String,
}

zalo_redact::redacted_debug!(struct LinkWire { kind });

/// `sendLinkMessage`'s base keys, then `buildParams`'s `ttl`.
fn link_params(msg: &str, link: &LinkWire, language: &str) -> Params {
    let title = if link.title.is_empty() {
        link.href.as_str()
    } else {
        link.title.as_str()
    };
    Params::new()
        .with("msg", msg)
        .with("href", link.href.as_str())
        .with("src", link.src.as_str())
        .with("title", title)
        .with("desc", link.desc.as_str())
        .with("language", language)
        .with("thumb", link.thumb.as_str())
        .with("type", link.kind)
        .with("media", link.media.as_str())
        .with("ttl", 0)
}

/// `POST {chat}/api/message/link` (11286), query `nretry`: a 1-1 link message. After the base
/// keys PC adds `toId` (note the case), `clientId` and an empty `mentionInfo`.
#[derive(Clone, PartialEq, Eq)]
pub struct SendUserLink {
    pub to_id: String,
    pub msg: String,
    pub client_id: i64,
    pub link: LinkWire,
}

zalo_redact::redacted_debug!(struct SendUserLink { client_id });

impl ApiCall for SendUserLink {
    const COMMAND_ID: u32 = 11286;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/link";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            link_params(&self.msg, &self.link, &info.language)
                .with("toId", self.to_id.as_str())
                .with("clientId", self.client_id)
                .with("mentionInfo", ""),
        )
    }
}

/// `POST {group}/api/group/sendlink` (11193), query `nretry`: a group link message. After the
/// base keys PC adds `grid`, `clientId`, `mentionInfo` (the JSON of the text's mentions) and
/// `imei`.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGroupLink {
    pub grid: String,
    pub msg: String,
    pub client_id: i64,
    pub link: LinkWire,
    /// `mentionInfo`: the JSON of the text's mentions (`[]` for none).
    pub mention_info: String,
}

zalo_redact::redacted_debug!(struct SendGroupLink { client_id });

impl ApiCall for SendGroupLink {
    const COMMAND_ID: u32 = 11193;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/sendlink";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            link_params(&self.msg, &self.link, &info.language)
                .with("grid", self.grid.as_str())
                .with("clientId", self.client_id)
                .with("mentionInfo", self.mention_info.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info() -> ClientInfo {
        let mut info = ClientInfo::new("imei-test", "box");
        info.language = "en".into();
        info
    }

    fn keys(p: &Params) -> Vec<&str> {
        p.keys().collect()
    }

    #[test]
    fn encode_uri_keeps_reserved_and_encodes_the_rest() {
        assert_eq!(
            encode_uri("https://a.vn/p?q=1&r=ê#x y"),
            "https://a.vn/p?q=1&r=%C3%AA#x%20y"
        );
        assert_eq!(encode_uri("a%b"), "a%25b");
    }

    #[test]
    fn uri_encoded_detection() {
        assert!(is_uri_encoded("https://a.vn/a%20b"));
        assert!(!is_uri_encoded("https://a.vn/ab"));
        // A malformed escape throws in decodeURIComponent: not "encoded".
        assert!(!is_uri_encoded("https://a.vn/100%"));
        assert!(!is_uri_encoded("https://a.vn/%ZZ"));
        // `%C3` alone is invalid UTF-8: decodeURIComponent throws.
        assert!(!is_uri_encoded("https://a.vn/%C3"));
    }

    #[test]
    fn parselink_request_follows_the_bundle() {
        let call = ParseLink::new("https://a.vn/ê");
        let p = call.params(&info()).unwrap();
        assert_eq!(keys(&p), ["link", "version", "imei"]);
        assert_eq!(p.get("link"), Some(&json!("https://a.vn/%C3%AA")));
        assert_eq!(p.get("version"), Some(&json!(1)));
        assert_eq!(ParseLink::METHOD, Method::Get);
        assert_eq!(ParseLink::PATH, "/api/message/parselink");
        // An already encoded link is not encoded twice.
        let p = ParseLink::new("https://a.vn/a%20b")
            .params(&info())
            .unwrap();
        assert_eq!(p.get("link"), Some(&json!("https://a.vn/a%20b")));
    }

    #[test]
    fn parselink_answer_becomes_a_card() {
        let info: LinkInfo = serde_json::from_value(json!({
            "data": {"title": "T", "desc": "D", "thumb": "https://t/x.jpg", "src": "a.vn",
                     "media": {"type": 0}, "stream_icon": ""},
            "error_maps": {}
        }))
        .unwrap();
        let card = info.card().unwrap();
        assert_eq!((card.title.as_str(), card.src.as_str()), ("T", "a.vn"));
        assert_eq!(card.thumb, "https://t/x.jpg");
    }

    #[test]
    fn card_rules_follow_transform_response() {
        let make = |data: Value, maps: Value| -> LinkInfo {
            serde_json::from_value(json!({"data": data, "error_maps": maps})).unwrap()
        };
        // A thumbnail alone is enough.
        assert!(make(json!({"thumb": "t"}), json!({})).card().is_some());
        // Title and description without a thumbnail too.
        assert!(
            make(json!({"title": "t", "desc": "d"}), json!({}))
                .card()
                .is_some()
        );
        // A title alone is not.
        assert!(make(json!({"title": "t"}), json!({})).card().is_none());
        // A document download error drops the card.
        assert!(
            make(json!({"title": "t", "desc": "d"}), json!({"3": 2}))
                .card()
                .is_none()
        );
        // A thumbnail error blanks the thumbnail but keeps a titled card.
        let c = make(
            json!({"title": "t", "desc": "d", "thumb": "x"}),
            json!({"2": 1}),
        )
        .card()
        .unwrap();
        assert!(c.thumb.is_empty());
        // PC still returns the (blanked) data when there was a thumbnail to begin with.
        assert!(
            make(json!({"thumb": "x"}), json!({"2": 1}))
                .card()
                .is_some()
        );
    }

    fn wire() -> LinkWire {
        LinkWire {
            href: "https://a.vn/".into(),
            src: "a.vn".into(),
            title: String::new(),
            desc: "D".into(),
            thumb: "https://t/x.jpg".into(),
            kind: 0,
            media: "{}".into(),
        }
    }

    #[test]
    fn user_link_message_keys() {
        let call = SendUserLink {
            to_id: "42".into(),
            msg: "look https://a.vn/ ".into(),
            client_id: 7,
            link: wire(),
        };
        let p = call.params(&info()).unwrap();
        assert_eq!(
            keys(&p),
            [
                "msg",
                "href",
                "src",
                "title",
                "desc",
                "language",
                "thumb",
                "type",
                "media",
                "ttl",
                "toId",
                "clientId",
                "mentionInfo"
            ]
        );
        // An empty title falls back to the href.
        assert_eq!(p.get("title"), Some(&json!("https://a.vn/")));
        assert_eq!(p.get("language"), Some(&json!("en")));
        assert_eq!(p.get("media"), Some(&json!("{}")));
        assert_eq!(p.get("mentionInfo"), Some(&json!("")));
        assert_eq!(SendUserLink::PATH, "/api/message/link");
        assert_eq!(SendUserLink::METHOD, Method::Post);
    }

    #[test]
    fn group_link_message_keys() {
        let call = SendGroupLink {
            grid: "99".into(),
            msg: String::new(),
            client_id: 7,
            link: wire(),
            mention_info: "[]".into(),
        };
        let p = call.params(&info()).unwrap();
        assert_eq!(
            keys(&p),
            [
                "msg",
                "href",
                "src",
                "title",
                "desc",
                "language",
                "thumb",
                "type",
                "media",
                "ttl",
                "grid",
                "clientId",
                "mentionInfo",
                "imei"
            ]
        );
        assert_eq!(p.get("imei"), Some(&json!("imei-test")));
        assert_eq!(p.get("mentionInfo"), Some(&json!("[]")));
        assert_eq!(SendGroupLink::PATH, "/api/group/sendlink");
    }
}
