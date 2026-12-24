//! The GIF picker (`giphy/trending`, `giphy/search`) and sending a GIF (`message/gif`,
//! `group/gif`).
//!
//! **Unverified** (behind `unverified-api`): none of the calls was captured on the wire. The
//! shapes come from the official Zalo PC bundle (`compact-app-pc.*.js`): `getGifTrending`,
//! `searchGif` (offsets 15513636, 15513909) and `sendGif` (15512466, `sendGifv2`). The GIF calls
//! go to the sticker domain (`apiGifDomain` = `apiStickerDomain`, `setEndpoints` @15490908). The
//! response is read leniently: PC only reads `data_list[]` of `{id, preview.url, normal.url,
//! original.{url,width,height}, hd.url}` (the picker component, @13149000 .. @13157200 and the
//! `MSG_GIF` message mapper @2162638). See docs/re/gif.md.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::types::NumStr;
use super::{ApiCall, NRETRY, SendResult};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// A picture of a GIF: its URL, and its size where the server tells it.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GifPicture {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

zalo_redact::redacted_debug!(struct GifPicture { width, height });

/// One `data_list` item.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GifWire {
    pub id: NumStr,
    pub preview: GifPicture,
    pub normal: GifPicture,
    pub original: GifPicture,
    pub hd: GifPicture,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct GifWire {}
);

/// The `data` of `giphy/trending` and `giphy/search`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GifList {
    pub data_list: Vec<GifWire>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct GifList {}
);

/// `GET {sticker}/api/message/giphy/trending` (11296): `getGifTrending(offset, limit)`.
/// Params `{offset, limit, imei}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifTrending {
    pub offset: u32,
    pub limit: u32,
}

impl ApiCall for GifTrending {
    const COMMAND_ID: u32 = 11296;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/giphy/trending";
    const METHOD: Method = Method::Get;
    type Response = GifList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("offset", self.offset)
                .with("limit", self.limit)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {sticker}/api/message/giphy/search` (11297): `searchGif(keyword, offset, limit)`.
/// Params `{keyword, offset, limit}` (no `imei`).
#[derive(Clone, PartialEq, Eq)]
pub struct GifSearch {
    pub keyword: String,
    pub offset: u32,
    pub limit: u32,
}

zalo_redact::redacted_debug!(struct GifSearch { offset, limit });

impl ApiCall for GifSearch {
    const COMMAND_ID: u32 = 11297;
    const DOMAIN: DomainType = DomainType::Sticker;
    const PATH: &'static str = "/api/message/giphy/search";
    const METHOD: Method = Method::Get;
    type Response = GifList;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("keyword", self.keyword.as_str())
                .with("offset", self.offset)
                .with("limit", self.limit),
        )
    }
}

/// A GIF of the picker, sent as a message (`sendGif` with `type: 0`).
///
/// PC builds `{thumb: normal.url, width, height: original size, msg: "", type: 0, href:
/// original.url, contentId: id, [visibility: 0 for a group], src}`, `buildParams` adds `ttl`, then
/// `toid` or `grid`, and `clientId`.
///
/// PC puts these in the query of an empty POST (`_post(url, null)`); zalor sends them as the form
/// body like its other sends.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGif {
    /// The peer's id, or the group's id without its `g` prefix.
    pub to: String,
    pub group: bool,
    pub client_id: i64,
    /// `normal.url`.
    pub thumb: String,
    pub width: u32,
    pub height: u32,
    /// `original.url`.
    pub href: String,
    /// The picked GIF's `id`.
    pub content_id: String,
    /// Where it was picked from (`SGG_SRC_*`; the floating panel is 1).
    pub source: i64,
}

zalo_redact::redacted_debug!(struct SendGif { group, client_id, width, height, source });

impl ApiCall for SendGif {
    const COMMAND_ID: u32 = 11292;
    const DOMAIN: DomainType = DomainType::File;
    const PATH: &'static str = "/api/message/gif";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let mut p = Params::new()
            .with("thumb", self.thumb.as_str())
            .with("width", self.width)
            .with("height", self.height)
            .with("msg", "")
            .with("type", 0)
            .with("href", self.href.as_str())
            .with("contentId", self.content_id.as_str());
        if self.group {
            p = p.with("visibility", 0);
        }
        p = p.with("src", self.source).with("ttl", 0);
        p = if self.group {
            p.with("grid", self.to.as_str())
        } else {
            p.with("toid", self.to.as_str())
        };
        Some(p.with("clientId", self.client_id.to_string()))
    }
}

/// `POST {file}/api/group/gif` (11194): [`SendGif`] to a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendGroupGif(pub SendGif);

impl ApiCall for SendGroupGif {
    const COMMAND_ID: u32 = 11194;
    const DOMAIN: DomainType = DomainType::File;
    const PATH: &'static str = "/api/group/gif";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        self.0.params(info)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn info() -> ClientInfo {
        ClientInfo::new("imei-test", "box")
    }

    fn keys(p: &Params) -> Vec<&str> {
        p.keys().collect()
    }

    fn gif(group: bool) -> SendGif {
        SendGif {
            to: "42".into(),
            group,
            client_id: 1_700_000_000_123,
            thumb: "https://g.test/n.gif".into(),
            width: 480,
            height: 270,
            href: "https://g.test/o.gif".into(),
            content_id: "abc".into(),
            source: 1,
        }
    }

    #[test]
    fn trending_and_search_params_follow_the_bundle() {
        let p = GifTrending {
            offset: 0,
            limit: 50,
        }
        .params(&info())
        .unwrap();
        assert_eq!(keys(&p), ["offset", "limit", "imei"]);
        assert_eq!(p.get("limit"), Some(&json!(50)));
        let p = GifSearch {
            keyword: "mèo".into(),
            offset: 10,
            limit: 10,
        }
        .params(&info())
        .unwrap();
        assert_eq!(keys(&p), ["keyword", "offset", "limit"]);
        assert_eq!(GifTrending::PATH, "/api/message/giphy/trending");
        assert_eq!(GifSearch::PATH, "/api/message/giphy/search");
    }

    #[test]
    fn send_params_for_a_user_and_a_group() {
        let p = gif(false).params(&info()).unwrap();
        assert_eq!(
            keys(&p),
            [
                "thumb",
                "width",
                "height",
                "msg",
                "type",
                "href",
                "contentId",
                "src",
                "ttl",
                "toid",
                "clientId"
            ]
        );
        assert_eq!(p.get("clientId"), Some(&json!("1700000000123")));
        assert_eq!(p.get("type"), Some(&json!(0)));
        let p = SendGroupGif(gif(true)).params(&info()).unwrap();
        assert_eq!(
            keys(&p),
            [
                "thumb",
                "width",
                "height",
                "msg",
                "type",
                "href",
                "contentId",
                "visibility",
                "src",
                "ttl",
                "grid",
                "clientId"
            ]
        );
        assert_eq!(SendGroupGif::PATH, "/api/group/gif");
    }

    #[test]
    fn a_list_reads_leniently() {
        let list: GifList = serde_json::from_value(json!({
            "data_list": [{
                "id": 77,
                "preview": {"url": "https://g.test/p.gif"},
                "normal": {"url": "https://g.test/n.gif", "width": 200, "height": 100},
                "original": {"url": "https://g.test/o.gif", "width": 480, "height": 270},
                "hd": {"url": "https://g.test/h.gif"},
                "title": "x"
            }, {"id": "x"}]
        }))
        .unwrap();
        assert_eq!(list.data_list.len(), 2);
        assert_eq!(list.data_list[0].id.as_str(), "77");
        assert_eq!(list.data_list[0].original.width, 480);
        assert!(list.data_list[1].normal.url.is_empty());
    }
}
