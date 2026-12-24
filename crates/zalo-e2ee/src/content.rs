//! Which fields of a message are ciphertexts, per message type (`docs/re/e2ee.md` §5.3).
//!
//! A message is encrypted field by field, each field a separate ciphertext (ratchet message
//! for 1-1, sender-key message for groups); empty fields are left empty. Receiving
//! (`extractTextContentFromServer` and the decrypt switch of `decryptMsgFromServer`):
//!
//! | type | ciphertexts, in order |
//! |---|---|
//! | text (`webchat`) | `content` (or `content.title` and `content.params` for formatted text), `quote.msg`, `quote.fromD`, `quote.gOwnerId`, `quote.attach`, `mentions[].gUid`, `reference.data` |
//! | photo (`chat.photo`) | the key in `content.href`, `content.params`, the key in `content.thumb`, `content.title`, `content.description`, `mentions[].gUid`, `reference.data` |
//! | file (`share.file`) | the key in `content.href`, `content.params`, `content.title`, the key in `content.thumb`, `content.description`, `content.type`, `reference.data` |
//! | sticker (`chat.sticker`) | `content.id`, `content.catId`, `content.type` (each a 4-byte little-endian number), `extInfo.params` |
//! | voice (`chat.voice`) | the key in `content.href`, `content.params`, `reference.data` |
//! | video (`chat.video.msg`) | the key in `content.href`, `content.params`, the key in `content.thumb`, `content.title`, `reference.data` |
//!
//! | link (`chat.recommended`, `recommened.link`) | `content.href`, `params`, `title`, `thumb` (its key when it has one), `description`, `type`, `mentions[].gUid`, `reference.data` |
//! | OA card / sticker set (`recommened.vip`, `recommened.stickerset`) | `content.title`, `thumb`, `href`, `description`, `reference.data` |
//! | contact card (`chat.recommended`, other actions) | `content.title`, `thumb`, `description`, `href`, `reference.data` |
//! | GIF (`chat.gif`) | `content.href`, `params`, `title`, `thumb`, `description`, `type`, `reference.data` |
//! | location (`chat.location.new`) | `content.description`, `params`, `title`, `reference.data` |
//! | doodle (`chat.doodle`) | the key in `content.href`, `content.params`, `reference.data` |
//!
//! "The key in" a URL is the value of its `e2esession` parameter ([`crate::media::key_param`]).
//! `gUid` and `gOwnerId` decrypt to *global* user ids, which the server maps to the
//! viewer's ids with `/api/gid/decrypt` ([`DecryptedMessage::global_ids`]).

use serde_json::{Map, Value};

use crate::media;
use crate::{Error, Result};

/// The plaintext of a 4-byte number field (`numberToBuffer`: big-endian bytes, reversed).
#[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)] // JS keeps the low 32 bits
pub fn number_bytes(n: i64) -> [u8; 4] {
    (n as u32).to_le_bytes()
}

/// A number field's value from its plaintext (`bufferToNumber`).
pub fn number_from(bytes: &[u8]) -> Option<i64> {
    let b: [u8; 4] = bytes.try_into().ok()?;
    Some(i64::from(u32::from_le_bytes(b)))
}

/// What decrypting a message left to do.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DecryptedMessage {
    /// Global user ids found (mentions, the quoted message's owner): map them with
    /// `/api/gid/decrypt` and call [`apply_user_ids`].
    pub global_ids: Vec<String>,
    /// What the message shows came in the clear although it arrived the encrypted way (a
    /// plain link to the media, a plain sticker number). Only said for the kinds whose
    /// encrypted fields are known ([`is_checked_kind`]).
    pub clear: bool,
}

zalo_redact::redacted_debug!(
    struct DecryptedMessage {}
);

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Decrypts every encrypted field of `msg` (a message item) in place, with `dec` decrypting
/// one ciphertext. Fails as a whole when one field fails (PC shows the message as failed).
#[allow(clippy::too_many_lines)] // one arm per message type, as in PC
pub fn decrypt_message(
    msg: &mut Value,
    mut dec: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<DecryptedMessage> {
    let mut out = DecryptedMessage::default();
    let msg_type = msg["msgType"].as_str().unwrap_or("webchat").to_owned();
    out.clear = shows_plaintext(msg, &msg_type);
    let field = |v: &mut Value, dec: &mut dyn FnMut(&str) -> Result<Vec<u8>>| -> Result<()> {
        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
            *v = Value::String(text(dec(s)?));
        }
        Ok(())
    };
    let url_key = |v: &mut Value, dec: &mut dyn FnMut(&str) -> Result<Vec<u8>>| -> Result<()> {
        let Some(url) = v.as_str() else {
            return Ok(());
        };
        if let Some(cipher) = media::key_param(url).filter(|c| !c.is_empty()) {
            let key = text(dec(cipher)?);
            *v = Value::String(media::with_key_param(url, &key));
        }
        Ok(())
    };
    let o = msg.as_object_mut().ok_or(Error::Malformed("message"))?;
    match msg_type.as_str() {
        "chat.photo" | "chat.photo.2" => {
            let c = content_obj(o)?;
            url_key(c.entry("href").or_insert(Value::Null), &mut dec)?;
            field(c.entry("params").or_insert(Value::Null), &mut dec)?;
            url_key(c.entry("thumb").or_insert(Value::Null), &mut dec)?;
            if c.get("thumb").and_then(Value::as_str) == Some("null") {
                c.insert("thumb".into(), Value::String(String::new()));
            }
            uri_field(c.entry("title").or_insert(Value::Null), &mut dec)?;
            field(c.entry("description").or_insert(Value::Null), &mut dec)?;
            mentions(o, &mut dec, &mut out)?;
        }
        "share.file" => {
            let c = content_obj(o)?;
            url_key(c.entry("href").or_insert(Value::Null), &mut dec)?;
            field(c.entry("params").or_insert(Value::Null), &mut dec)?;
            uri_field(c.entry("title").or_insert(Value::Null), &mut dec)?;
            url_key(c.entry("thumb").or_insert(Value::Null), &mut dec)?;
            field(c.entry("description").or_insert(Value::Null), &mut dec)?;
            field(c.entry("type").or_insert(Value::Null), &mut dec)?;
        }
        "chat.sticker" => {
            let c = content_obj(o)?;
            for k in ["id", "catId", "type"] {
                if let Some(s) = c.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    let n = number_from(&dec(s)?).ok_or(Error::Malformed("sticker number"))?;
                    c.insert(k.into(), Value::from(n));
                }
            }
            let ext = c.get("extInfo").and_then(Value::as_str).map(str::to_owned);
            if let Some(ext) = ext
                && let Ok(mut v) = serde_json::from_str::<Value>(&ext)
            {
                field(v.get_mut("params").unwrap_or(&mut Value::Null), &mut dec)?;
                c.insert("extInfo".into(), Value::String(v.to_string()));
            }
        }
        "chat.voice" => {
            let c = content_obj(o)?;
            url_key(c.entry("href").or_insert(Value::Null), &mut dec)?;
            field(c.entry("params").or_insert(Value::Null), &mut dec)?;
        }
        "chat.video.msg" => {
            let c = content_obj(o)?;
            url_key(c.entry("href").or_insert(Value::Null), &mut dec)?;
            field(c.entry("params").or_insert(Value::Null), &mut dec)?;
            url_key(c.entry("thumb").or_insert(Value::Null), &mut dec)?;
            field(c.entry("title").or_insert(Value::Null), &mut dec)?;
        }
        "chat.gif" => {
            let c = content_obj(o)?;
            for k in ["href", "params", "title", "thumb", "description", "type"] {
                uri_field(c.entry(k).or_insert(Value::Null), &mut dec)?;
            }
        }
        "chat.recommended" | "chat.link" => {
            let c = content_obj(o)?;
            let action = c.get("action").and_then(Value::as_str).unwrap_or("");
            if action == "recommened.link" || msg_type == "chat.link" {
                for k in ["href", "params", "title"] {
                    uri_field(c.entry(k).or_insert(Value::Null), &mut dec)?;
                }
                let thumb = c.entry("thumb").or_insert(Value::Null);
                if thumb
                    .as_str()
                    .is_some_and(|u| media::key_param(u).is_some())
                {
                    url_key(thumb, &mut dec)?;
                } else {
                    uri_field(thumb, &mut dec)?;
                }
                for k in ["description", "type"] {
                    uri_field(c.entry(k).or_insert(Value::Null), &mut dec)?;
                }
                mentions(o, &mut dec, &mut out)?;
            } else if matches!(
                action,
                "recommened.user" | "recommend.user" | "recommened.vip" | "recommened.stickerset"
            ) {
                // Other actions (call logs among them) are the server's own, not ciphertext.
                let keys = if matches!(action, "recommened.vip" | "recommened.stickerset") {
                    ["title", "thumb", "href", "description"]
                } else {
                    ["title", "thumb", "description", "href"]
                };
                for k in keys {
                    field(c.entry(k).or_insert(Value::Null), &mut dec)?;
                }
            }
        }
        "chat.location.new" => {
            let c = content_obj(o)?;
            for k in ["description", "params", "title"] {
                field(c.entry(k).or_insert(Value::Null), &mut dec)?;
            }
        }
        "chat.doodle" => {
            let c = content_obj(o)?;
            url_key(c.entry("href").or_insert(Value::Null), &mut dec)?;
            field(c.entry("params").or_insert(Value::Null), &mut dec)?;
        }
        _ => {
            // Text, plain or formatted.
            match o.get_mut("content") {
                Some(Value::Object(c)) => {
                    field(c.entry("title").or_insert(Value::Null), &mut dec)?;
                    field(c.entry("params").or_insert(Value::Null), &mut dec)?;
                }
                Some(v) => field(v, &mut dec)?,
                None => {}
            }
            if let Some(Value::Object(q)) = o.get_mut("quote") {
                match q.get_mut("msg") {
                    Some(Value::Object(m)) => {
                        let title = m.get("title").and_then(Value::as_str).unwrap_or("");
                        let plain = if title.is_empty() {
                            String::new()
                        } else {
                            text(dec(title)?)
                        };
                        q.insert("msg".into(), Value::String(plain));
                    }
                    Some(v) => field(v, &mut dec)?,
                    None => {}
                }
                field(q.entry("fromD").or_insert(Value::Null), &mut dec)?;
                if let Some(g) = q
                    .get("gOwnerId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    let g = text(dec(g)?);
                    out.global_ids.push(g.clone());
                    q.insert("gOwnerId".into(), Value::String(g));
                }
                field(q.entry("attach").or_insert(Value::Null), &mut dec)?;
            }
            mentions(o, &mut dec, &mut out)?;
        }
    }
    // The entries made above for fields the message does not have.
    if let Some(Value::Object(c)) = o.get_mut("content") {
        c.retain(|_, v| !v.is_null());
    }
    if let Some(Value::Object(r)) = o.get_mut("reference") {
        field(r.entry("data").or_insert(Value::Null), &mut dec)?;
    }
    Ok(out)
}

/// Whether the fields of `msg_type` that must be ciphertexts are known from Zalo PC
/// (`docs/re/e2ee.md` §5.5). For other kinds (recalls) nothing is claimed either way.
pub fn is_checked_kind(msg_type: &str) -> bool {
    matches!(
        msg_type,
        "webchat"
            | "chat.photo"
            | "chat.photo.2"
            | "share.file"
            | "chat.voice"
            | "chat.video.msg"
            | "chat.sticker"
            | "chat.gif"
            | "chat.recommended"
            | "chat.location.new"
            | "chat.doodle"
    )
}

/// Whether the part of `msg` the user sees is there and is not a ciphertext (before
/// decryption): the media's URL has no key, or the sticker's number is a number. A text that
/// is not a ciphertext does not decrypt, so it is never shown.
fn shows_plaintext(msg: &Value, msg_type: &str) -> bool {
    let c = &msg["content"];
    match msg_type {
        "chat.photo" | "chat.photo.2" | "share.file" | "chat.voice" | "chat.video.msg"
        | "chat.doodle" => c["href"]
            .as_str()
            .is_some_and(|url| !url.is_empty() && media::key_param(url).is_none_or(str::is_empty)),
        "chat.sticker" => c["id"].as_i64().is_some_and(|id| id != 0),
        _ => false,
    }
}

fn content_obj(o: &mut Map<String, Value>) -> Result<&mut Map<String, Value>> {
    o.get_mut("content")
        .and_then(Value::as_object_mut)
        .ok_or(Error::Malformed("content"))
}

fn uri_field(v: &mut Value, dec: &mut dyn FnMut(&str) -> Result<Vec<u8>>) -> Result<()> {
    if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
        // PC `decodeURIComponent`s these before decrypting; base64 survives either way.
        let s = s
            .replace("%2B", "+")
            .replace("%2F", "/")
            .replace("%3D", "=");
        *v = Value::String(text(dec(&s)?));
    }
    Ok(())
}

fn mentions(
    o: &mut Map<String, Value>,
    dec: &mut dyn FnMut(&str) -> Result<Vec<u8>>,
    out: &mut DecryptedMessage,
) -> Result<()> {
    if let Some(Value::Array(ms)) = o.get_mut("mentions") {
        for m in ms {
            if let Some(g) = m
                .get("gUid")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let g = text(dec(g)?);
                out.global_ids.push(g.clone());
                m["gUid"] = Value::String(g);
            }
        }
    }
    Ok(())
}

/// Replaces decrypted global ids by the viewer's user ids (`_handleDenoiseGlobalUid`):
/// `mentions[].gUid` becomes `uid`, `quote.gOwnerId` becomes `quote.ownerId`. `ids` maps a
/// global id to a user id; unknown ones are left as they are.
pub fn apply_user_ids<S: std::hash::BuildHasher>(
    msg: &mut Value,
    ids: &std::collections::HashMap<String, String, S>,
) {
    if let Some(Value::Array(ms)) = msg.get_mut("mentions") {
        for m in ms {
            if let Some(uid) = m
                .get("gUid")
                .and_then(Value::as_str)
                .and_then(|g| ids.get(g))
            {
                let uid = uid.clone();
                if let Some(o) = m.as_object_mut() {
                    o.remove("gUid");
                    o.insert("uid".into(), Value::String(uid));
                }
            }
        }
    }
    if let Some(Value::Object(q)) = msg.get_mut("quote")
        && let Some(uid) = q
            .get("gOwnerId")
            .and_then(Value::as_str)
            .and_then(|g| ids.get(g))
    {
        let uid = uid.clone();
        q.remove("gOwnerId");
        q.insert("ownerId".into(), Value::String(uid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// "Encryption" for the shape tests: `X:<plain>`.
    fn dec(s: &str) -> Result<Vec<u8>> {
        s.strip_prefix("X:")
            .map(|p| p.as_bytes().to_vec())
            .ok_or(Error::BadMac)
    }

    #[test]
    fn photo_fields() {
        let mut m = json!({"msgType": "chat.photo", "content": {
            "href": "https://f/a.jpg?e2esession=X:KEY", "params": "X:{\"width\":1}",
            "thumb": "https://f/t.jpg?e2esession=X:TK", "title": "", "description": "X:d"},
            "mentions": [{"gUid": "X:g1", "pos": 0, "len": 2, "type": 0}]});
        let out = decrypt_message(&mut m, dec).unwrap();
        assert_eq!(m["content"]["href"], "https://f/a.jpg?e2esession=KEY");
        assert_eq!(m["content"]["thumb"], "https://f/t.jpg?e2esession=TK");
        assert_eq!(m["content"]["params"], "{\"width\":1}");
        assert_eq!(m["content"]["title"], "");
        assert_eq!(out.global_ids, vec!["g1"]);
        let ids: std::collections::HashMap<String, String> =
            [("g1".to_owned(), "77".to_owned())].into_iter().collect();
        apply_user_ids(&mut m, &ids);
        assert_eq!(m["mentions"][0]["uid"], "77");
    }

    #[test]
    fn only_a_known_kind_shown_in_the_clear_is_called_clear() {
        let clear = |mut m: Value| decrypt_message(&mut m, dec).unwrap().clear;
        assert!(!clear(json!({"content": "X:hi"})));
        assert!(!clear(json!({"content": ""})));
        assert!(!clear(
            json!({"content": {"title": "X:t", "params": "X:p"}})
        ));
        assert!(clear(
            json!({"msgType": "chat.photo", "content": {"href": "https://f/a.jpg"}})
        ));
        assert!(!clear(
            json!({"msgType": "chat.photo", "content": {"href": "https://f/a.jpg?e2esession=X:K"}})
        ));
        // Nothing shown, nothing claimed.
        assert!(!clear(
            json!({"msgType": "share.file", "content": {"href": ""}})
        ));
        assert!(clear(
            json!({"msgType": "chat.sticker", "content": {"id": 5, "catId": 6}})
        ));
        // A field that is not a ciphertext does not decrypt: the message is never shown.
        for kind in ["chat.gif", "chat.recommended", "chat.location.new"] {
            assert!(is_checked_kind(kind));
            let mut m = json!({"msgType": kind,
                "content": {"title": "plain", "action": "recommened.user"}});
            assert!(decrypt_message(&mut m, dec).is_err());
        }
        // Which fields of a recall are ciphertexts is not known.
        for kind in ["chat.undo"] {
            assert!(!is_checked_kind(kind));
            assert!(!clear(
                json!({"msgType": kind, "content": {"href": "https://f/a", "title": "X:t"}})
            ));
        }
    }

    #[test]
    fn links_cards_gifs_and_places() {
        let read = |mut m: Value| {
            decrypt_message(&mut m, dec).unwrap();
            m["content"].clone()
        };
        let link = read(
            json!({"msgType": "chat.recommended", "content": {"action": "recommened.link",
            "href": "X:https://a", "params": "X:{}", "title": "X:T", "thumb": "X:https://t",
            "description": ""}}),
        );
        assert_eq!(
            link,
            json!({"action": "recommened.link", "href": "https://a", "params": "{}", "title": "T",
                   "thumb": "https://t", "description": ""})
        );
        let card = read(
            json!({"msgType": "chat.recommended", "content": {"action": "recommened.user",
            "title": "X:An", "thumb": "X:https://av", "description": "X:{}", "href": "X:https://z"}}),
        );
        assert_eq!(card["title"], "An");
        assert_eq!(card["href"], "https://z");
        let gif = read(
            json!({"msgType": "chat.gif", "content": {"href": "X:https://g",
            "thumb": "X:https://s", "params": "X:{}"}}),
        );
        assert_eq!(gif["href"], "https://g");
        let place = read(json!({"msgType": "chat.location.new", "content": {
            "description": "X:d", "title": "X:t", "params": "X:{}"}}));
        assert_eq!(
            (place["title"].as_str(), place["description"].as_str()),
            (Some("t"), Some("d"))
        );
    }

    #[test]
    fn a_call_log_is_left_as_it_is() {
        let mut m = json!({"msgType": "chat.recommended",
            "content": {"action": "recommened.misscall", "params": "{\"calltype\":1}"}});
        let before = m.clone();
        decrypt_message(&mut m, dec).unwrap();
        assert_eq!(m, before);
    }

    #[test]
    fn sticker_and_quote_fields() {
        let n = |v: i64| format!("X:{}", String::from_utf8(number_bytes(v).to_vec()).unwrap());
        let mut s = json!({"msgType": "chat.sticker", "content": {"id": n(65), "catId": n(66), "type": n(7)}});
        decrypt_message(&mut s, dec).unwrap();
        assert_eq!(s["content"], json!({"id": 65, "catId": 66, "type": 7}));

        let mut t = json!({"msgType": "webchat", "content": "X:reply",
            "quote": {"msg": "X:orig", "fromD": "X:Name", "gOwnerId": "X:g9", "attach": "", "ownerId": "0"}});
        let out = decrypt_message(&mut t, dec).unwrap();
        assert_eq!(
            (t["content"].as_str(), t["quote"]["msg"].as_str()),
            (Some("reply"), Some("orig"))
        );
        assert_eq!(out.global_ids, vec!["g9"]);
        let mut bad = json!({"msgType": "webchat", "content": "nope"});
        assert_eq!(decrypt_message(&mut bad, dec).unwrap_err(), Error::BadMac);
    }
}
