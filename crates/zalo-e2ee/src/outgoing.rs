//! The params of encrypted sends other than plain text (`docs/re/e2ee.md` §6.1): one entry
//! per recipient device for 1-1 (`listParams`), one entry for a group. Keys are kept in the
//! order Zalo PC writes them (`buildMsgParams` → `buildParams`, the per-type builders of the
//! E2EE send controller), which a plain JSON map would not keep.
//!
//! Each builder takes the plaintext fields and an `enc` closure that encrypts one field for
//! the entry's device (or the group); empty fields stay empty, as in PC's `encrypt`.

use serde_json::{Value, json};

use crate::Result;
use crate::content::number_bytes;
use crate::media;
use crate::protocol::E2eeExt;

mod rich;
pub use rich::{Forward, GifFields, LinkFields, forward, gif, link};

/// One JSON object, keys in insertion order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry(Vec<(String, Value)>);

impl Entry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, key: &str, value: impl Into<Value>) -> &mut Self {
        self.0.retain(|(k, _)| k != key);
        self.0.push((key.to_owned(), value.into()));
        self
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The chat's disappearing time in milliseconds (`ttl`, 0 none), in the place the builder
    /// put it: PC's `buildParams` writes it from the send's options.
    pub fn set_ttl(&mut self, ttl: i64) {
        if let Some((_, v)) = self.0.iter_mut().find(|(k, _)| k == "ttl") {
            *v = ttl.into();
        }
    }

    /// `{"k":v,…}` in insertion order.
    pub fn to_json(&self) -> String {
        let fields: Vec<String> = self
            .0
            .iter()
            .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), v))
            .collect();
        format!("{{{}}}", fields.join(","))
    }

    /// The tail of a 1-1 entry: `e2eeExt, ttl, toId, platform`.
    pub fn device_tail(&mut self, ext: &E2eeExt, to_uid: &str, device: u32) -> &mut Self {
        self.push("e2eeExt", serde_json::to_string(ext).expect("plain struct"))
            .push("ttl", 0)
            .push("toId", to_uid)
            .push("platform", device)
    }

    /// The tail of a group entry: `e2eeExt` (`{"version":0,"compat_version":0}`, no ids), `ttl`.
    pub fn group_tail(&mut self) -> &mut Self {
        self.push(
            "e2eeExt",
            serde_json::to_string(&E2eeExt::default()).expect("plain struct"),
        )
        .push("ttl", 0)
    }
}

/// Where an entry goes, which decides how it ends.
#[derive(Clone, Copy)]
pub enum Tail<'a> {
    /// One device of a 1-1 chat.
    Device {
        ext: &'a E2eeExt,
        to: &'a str,
        device: u32,
    },
    /// An encrypted group.
    Group { grid: &'a str, client_id: i64 },
}

impl Entry {
    /// Ends the entry for where it goes: [`Entry::device_tail`], or `visibility, grid,
    /// clientId` and [`Entry::group_tail`].
    pub fn finish(&mut self, tail: Tail<'_>) -> &mut Self {
        match tail {
            Tail::Device { ext, to, device } => self.device_tail(ext, to, device),
            Tail::Group { grid, client_id } => {
                self.push("visibility", 0)
                    .push("grid", grid)
                    .push("clientId", client_id);
                self.group_tail()
            }
        }
    }
}

/// `listParams` = `JSON.stringify(entries)`.
pub fn list_params(entries: &[Entry]) -> String {
    let parts: Vec<String> = entries.iter().map(Entry::to_json).collect();
    format!("[{}]", parts.join(","))
}

fn enc_str(enc: &mut dyn FnMut(&[u8]) -> Result<String>, s: &str) -> Result<String> {
    if s.is_empty() {
        Ok(String::new())
    } else {
        enc(s.as_bytes())
    }
}

/// A URL with its `e2esession` value replaced by that value's ciphertext; `""` when the URL
/// has no key (`_rebuildFileAsync`).
fn enc_url(enc: &mut dyn FnMut(&[u8]) -> Result<String>, url: &str) -> Result<String> {
    match media::key_param(url).filter(|k| !k.is_empty()) {
        Some(key) => Ok(media::with_key_param(url, &enc(key.as_bytes())?)),
        None => Ok(String::new()),
    }
}

/// A sticker (`/api/e2ee/pc/message/sticker`): `stickerId, cateId, type` are the encrypted
/// 4-byte numbers, then `clientId`.
pub fn sticker(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    id: i64,
    cate_id: i64,
    kind: i64,
    client_id: i64,
) -> Result<Entry> {
    let mut e = Entry::new();
    e.push("stickerId", enc(&number_bytes(id))?)
        .push("cateId", enc(&number_bytes(cate_id))?)
        .push("type", enc(&number_bytes(kind))?)
        .push("clientId", client_id);
    Ok(e)
}

/// The quoted message of a 1-1 reply.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct QuoteFields {
    /// The quoted text (or a non-text message's summary).
    pub msg: String,
    /// `qmsgAttach` for a quoted non-text message (JSON), else empty.
    pub attach: String,
    /// The quoted message owner's display name (`qmsgOwnerDName`).
    pub owner_name: String,
    /// The owner's *global* id (`/api/gid/encrypt`), for `qmsgOwner`.
    pub owner_global_id: String,
    pub msg_id: String,
    pub cli_msg_id: String,
    pub msg_type: i64,
    pub ts: i64,
}

zalo_redact::redacted_debug!(struct QuoteFields { msg_type, ts });

/// A 1-1 reply (`/api/e2ee/pc/message/quote`), for one device. Fields encrypted in PC's order
/// `[text, qmsg, qmsgAttach, styles, ownerDName, owner global id]`; keys
/// `toId, message, qmsgOwner, qmsgId, qmsgOwnerDName, qmsgCliId, qmsgType, qmsgTs, qmsg,
/// platform, textProperties?, qmsgAttach?, e2eeExt, qmsgTTL, ttl`.
pub fn quote(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    text: &str,
    styles: Option<&str>,
    q: &QuoteFields,
    ext: &E2eeExt,
    to_uid: &str,
    device: u32,
) -> Result<Entry> {
    let c0 = enc_str(enc, text)?;
    let c1 = enc_str(enc, &q.msg)?;
    let c2 = enc_str(enc, &q.attach)?;
    let c3 = enc_str(enc, styles.unwrap_or(""))?;
    let c4 = enc_str(enc, &q.owner_name)?;
    let c5 = enc_str(enc, &q.owner_global_id)?;
    let mut e = Entry::new();
    e.push("toId", to_uid)
        .push("message", c0)
        .push("qmsgOwner", c5)
        .push(
            "qmsgId",
            if q.msg_id.is_empty() || q.msg_id == "0" {
                "1".to_owned()
            } else {
                q.msg_id.clone()
            },
        )
        .push("qmsgOwnerDName", c4)
        .push("qmsgCliId", q.cli_msg_id.as_str())
        .push("qmsgType", q.msg_type)
        .push("qmsgTs", q.ts)
        .push("qmsg", c1)
        .push("platform", device);
    if !c3.is_empty() {
        e.push("textProperties", c3);
    }
    if !c2.is_empty() {
        e.push("qmsgAttach", c2);
    }
    e.push("e2eeExt", serde_json::to_string(ext).expect("plain struct"))
        .push("qmsgTTL", 0)
        .push("ttl", 0);
    Ok(e)
}

/// An uploaded E2EE photo: the URLs carry `?e2esession=<key>`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PhotoFields {
    pub photo_id: String,
    pub client_id: i64,
    pub desc: String,
    pub width: u32,
    pub height: u32,
    pub raw_url: String,
    pub thumb_url: String,
    pub normal_url: String,
    pub hd_url: String,
}

zalo_redact::redacted_debug!(struct PhotoFields { client_id, width, height });

impl PhotoFields {
    /// `prmE2EE` (`sendMsgPhotoAsync`): the photo's params, with the keyed URLs.
    pub fn params_json(&self) -> String {
        json!({
            "flip": 0, "width": self.width, "height": self.height, "rotation": 0,
            "hdUrl": self.hd_url, "rawUrl": self.raw_url, "rawThumbUrl": "",
            "id_in_group": 0, "is_group_layout": 0, "hd": 0,
            "group_layout_id": 0, "total_item_in_group": 0,
        })
        .to_string()
    }
}

/// A photo (`/api/e2ee/pc/{message,group}/photo`). Fields encrypted in PC's order
/// `[desc, prmE2EE, key(thumbUrl), key(normalUrl), key(hdUrl), key(rawUrl), key(oriUrl)]`.
/// A group's entry has `oriUrl` where a 1-1 one has `normalUrl` (as the plain send).
pub fn photo(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    p: &PhotoFields,
    tail: Tail<'_>,
) -> Result<Entry> {
    let group = matches!(tail, Tail::Group { .. });
    let desc = enc_str(enc, &p.desc)?;
    let params = enc(p.params_json().as_bytes())?;
    let thumb = enc_url(enc, &p.thumb_url)?;
    let normal = enc_url(enc, &p.normal_url)?;
    let hd = enc_url(enc, &p.hd_url)?;
    let raw = enc_url(enc, &p.raw_url)?;
    let mut e = Entry::new();
    e.push("photoId", p.photo_id.as_str())
        .push("clientId", p.client_id)
        .push("desc", desc)
        .push("width", p.width)
        .push("height", p.height)
        .push("rawUrl", raw)
        .push("thumbUrl", thumb);
    if group {
        e.push("oriUrl", normal).push("hdUrl", hd);
    } else {
        e.push("normalUrl", normal)
            .push("hdUrl", hd)
            .push("oriUrl", "");
    }
    e.push("prmE2EE", params);
    e.finish(tail);
    Ok(e)
}

/// An uploaded E2EE file.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct FileFields {
    pub file_id: String,
    pub client_id: i64,
    pub file_name: String,
    /// The URL with `?e2esession=<key>`.
    pub file_url: String,
    pub size: u64,
    /// MD5 of the plaintext, hex.
    pub checksum: String,
}

zalo_redact::redacted_debug!(struct FileFields { client_id, size });

impl FileFields {
    /// `prmE2EE` (`_sendMsgFileAsync`).
    pub fn params_json(&self) -> String {
        let ext = self
            .file_name
            .rsplit_once('.')
            .map_or("", |(_, e)| e)
            .to_lowercase();
        json!({
            "fileSize": self.size.to_string(), "checksum": self.checksum, "checksumSha": "",
            "fileExt": ext, "fdata": "{}", "fType": 1,
        })
        .to_string()
    }
}

/// A file (`/api/e2ee/pc/{message,group}/file`). Fields encrypted in PC's order
/// `[key(fileUrl), key(thumbUrl), prmE2EE, fileName, thumb]`; no thumbnail.
pub fn file(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    f: &FileFields,
    tail: Tail<'_>,
) -> Result<Entry> {
    let url = enc_url(enc, &f.file_url)?;
    let params = enc(f.params_json().as_bytes())?;
    let name = enc_str(enc, &f.file_name)?;
    let mut e = Entry::new();
    e.push("fileId", f.file_id.as_str())
        .push("fileName", name)
        .push("clientId", f.client_id)
        .push("fileUrl", url)
        .push("prmE2EE", params)
        .push("thumb", "");
    e.finish(tail);
    Ok(e)
}

/// A group text (`/api/e2ee/pc/group/sms`): `message, textProperties?, visibility, grid,
/// clientId, e2eeExt, ttl`; the body is this entry itself (no `listParams`).
pub fn group_text(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    text: &str,
    styles: Option<&str>,
    grid: &str,
    client_id: i64,
) -> Result<Entry> {
    let message = enc(text.as_bytes())?;
    let props = enc_str(enc, styles.unwrap_or(""))?;
    let mut e = Entry::new();
    e.push("message", message);
    if !props.is_empty() {
        e.push("textProperties", props);
    }
    e.push("visibility", 0)
        .push("grid", grid)
        .push("clientId", client_id);
    e.group_tail();
    Ok(e)
}

/// A mention in a group entry: `uid` is replaced by the member's *global* id, encrypted
/// (`sendMentionMessage`, `getGlobalId`).
#[derive(Clone, PartialEq, Eq)]
pub struct GroupMention {
    pub pos: u32,
    pub len: u32,
    /// 0 a member, 1 `@All`.
    pub kind: i64,
    pub global_id: String,
}

zalo_redact::redacted_debug!(struct GroupMention { pos, len, kind });

/// `mentionInfo`: `[{pos, len, type, gUid}]`, each `gUid` encrypted.
fn mention_info(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    mentions: &[GroupMention],
) -> Result<String> {
    let mut out = Vec::with_capacity(mentions.len());
    for m in mentions {
        let gid = enc_str(enc, &m.global_id)?;
        out.push(format!(
            r#"{{"pos":{},"len":{},"type":{},"gUid":{}}}"#,
            m.pos,
            m.len,
            m.kind,
            Value::String(gid)
        ));
    }
    Ok(format!("[{}]", out.join(",")))
}

/// A group text with mentions (`/api/e2ee/pc/group/mention`): `message, mentionInfo,
/// visibility, textProperties?, grid, clientId, e2eeExt, ttl`. Encrypted in PC's order: the
/// text, the styles, then each mention's id.
pub fn group_mention(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    text: &str,
    styles: Option<&str>,
    mentions: &[GroupMention],
    grid: &str,
    client_id: i64,
) -> Result<Entry> {
    let message = enc(text.as_bytes())?;
    let props = enc_str(enc, styles.unwrap_or(""))?;
    let info = mention_info(enc, mentions)?;
    let mut e = Entry::new();
    e.push("message", message)
        .push("mentionInfo", info)
        .push("visibility", 0);
    if !props.is_empty() {
        e.push("textProperties", props);
    }
    e.push("grid", grid).push("clientId", client_id);
    e.group_tail();
    Ok(e)
}

/// A group sticker (`/api/e2ee/pc/group/sticker`): the three encrypted numbers, `clientId,
/// visibility, grid, e2eeExt, ttl`.
pub fn group_sticker(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    id: i64,
    cate_id: i64,
    kind: i64,
    grid: &str,
    client_id: i64,
) -> Result<Entry> {
    let mut e = sticker(enc, id, cate_id, kind, client_id)?;
    e.push("visibility", 0).push("grid", grid);
    e.group_tail();
    Ok(e)
}

/// A group reply (`/api/e2ee/pc/group/quote`). Encrypted in PC's order `[text, qmsg,
/// qmsgAttach, styles, ownerDName, owner global id, mention ids…]`.
pub fn group_quote(
    enc: &mut dyn FnMut(&[u8]) -> Result<String>,
    text: &str,
    styles: Option<&str>,
    q: &QuoteFields,
    mentions: &[GroupMention],
    grid: &str,
    client_id: i64,
) -> Result<Entry> {
    let message = enc_str(enc, text)?;
    let qmsg = enc_str(enc, &q.msg)?;
    let attach = enc_str(enc, &q.attach)?;
    let props = enc_str(enc, styles.unwrap_or(""))?;
    let owner_name = enc_str(enc, &q.owner_name)?;
    let owner = enc_str(enc, &q.owner_global_id)?;
    let info = (!mentions.is_empty())
        .then(|| mention_info(enc, mentions))
        .transpose()?;
    let mut e = Entry::new();
    e.push("grid", grid)
        .push("clientId", client_id)
        .push("message", message)
        .push("qmsgOwner", owner)
        .push("qmsgOwnerDName", owner_name)
        .push("qmsgId", q.msg_id.as_str())
        .push("qmsgCliId", q.cli_msg_id.as_str())
        .push("qmsgType", q.msg_type)
        .push("qmsg", qmsg)
        .push("qmsgTS", q.ts)
        .push("qmsgTs", q.ts)
        .push("visibility", 0);
    if !props.is_empty() {
        e.push("textProperties", props);
    }
    if !attach.is_empty() {
        e.push("qmsgAttach", attach);
    }
    if let Some(info) = info {
        e.push("mentionInfo", info);
    }
    e.push("qmsgTTL", 0);
    e.group_tail();
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::unnecessary_wraps)] // the shape `enc` takes
    fn fake(p: &[u8]) -> Result<String> {
        Ok(format!("E({})", String::from_utf8_lossy(p)))
    }

    #[test]
    fn photo_entry_key_order_and_url_ciphers() {
        let p = PhotoFields {
            photo_id: "11".into(),
            client_id: 5,
            width: 2,
            height: 3,
            raw_url: "https://f/r.jpg?e2esession=K1".into(),
            thumb_url: "https://f/r.jpg?e2esession=K1".into(),
            normal_url: "https://f/r.jpg?e2esession=K1".into(),
            hd_url: "https://f/h.jpg?e2esession=K2".into(),
            ..PhotoFields::default()
        };
        let ext = E2eeExt {
            iid: Some(9),
            sender_iid: Some(4),
            ..E2eeExt::default()
        };
        let tail = Tail::Device {
            ext: &ext,
            to: "42",
            device: 0,
        };
        let e = photo(&mut fake, &p, tail).unwrap();
        let grouped = photo(
            &mut fake,
            &p,
            Tail::Group {
                grid: "9",
                client_id: 5,
            },
        )
        .unwrap();
        assert_eq!(grouped.get("oriUrl"), e.get("normalUrl"));
        assert!(grouped.get("normalUrl").is_none() && grouped.get("toId").is_none());
        assert_eq!(grouped.get("grid"), Some(&Value::from("9")));
        let json = e.to_json();
        let keys: Vec<&str> = e.0.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "photoId",
                "clientId",
                "desc",
                "width",
                "height",
                "rawUrl",
                "thumbUrl",
                "normalUrl",
                "hdUrl",
                "oriUrl",
                "prmE2EE",
                "e2eeExt",
                "ttl",
                "toId",
                "platform"
            ]
        );
        assert!(json.contains(r#""hdUrl":"https://f/h.jpg?e2esession=E(K2)""#));
        assert!(json.contains(r#""desc":"""#));
        assert_eq!(list_params(&[e.clone(), e]).matches("photoId").count(), 2);
    }

    #[test]
    fn group_mentions_replies_and_stickers_encrypt_every_id() {
        let mentions = [GroupMention {
            pos: 0,
            len: 3,
            kind: 0,
            global_id: "g7".into(),
        }];
        let m = group_mention(&mut fake, "@An hi", None, &mentions, "123", 8).unwrap();
        assert_eq!(
            m.get("mentionInfo").and_then(Value::as_str),
            Some(r#"[{"pos":0,"len":3,"type":0,"gUid":"E(g7)"}]"#)
        );
        assert_eq!(m.get("message"), Some(&Value::from("E(@An hi)")));
        let q = QuoteFields {
            msg: "orig".into(),
            owner_global_id: "g1".into(),
            msg_id: "5".into(),
            cli_msg_id: "77".into(),
            ..QuoteFields::default()
        };
        let e = group_quote(&mut fake, "re", None, &q, &[], "123", 8).unwrap();
        assert_eq!(e.get("qmsgOwner"), Some(&Value::from("E(g1)")));
        assert_eq!(e.get("qmsg"), Some(&Value::from("E(orig)")));
        assert!(e.get("toId").is_none() && e.get("mentionInfo").is_none());
        let s = group_sticker(&mut |_: &[u8]| Ok("x".to_owned()), 65, 1, 7, "123", 3).unwrap();
        assert_eq!(s.get("stickerId"), Some(&Value::from("x")));
        assert_eq!(s.get("grid"), Some(&Value::from("123")));
    }

    #[test]
    fn sticker_quote_group_entries() {
        let s = sticker(&mut |p: &[u8]| Ok(format!("{p:?}")), 65, 1, 7, 3).unwrap();
        assert_eq!(
            s.to_json(),
            r#"{"stickerId":"[65, 0, 0, 0]","cateId":"[1, 0, 0, 0]","type":"[7, 0, 0, 0]","clientId":3}"#
        );
        let q = QuoteFields {
            msg: "orig".into(),
            owner_name: "An".into(),
            owner_global_id: "g1".into(),
            msg_id: "0".into(),
            cli_msg_id: "77".into(),
            msg_type: 1,
            ts: 9,
            ..QuoteFields::default()
        };
        let e = quote(&mut fake, "re", None, &q, &E2eeExt::default(), "42", 0).unwrap();
        assert!(e.to_json().starts_with(
            r#"{"toId":"42","message":"E(re)","qmsgOwner":"E(g1)","qmsgId":"1","qmsgOwnerDName":"E(An)""#
        ));
        assert!(e.get("qmsgAttach").is_none() && e.get("textProperties").is_none());
        let g = group_text(&mut fake, "hi", None, "123", 8).unwrap();
        assert_eq!(
            g.to_json(),
            r#"{"message":"E(hi)","visibility":0,"grid":"123","clientId":8,"e2eeExt":"{\"version\":0,\"compat_version\":0}","ttl":0}"#
        );
    }
}
