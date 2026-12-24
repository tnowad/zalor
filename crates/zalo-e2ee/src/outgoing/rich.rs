//! Links, GIFs and the sends Zalo PC makes as a *forward* (contact cards, video, voice and
//! location messages), from the E2EE send controller of the bundle (`docs/re/e2ee.md` §5.6).
//! **Unverified on the wire.**

use serde_json::{Map, Value, json};

use super::{Entry, Tail, enc_str, enc_url};
use crate::Result;

type Enc<'a> = dyn FnMut(&[u8]) -> Result<String> + 'a;

/// A link with its preview card.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LinkFields {
    /// The message's text.
    pub msg: String,
    pub href: String,
    pub src: String,
    pub title: String,
    pub desc: String,
    pub thumb: String,
    /// The card's `media` object as JSON (`prmE2EE`).
    pub params: String,
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct LinkFields { kind });

/// A link message (`/api/e2ee/pc/{message,group}/link`): `msg, href, src, title, desc, thumb,
/// type, prmE2EE, mentionInfo`, the strings encrypted in PC's order `[text, href, src, title,
/// desc, thumb, media]`. An empty title is the source.
pub fn link(enc: &mut Enc<'_>, l: &LinkFields, tail: Tail<'_>) -> Result<Entry> {
    let msg = enc_str(enc, &l.msg)?;
    let href = enc_str(enc, &l.href)?;
    let src = enc_str(enc, &l.src)?;
    let title = enc_str(enc, &l.title)?;
    let desc = enc_str(enc, &l.desc)?;
    let thumb = enc_str(enc, &l.thumb)?;
    let params = enc_str(enc, &l.params)?;
    let title = if title.is_empty() { src.clone() } else { title };
    let group = matches!(tail, Tail::Group { .. });
    let mut e = Entry::new();
    e.push("msg", msg)
        .push("href", href)
        .push("src", src)
        .push("title", title)
        .push("desc", desc)
        .push("thumb", thumb)
        .push("type", l.kind)
        .push("prmE2EE", params)
        .push("mentionInfo", if group { "[]" } else { "" });
    e.finish(tail);
    Ok(e)
}

/// A GIF of the picker: its addresses are the provider's, sent encrypted (nothing is
/// uploaded).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GifFields {
    pub href: String,
    pub thumb: String,
    pub width: u32,
    pub height: u32,
    /// Where it was picked from (`SGG_SRC_*`).
    pub source: i64,
}

zalo_redact::redacted_debug!(struct GifFields { width, height, source });

/// A GIF (`/api/e2ee/pc/{message,group}/gif`), encrypted in PC's order `[href, {width,
/// height}, thumb]`.
pub fn gif(enc: &mut Enc<'_>, g: &GifFields, tail: Tail<'_>) -> Result<Entry> {
    let href = enc_str(enc, &g.href)?;
    let params = enc(json!({"width": g.width, "height": g.height})
        .to_string()
        .as_bytes())?;
    let thumb = enc_str(enc, &g.thumb)?;
    let mut e = Entry::new();
    e.push("thumb", thumb)
        .push("width", g.width)
        .push("height", g.height)
        .push("prmE2EE", params)
        .push("msg", "")
        .push("type", 0)
        .push("href", href)
        .push("src", g.source)
        .push("action", "recommend.gif");
    e.finish(tail);
    Ok(e)
}

/// What an encrypted forward carries. The message goes as `msgInfo`, a JSON object whose
/// private fields are ciphertexts.
#[derive(Clone, PartialEq)]
pub enum Forward {
    /// A contact card. `info` is `{gUid, phone?, qrCodeUrl}`.
    Contact {
        title: String,
        thumb: String,
        info: String,
        href: String,
    },
    /// An uploaded video and poster, both URLs keyed.
    Video {
        title: String,
        video_url: String,
        thumb_url: String,
        width: u32,
        height: u32,
        duration_ms: u64,
        size: u64,
    },
    /// An uploaded recording, its URL keyed.
    Voice { voice_url: String },
    /// A place. Unlike PC, which leaves `lat` and `lon` readable beside the encrypted copy,
    /// the coordinates go only encrypted.
    Location {
        desc: String,
        title: String,
        lat: f64,
        lon: f64,
    },
}

zalo_redact::redacted_debug!(
    enum Forward {
        Contact,
        Video,
        Voice,
        Location,
    }
);

impl Forward {
    /// `msgType` of the forward.
    pub fn msg_type(&self) -> i64 {
        match self {
            Self::Voice { .. } => 3,
            Self::Video { .. } => 5,
            Self::Contact { .. } => 6,
            Self::Location { .. } => 7,
        }
    }

    fn msg_info(&self, enc: &mut Enc<'_>) -> Result<String> {
        let mut m = Map::new();
        let mut put = |k: &str, v: Value| {
            m.insert(k.to_owned(), v);
        };
        match self {
            Self::Contact {
                title,
                thumb,
                info,
                href,
            } => {
                put("title", enc_str(enc, title)?.into());
                put("thumb", enc_str(enc, thumb)?.into());
                put("desc", enc_str(enc, info)?.into());
                put("href", enc_str(enc, href)?.into());
                put("action", "recommened.user".into());
            }
            Self::Video {
                title,
                video_url,
                thumb_url,
                width,
                height,
                duration_ms,
                size,
            } => {
                let title = enc_str(enc, title)?;
                let video = enc_url(enc, video_url)?;
                let thumb = enc_url(enc, thumb_url)?;
                let params = json!({
                    "video_width": width, "video_height": height, "duration": duration_ms,
                    "fileSize": size, "video_rotation": 0,
                });
                put("videoUrl", video.into());
                put("thumbUrl", thumb.into());
                put("duration", (*duration_ms).into());
                put("width", (*width).into());
                put("height", (*height).into());
                put("fileSize", (*size).into());
                put("title", title.into());
                put("prmE2EE", enc(params.to_string().as_bytes())?.into());
            }
            Self::Voice { voice_url } => {
                let url = enc_url(enc, voice_url)?;
                put("voiceUrl", url.into());
                // PC's `{m4a}`, which a new recording does not have.
                put("prmE2EE", enc(b"{}")?.into());
            }
            Self::Location {
                desc,
                title,
                lat,
                lon,
            } => {
                put("desc", enc_str(enc, desc)?.into());
                put("title", enc_str(enc, title)?.into());
                let params = json!({
                    "latitude": lat, "longitude": lon, "placeId": "",
                    "isUserLocation": 0, "srcId": 0,
                });
                put("prmE2EE", enc(params.to_string().as_bytes())?.into());
            }
        }
        Ok(Value::Object(m).to_string())
    }
}

/// A forward (`/api/e2ee/pc/{message,group}/forward`): `toId, platform, ttl, msgInfo,
/// e2eeExt`, or `grid, visibility, …` for a group; `msgType` and `clientId` go beside the
/// entries.
pub fn forward(enc: &mut Enc<'_>, f: &Forward, tail: Tail<'_>) -> Result<Entry> {
    let info = f.msg_info(enc)?;
    let mut e = Entry::new();
    e.push("msgInfo", info);
    e.finish(tail);
    Ok(e)
}
