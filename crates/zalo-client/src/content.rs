//! Typed content of a message in the [`GroupMsg`] shape, the one shape that history
//! (`getrecentv2`), realtime (cmd 501/521) and synced messages ([`crate::sync2::to_group_msg`])
//! share. The mapping from wire `msgType` and `content` keys is in docs/re/message-types.md.
//!
//! Parsing never fails: a type this module does not know becomes [`Content::Unsupported`], and
//! missing keys become empty fields.

mod types;
pub use types::*;
mod group_event;
pub use group_event::*;

use serde_json::{Map, Value};

use crate::api::GroupMsg;

pub mod action;
mod template;
pub use action::{CardAction, QuickReply};
pub use template::{Template, TemplateButton, TemplateItem, TemplateKind};

// ---- JSON helpers ------------------------------------------------------------------------------

/// `v[key]` as a string; numbers are formatted.
fn s(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// The first non-empty of `keys`.
fn first(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| s(v, k))
        .find(|x| !x.is_empty())
        .unwrap_or_default()
}

/// `a`, or `b` when `a` is empty.
fn or(a: String, b: String) -> String {
    if a.is_empty() { b } else { a }
}

/// `v[key]` as a number; numeric strings and floats (truncated) too.
#[expect(
    clippy::cast_sign_loss,
    reason = "negative floats are filtered out first"
)]
fn n(v: &Value, key: &str) -> Option<u64> {
    match v.get(key)? {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(u64::from(*b)),
        _ => None,
    }
}

fn n_any(v: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| n(v, k).filter(|x| *x != 0))
}

fn u32_any(v: &Value, keys: &[&str]) -> u32 {
    n_any(v, keys).map_or(0, |x| u32::try_from(x).unwrap_or(u32::MAX))
}

/// A value that may be a JSON object or a string holding one.
fn object(v: Option<&Value>) -> Value {
    match v {
        Some(o @ Value::Object(_)) => o.clone(),
        Some(Value::String(s)) if s.trim_start().starts_with('{') => {
            serde_json::from_str::<Value>(s).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

thread_local! {
    static LANGUAGE: std::cell::Cell<&'static str> = const { std::cell::Cell::new("en") };
}

/// Runs `f` with the server's sentences, and the words the parser adds to them, taken in
/// `code` (`vi`, else English) on this thread.
pub fn with_language<R>(code: &str, f: impl FnOnce() -> R) -> R {
    let code = if code == "vi" { "vi" } else { "en" };
    let before = LANGUAGE.replace(code);
    let out = f();
    LANGUAGE.set(before);
    out
}

/// The language of [`with_language`] first, then the other one Zalo sends.
fn languages() -> [&'static str; 2] {
    match LANGUAGE.get() {
        "vi" => ["vi", "en"],
        _ => ["en", "vi"],
    }
}

/// `english` or `vietnamese`, as [`with_language`] says.
fn word(english: &'static str, vietnamese: &'static str) -> &'static str {
    match LANGUAGE.get() {
        "vi" => vietnamese,
        _ => english,
    }
}

/// A localised `{vi, en, ...}` object: the language of [`with_language`] (English without one),
/// else the other, else any.
fn localised(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(o) => languages()
            .iter()
            .filter_map(|k| o.get(*k).and_then(Value::as_str))
            .chain(o.values().filter_map(Value::as_str))
            .find(|s| !s.is_empty())
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

/// Photos on Zalo's CDN are stored as JPEG XL (`/jxl/<..>.jxl`), which `image` (and most
/// decoders) cannot read. The CDN serves the same picture as JPEG under `/jpg/<..>.jpg`
/// (checked live, docs/re/message-types.md §3); other URLs are returned unchanged.
pub fn displayable_url(url: &str) -> String {
    let (path, query) = url.split_once('?').map_or((url, ""), |(p, q)| (p, q));
    let Some(stem) = path.strip_suffix(".jxl") else {
        return url.to_owned();
    };
    let mut out = stem.replacen("/jxl/", "/jpg/", 1);
    out.push_str(".jpg");
    // The PC client asks for JPEG XL with `?jxlstatus=1`; it goes with the conversion.
    let query: Vec<&str> = query
        .split('&')
        .filter(|kv| !kv.is_empty() && !kv.starts_with("jxlstatus="))
        .collect();
    if !query.is_empty() {
        out.push('?');
        out.push_str(&query.join("&"));
    }
    out
}

/// A non-empty URL made displayable.
fn pic(url: String) -> String {
    if url.is_empty() {
        url
    } else {
        displayable_url(&url)
    }
}

/// The UTF-16 offset of each character of a text, built once: a message chooses how many
/// spans it carries, so the text is not walked again for each.
struct Units(Vec<usize>);

impl Units {
    fn of(text: &str) -> Self {
        let mut unit = 0;
        Self(
            text.chars()
                .map(|c| {
                    let at = unit;
                    unit += c.len_utf16();
                    at
                })
                .collect(),
        )
    }

    /// `pos` UTF-16 units into the text, in chars.
    fn chars(&self, pos: usize) -> usize {
        self.0.partition_point(|u| *u < pos)
    }

    /// A UTF-16 `[pos, pos + len)` range as a char range, clamped to the text.
    fn range(&self, pos: u64, len: u64) -> Option<(usize, usize)> {
        let (pos, len) = (usize::try_from(pos).ok()?, usize::try_from(len).ok()?);
        let start = self.chars(pos);
        let end = self.chars(pos.saturating_add(len));
        (end > start).then_some((start, end - start))
    }
}

// ---- text --------------------------------------------------------------------------------------

/// Mentions: `[{uid, pos, len, type}]` (`type` 1 / uid `-1` is @All), as an array or a JSON
/// string of one.
fn mention_spans(units: &Units, mentions: Option<&Value>) -> Vec<Span> {
    let list = match mentions {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => serde_json::from_str::<Vec<Value>>(s).unwrap_or_default(),
        _ => Vec::new(),
    };
    list.iter()
        .filter_map(|m| {
            let (start, len) = units.range(n(m, "pos")?, n(m, "len")?)?;
            let uid = s(m, "uid");
            let all = uid == "-1" || n(m, "type") == Some(1);
            Some(Span {
                start,
                len,
                style: SpanStyle::Mention((!all && !uid.is_empty()).then_some(uid)),
            })
        })
        .collect()
}

/// Styles: `{styles: [{start, len, st}]}` where `st` is a comma list of `b`, `i`, `u`, `s`,
/// `c_<rrggbb>`, `f_<size>` (lists and indents are ignored).
fn style_spans(units: &Units, props: &Value) -> Vec<Span> {
    let Some(styles) = props.get("styles").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for st in styles {
        let Some((start, len)) =
            units.range(n(st, "start").unwrap_or(0), n(st, "len").unwrap_or(0))
        else {
            continue;
        };
        for code in s(st, "st").split(',').map(str::trim) {
            let style = match code {
                "b" => SpanStyle::Bold,
                "i" => SpanStyle::Italic,
                "u" => SpanStyle::Underline,
                "s" => SpanStyle::Strike,
                c => {
                    if let Some(hex) = c.strip_prefix("c_")
                        && let Ok(rgb) = u32::from_str_radix(hex, 16)
                    {
                        SpanStyle::Color(rgb)
                    } else if let Some(size) = c.strip_prefix("f_")
                        && let Ok(size) = size.parse()
                    {
                        SpanStyle::Size(size)
                    } else {
                        continue;
                    }
                }
            };
            out.push(Span { start, len, style });
        }
    }
    out
}

/// The text properties: top-level `textProperties` (web), or in `propertyExt` / `content.params`
/// (formatted text the phone synced).
fn text_properties(m: &GroupMsg) -> Value {
    let top = object(m.extra.get("textProperties"));
    if !top.is_null() {
        return top;
    }
    let ext = m.property_ext.as_ref().map_or(Value::Null, |p| {
        let o = object(p.get("textProperties"));
        if o.is_null() { object(p.get("ext")) } else { o }
    });
    if ext.get("styles").is_some() {
        return ext;
    }
    object(m.content.get("params"))
}

fn text(m: &GroupMsg, text: String) -> Content {
    let units = Units::of(&text);
    let mut spans = style_spans(&units, &text_properties(m));
    let mentions = m.extra.get("mentions").filter(|v| !v.is_null());
    spans.extend(mention_spans(&units, mentions));
    Content::Text { text, spans }
}

// ---- quote -------------------------------------------------------------------------------------

/// `quote: {ownerId, globalMsgId, cliMsgId, msg, attach (JSON string), ts, cliMsgType}`.
fn quote(m: &GroupMsg) -> Option<Quote> {
    let q = object(m.extra.get("quote"));
    if q.is_null() {
        return None;
    }
    let attach = object(q.get("attach"));
    let mut thumb = pic(first(&attach, &["thumbUrl", "thumb", "hdUrl", "normalUrl"]));
    let mut text = s(&q, "msg");
    if text.is_empty() {
        text = s(&attach, "title");
    }
    // A quoted sticker (`cliMsgType` 36, attach `{id, catId}`): PC shows its picture and the tag
    // "[Sticker]" (`msgTypeTag = STR_STICKER`, `_setStickerThumbUrlState`).
    let sticker_id = n(&attach, "id").or_else(|| n(&attach, "stickerId"));
    if thumb.is_empty()
        && let Some(id) = sticker_id.filter(|&id| {
            id != 0 && (n(&q, "cliMsgType") == Some(36) || n(&attach, "catId").is_some())
        })
    {
        thumb = sticker_url(id);
        if text.is_empty() {
            "[Sticker]".clone_into(&mut text);
        }
    }
    if text.is_empty() {
        let placeholder = if thumb.is_empty() {
            "[Attachment]"
        } else {
            "[Photo]"
        };
        placeholder.clone_into(&mut text);
    }
    // A reply to a selected part shows that part.
    if let Some(part) = partial_quote(&q, &attach, &text) {
        text = part;
    }
    let msg_id = s(&q, "globalMsgId");
    Some(Quote {
        owner: s(&q, "ownerId"),
        msg_id: if msg_id == "0" { String::new() } else { msg_id },
        text,
        thumb,
    })
}

/// The selected part of `text` named by `quote.partialQuote` or `quote.attach.partialQuote`
/// (`{pos, len}` in UTF-16 units, as an object or a JSON string; the numbers may be strings).
fn partial_quote(q: &Value, attach: &Value, text: &str) -> Option<String> {
    let range = [q, attach]
        .into_iter()
        .map(|v| object(v.get("partialQuote")))
        .find(|v| !v.is_null())?;
    let pos = usize::try_from(n(&range, "pos")?).ok()?;
    let len = usize::try_from(n(&range, "len")?).ok()?;
    let units: Vec<u16> = text.encode_utf16().skip(pos).take(len).collect();
    (!units.is_empty()).then(|| String::from_utf16_lossy(&units))
}

// ---- attachments ---------------------------------------------------------------------------------

/// The caption of a photo or video: its `title`, else what follows the tag in the phone's
/// one-line rendering (`label`, "[Photo] caption").
fn caption(c: &Value) -> String {
    let title = s(c, "title");
    if !title.is_empty() {
        return title;
    }
    let label = s(c, "label");
    ["[Photo]", "[Video]", "[Ảnh]", "[Hình ảnh]"]
        .iter()
        .find_map(|tag| label.strip_prefix(tag))
        .map(|rest| rest.trim().to_owned())
        .unwrap_or_default()
}

fn photo(c: &Value, p: &Value) -> Media {
    let url = pic(first(c, &["href", "oriUrl", "normalUrl", "hdUrl"]));
    let hd = pic(or(first(p, &["hd"]), first(c, &["hdUrl"])));
    let grouped = n_any(p, &["is_group_layout", "isGroupLayout"]).is_some();
    let album_id = first(p, &["group_layout_id", "groupLayoutId"]);
    let album = (grouped && !album_id.is_empty() && album_id != "0").then(|| AlbumPos {
        id: album_id,
        index: u32_any(p, &["id_in_group", "idInGroup"]),
        total: u32_any(p, &["total_item_in_group", "totalItemInGroup"]),
    });
    Media {
        thumb: pic(first(c, &["thumb", "thumbUrl"])),
        hd: if hd == url { String::new() } else { hd },
        url,
        width: u32_any(p, &["width"]),
        height: u32_any(p, &["height"]),
        size: n_any(p, &["fileSize", "hdSize"]).unwrap_or(0),
        caption: caption(c),
        album,
        ..Media::default()
    }
}

fn video(c: &Value, p: &Value) -> Media {
    // A video shot in portrait is stored landscape with a 90/270 rotation.
    let rotated = matches!(n(p, "video_rotation"), Some(90 | 270));
    let (w, h) = (
        u32_any(p, &["video_width", "width", "video_original_width"]),
        u32_any(p, &["video_height", "height", "video_original_height"]),
    );
    let (width, height) = if rotated { (h, w) } else { (w, h) };
    Media {
        url: first(c, &["href", "videoUrl"]),
        thumb: pic(first(c, &["thumb", "thumbUrl"])),
        width,
        height,
        duration_ms: u32_any(p, &["duration", "duration_raw"]),
        size: n_any(p, &["fileSize", "video_file_size"]).unwrap_or(0),
        caption: caption(c),
        ..Media::default()
    }
}

fn gif(c: &Value, p: &Value) -> Media {
    Media {
        url: first(c, &["href"]),
        thumb: pic(first(c, &["thumb"])),
        width: u32_any(p, &["width"]),
        height: u32_any(p, &["height"]),
        size: n_any(p, &["fileSize"]).unwrap_or(0),
        ..Media::default()
    }
}

fn voice(c: &Value, p: &Value) -> Media {
    Media {
        url: first(c, &["href", "m4aUrl", "voiceUrl"]),
        duration_ms: u32_any(p, &["duration"]),
        size: n_any(p, &["fileSize"]).unwrap_or(0),
        ..Media::default()
    }
}

fn file(c: &Value, p: &Value) -> FileInfo {
    let name = first(c, &["title", "fileName"]);
    let mut ext = first(p, &["fileExt"]);
    if ext.is_empty() {
        ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_owned())
            .unwrap_or_default();
    }
    FileInfo {
        name,
        size: n_any(p, &["fileSize", "totalSize"]).unwrap_or(0),
        ext: ext.to_ascii_lowercase(),
        url: first(c, &["href", "fileUrl"]),
        thumb: pic(first(c, &["thumb"])),
        folder: n(p, "fType") == Some(2),
    }
}

/// The sticker picture: the URL the message carries, else Zalo's sticker service by id
/// (the PC client's `stickerUrl` config, `https://api.<domain>/api/emoticon/sticker/webpc`,
/// which answers a PNG without cookies; checked live). Animated stickers show a still frame.
pub fn sticker_url(id: u64) -> String {
    format!("https://api.zaloapp.com/api/emoticon/sticker/webpc?eid={id}&size=130")
}

fn sticker(c: &Value) -> StickerRef {
    let id = n(c, "id").or_else(|| n(c, "stickerId")).unwrap_or(0);
    let cat_id = n(c, "catId").or_else(|| n(c, "cateId")).unwrap_or(0);
    let mut url = first(c, &["stickerWebpUrl", "stickerUrl", "href", "thumb"]);
    if url.is_empty() && id != 0 {
        url = sticker_url(id);
    }
    StickerRef { id, cat_id, url }
}

fn host(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .map(|h| h.trim_start_matches("www.").to_owned())
        .unwrap_or_default()
}

fn link(c: &Value, p: &Value) -> Link {
    let url = or(first(c, &["href"]), first(p, &["href", "redirect_url"]));
    // The card's third line is `params.src` (PC's link card shows `params.mediaTitle` as the
    // title, `params.src` as the site and the content's `desc`; PC@5073053).
    let mut site = first(p, &["src", "brand_name"]);
    if site.is_empty() {
        site = host(&url);
    }
    // `params.mediaTitle` is the site's own title (what the sender's `parselink` returned). The
    // content's `title` is the text the sender typed, the link itself when nothing else; it only
    // titles a card without a media title. Music links add an `artist`.
    let media = first(p, &["mediaTitle"]);
    let title = first(c, &["title"]);
    let description = first(c, &["description"]);
    // With a media title the card has its own, and the typed text stands above it.
    let text = if media.is_empty() {
        String::new()
    } else {
        title.clone()
    };
    let (title, description) = if !media.is_empty() {
        (media, or(description, first(p, &["artist"])))
    } else if title.is_empty() {
        (or(site.clone(), url.clone()), description)
    } else {
        (title, description)
    };
    Link {
        title,
        description,
        thumb: pic(first(c, &["thumb"])),
        site,
        url,
        sticker_pack: 0,
        text,
    }
}

/// `recommened.user` / `.vip`: `params` is the user id itself (or an object with one),
/// `description` a JSON `{phone, qrCodeUrl}` (or plain text).
fn contact(c: &Value, p: &Value) -> Contact {
    let uid = match c.get("params") {
        Some(Value::String(s)) if !s.trim_start().starts_with('{') => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => first(p, &["contactUid", "uid", "userId"]),
    };
    let description = s(c, "description");
    let desc = object(c.get("description"));
    let detail = if desc.is_null() {
        description
    } else {
        first(&desc, &["phone", "oaShortLink"])
    };
    Contact {
        uid,
        name: first(c, &["title"]),
        avatar: pic(first(c, &["thumb"])),
        detail: or(first(p, &["phone"]), detail),
    }
}

/// Longest place name and address kept, in characters.
const MAX_PLACE_NAME: usize = 120;
const MAX_ADDRESS: usize = 300;

/// A line of somebody else's text: no control or direction characters, at most `max` long.
fn one_line(text: &str, max: usize) -> String {
    let kept: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect();
    kept.trim().to_owned()
}

/// `text` when it is a number within `limit` of zero.
fn coordinate(text: &str, limit: f64) -> Option<String> {
    let text = text.trim();
    (text.len() <= 32
        && text
            .parse::<f64>()
            .is_ok_and(|v| (-limit..=limit).contains(&v)))
    .then(|| text.to_owned())
}

/// `content.params` (or `content`) `{latitude, longitude}` / `{lat, long}`, `content.title` and
/// `content.description`. `content.href` (a map link) is never used: zalor builds its own from
/// the numbers.
fn location(c: &Value, p: &Value) -> Location {
    let pick = |keys: &[&str]| {
        let v = first(p, keys);
        if v.is_empty() { first(c, keys) } else { v }
    };
    let (lat, lng) = coordinate(&pick(&["latitude", "lat"]), 90.0)
        .zip(coordinate(&pick(&["longitude", "long", "lng"]), 180.0))
        .unwrap_or_default();
    let label = one_line(&s(c, "title"), MAX_PLACE_NAME);
    let mut address = one_line(&s(c, "description"), MAX_ADDRESS);
    if address == label {
        address.clear();
    }
    Location {
        lat,
        lng,
        label,
        address,
        thumb: s(c, "thumb"),
        ..Location::default()
    }
}

/// `chat.msg.update`: a change to an earlier message, never a row of its own (Android,
/// docs/re/android-endpoints.md). Only `live.location.end` is followed.
fn msg_update(c: &Value, p: &Value) -> Content {
    let ends = if s(c, "action") == "live.location.end" {
        s(p, "globalMsgId")
    } else {
        String::new()
    };
    let at = location(c, p);
    Content::Location(Location {
        lat: at.lat,
        lng: at.lng,
        live: true,
        update_of: Some(ends),
        ..Location::default()
    })
}

/// The title of a live video that has none of its own.
pub const LIVE_VIDEO_LABEL: &str = "Live video";

/// `chat.video.live.msg`: a link to the stream's playback (or, while it runs, live) address.
fn live_video(c: &Value, p: &Value) -> Option<Content> {
    let pick = |key: &str| or(first(p, &[key]), s(c, key));
    let url = or(pick("streamUrlPlayback"), pick("streamUrlLive"));
    // The address is opened in a browser: only web ones.
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    Some(Content::Link(Link {
        url,
        title: or(s(c, "title"), LIVE_VIDEO_LABEL.to_owned()),
        thumb: s(c, "thumb"),
        ..Link::default()
    }))
}

fn call_log(p: &Value, action: &str) -> CallLog {
    CallLog {
        // `calltype` 1 is video (`recommened.calltime` / `.misscall` params).
        video: n(p, "calltype") == Some(1),
        missed: action.ends_with("misscall"),
        group: action.ends_with("groupcall"),
        duration_s: u32_any(p, &["duration"]),
    }
}

fn unsupported(kind: &str) -> Content {
    Content::Unsupported {
        msg_type: kind.to_owned(),
    }
}

fn parse_content(m: &GroupMsg, names: Names<'_>) -> Content {
    let kind = m.msg_type.as_str();
    if m.extra.get("recalled").and_then(Value::as_bool) == Some(true) || kind == "chat.undo" {
        return Content::Recalled;
    }
    if kind == "chat.delete" {
        // A message removed by an admin: the phone keeps a line saying so.
        let params = object(m.content.get("params"));
        let custom = object(params.get("custom_message"));
        // "%1$s removed this message": the highlights name who.
        let line = template::substitute(
            &localised(custom.get("msg").unwrap_or(&Value::Null)),
            custom.get("highLightsV2"),
            &|uid| known_name(names, uid),
        );
        return if line.is_empty() {
            Content::Recalled
        } else {
            Content::Notice(line)
        };
    }
    if kind == "chat.list.action" && !m.content.is_string() {
        return template::oa_list(&m.content).map_or_else(|| unsupported(kind), Content::Template);
    }
    match &m.content {
        Value::String(body) => match kind {
            // Plain text, whatever the type says (some types carry a caption only).
            "" | "webchat" | "chat.text" => text(m, body.clone()),
            _ if body.trim_start().starts_with('{') => {
                let parsed = object(Some(&m.content));
                if parsed.is_null() {
                    return text(m, body.clone());
                }
                let mut inner = m.clone();
                inner.content = parsed;
                parse_content(&inner, names)
            }
            "chat.todo" => Content::Todo(body.clone()),
            "chat.system" => Content::Notice(body.clone()),
            _ if body.is_empty() => unsupported(kind),
            _ => text(m, body.clone()),
        },
        Value::Number(x) => text(m, x.to_string()),
        Value::Object(_) => parse_object(m, kind, &m.content, names),
        _ => parse_object(m, kind, &Value::Object(Map::new()), names),
    }
}

/// A message whose `content` is an object (attachments, cards, system lines).
fn parse_object(m: &GroupMsg, kind: &str, content: &Value, names: Names<'_>) -> Content {
    let params = object(content.get("params"));
    match kind {
        // A system line in a text message (`msginfo.actionlist`, MSG_INFO_CHAT).
        "webchat" | "chat.text" if s(content, "action") == "msginfo.actionlist" => {
            Content::Notice(notice_text(m, content, &params, names))
        }
        "webchat" | "chat.text" => text(m, first(content, &["title", "msg", "description"])),
        "chat.photo" | "chat.doodle" => Content::Photo(photo(content, &params)),
        "chat.video.msg" | "chat.video" => Content::Video(video(content, &params)),
        "chat.gif" => Content::Gif(gif(content, &params)),
        "chat.voice" => Content::Voice(voice(content, &params)),
        "share.file" | "chat.file" => Content::File(file(content, &params)),
        "chat.sticker" | "chat.sticker.ext" => Content::Sticker(sticker(content)),
        "chat.location.new" | "chat.location" => Content::Location(location(content, &params)),
        // Android's round video message: a video when it names a file.
        "chat.video.memo" => {
            let v = video(content, &params);
            if v.url.is_empty() {
                unsupported(kind)
            } else {
                Content::Video(v)
            }
        }
        "chat.video.live.msg" => live_video(content, &params).unwrap_or_else(|| unsupported(kind)),
        // Someone's live location: what else it holds (how long, later positions) is not known.
        "chat.livelocation" => Content::Location(Location {
            live: true,
            ..location(content, &params)
        }),
        "chat.msg.update" => msg_update(content, &params),
        // A new shared chat theme: nothing to show but the fact (no card of its picture).
        "chat.sync.theme" => unsupported(kind),
        "chat.todo" => {
            let item = params.get("item").cloned().unwrap_or(Value::Null);
            let has_id = item.get("id").is_some_and(|i| match i {
                Value::String(s) => !s.is_empty(),
                other => other.is_number(),
            });
            if has_id {
                Content::Task {
                    action: s(content, "action"),
                    item,
                }
            } else {
                Content::Todo(or(first(&item, &["content"]), s(content, "title")))
            }
        }
        "group.poll" | "chat.poll" => poll(m, content, &params, names),
        "chat.ecard" => Content::Template(template::ecard(content, &params)),
        "chat.webcontent" | "chat.webcontent.v2" => {
            // Text only: a system line, as the phone shows it; with buttons, a card.
            match template::widget(content, &params, &|uid| known_name(names, uid)) {
                Some(t) if t.buttons.is_empty() => Content::Notice(t.preview),
                Some(t) => Content::Template(t),
                None => unsupported(kind),
            }
        }
        "chat.recommended" | "chat.link" => recommended(m, kind, content, &params, names),
        "chat.system" | "chat.group" => Content::Notice(notice_text(m, content, &params, names)),
        other if other.starts_with("group.") || is_custom_notice(&params) => {
            let line = notice_text(m, content, &params, names);
            if line.is_empty() {
                unsupported(kind)
            } else {
                Content::Notice(line)
            }
        }
        // An unknown type: its title, text, picture and buttons as a card, if it has any.
        _ => {
            template::generic(content, &params).map_or_else(|| unsupported(kind), Content::Template)
        }
    }
}

/// `group.poll` (Zalo PC `MSG_POLL`): every message of a poll, `create` included, is a system
/// line ("X voted in the poll: Q"); the poll card is drawn under the newest message of the
/// poll from the poll's detail, not from the message.
///
/// The line is `params.msg` (a `%1$s` actor and a `%2$s` question, as PC fills them) when the
/// message has one, else the server's own text.
fn poll(m: &GroupMsg, content: &Value, params: &Value, names: Names<'_>) -> Content {
    let poll_id = s(params, "pollId").parse().ok();
    let question = s(params, "question");
    let template = params.get("msg").map(localised).unwrap_or_default();
    let label = if template.is_empty() {
        notice_text(m, content, params, names)
    } else {
        poll_line(&template, m, params, &question, names)
    };
    if label.is_empty() {
        // Nothing to say: a bare card with whatever question the message has.
        return Content::Poll {
            question: or(question, first(content, &["title", "description"])),
            event: None,
            poll_id,
        };
    }
    Content::Poll {
        question,
        event: Some(label),
        poll_id,
    }
}

/// A poll message's `msg` template with `%1$s` the actor and `%2$s` the question. In an
/// anonymous poll whose template does not name the actor "A member" leads (PC
/// `STR_GROUP_POLL_ANONYMOUS_ACTION`).
fn poll_line(
    template: &str,
    m: &GroupMsg,
    params: &Value,
    question: &str,
    names: Names<'_>,
) -> String {
    let actor = known_name(names, m.uid_from.as_str());
    let has_actor = template.contains("%1$s");
    let anonymous = params.get("isAnonymous").is_some_and(|v| match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() == Some(1),
        Value::String(s) => s == "1" || s == "true",
        _ => false,
    });
    // Once each: a template that repeats a placeholder would multiply a long question.
    let line = template
        .replacen("%2$s", question, 1)
        .replacen("%1$s", &actor, 1)
        .trim()
        .to_owned();
    if anonymous && !has_actor {
        format!("{} {line}", word("A member", "Một thành viên"))
    } else {
        line
    }
}

/// `chat.recommended` (by `action`), links, e-cards and zinstant cards.
fn recommended(
    m: &GroupMsg,
    kind: &str,
    content: &Value,
    params: &Value,
    names: Names<'_>,
) -> Content {
    let action = s(content, "action");
    match action.as_str() {
        "recommened.user" | "recommend.user" | "recommened.vip" => {
            Content::Contact(contact(content, params))
        }
        "recommened.misscall"
        | "recommened.calltime"
        | "recommened.groupcall"
        | "recommened.calling"
        | "recommened.receivecall" => Content::Call(call_log(params, &action)),
        "recommened.stickerset" if n_any(params, &["id", "catId"]).is_some() => {
            Content::Link(Link {
                sticker_pack: n_any(params, &["id", "catId"]).unwrap_or(0),
                ..link(content, params)
            })
        }
        _ if is_custom_notice(params) => Content::Notice(notice_text(m, content, params, names)),
        _ if !first(content, &["href"]).is_empty() || !s(content, "title").is_empty() => {
            Content::Link(link(content, params))
        }
        // Phone-only card layouts (zinstant): the phone's own one-line rendering.
        _ if !s(content, "label").is_empty() => Content::Notice(s(content, "label")),
        _ => unsupported(kind),
    }
}

#[cfg(test)]
mod tests;
