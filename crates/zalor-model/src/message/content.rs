//! Rich message content: reply quotes, link previews, contact cards, locations,
//! polls and albums. Mapped from Zalo's message types in the desktop app (docs/re/message-types.md).

use crate::ids::{MsgId, Timestamp, UserId};
use crate::links;

/// The quoted message of a reply.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplyQuote {
    pub sender: Option<UserId>,
    /// The quoted message's server id, to jump to it.
    pub msg: Option<MsgId>,
    /// The quoted text, or a short description of quoted media (`[Photo]`).
    pub text: String,
    /// A thumbnail of quoted media.
    pub thumb_url: Option<String>,
}

zalo_redact::redacted_debug!(struct ReplyQuote { sender, msg });

/// A shared web link with its preview.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkPreview {
    pub url: String,
    pub title: String,
    pub description: String,
    pub thumb_url: Option<String>,
    /// The site's name or host.
    pub site: String,
    /// A card offering a sticker pack (`recommened.stickerset`): the pack's id.
    #[serde(default)]
    pub sticker_pack: Option<u64>,
    /// The words sent with the link, shown above the card (the link itself among them).
    #[serde(default)]
    pub text: String,
}

zalo_redact::redacted_debug!(struct LinkPreview { sticker_pack });

/// A shared contact (business card).
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContactCard {
    pub user_id: Option<UserId>,
    pub name: String,
    pub avatar_url: Option<String>,
    /// A phone number or other second line.
    pub detail: String,
}

zalo_redact::redacted_debug!(struct ContactCard { user_id });

/// A shared place, or someone's live location. Coordinates are kept as the decimal strings Zalo
/// sent; read them with [`Location::coords`], which refuses anything that is not a place.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Location {
    pub lat: String,
    pub lng: String,
    /// The place's name; may be empty.
    pub label: String,
    #[serde(default)]
    pub address: String,
    /// A preview picture sent with it, as sent: load it through [`Location::picture_url`] only.
    #[serde(default)]
    pub thumb_url: Option<String>,
    #[serde(default)]
    pub live: Option<Live>,
}

zalo_redact::redacted_debug!(
    struct Location {}
);

/// What makes a [`Location`] a live one (docs/re/android-endpoints.md, `chat.msg.update`).
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Live {
    /// When the sender stopped sharing; `None` while nothing has said so.
    pub ended_at: Option<Timestamp>,
    /// Set on a `chat.msg.update`, which is never a message of its own: the message whose
    /// sharing it ends. Empty when it ends nothing zalor knows.
    pub update_of: Option<MsgId>,
}

zalo_redact::redacted_debug!(struct Live { ended_at });

/// Longest coordinate text read: more digits than this is no coordinate.
const MAX_COORD_LEN: usize = 32;

fn coordinate(text: &str, limit: f64) -> Option<f64> {
    let text = text.trim();
    if text.len() > MAX_COORD_LEN {
        return None;
    }
    // NaN and infinity fail the range test.
    text.parse::<f64>()
        .ok()
        .filter(|v| (-limit..=limit).contains(v))
}

/// Six decimals (about 10 cm), without trailing zeros.
fn decimal(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

impl Location {
    /// The preview picture to load unasked: one on Zalo's own hosts, marked so that no
    /// redirect leads elsewhere ([`links::zalo_only`]).
    pub fn picture_url(&self) -> Option<String> {
        self.thumb_url
            .as_deref()
            .filter(|url| links::is_zalo_address(url))
            .map(links::zalo_only)
    }

    /// Latitude and longitude, when both are numbers in range.
    pub fn coords(&self) -> Option<(f64, f64)> {
        Some((coordinate(&self.lat, 90.0)?, coordinate(&self.lng, 180.0)?))
    }

    fn pair(&self) -> Option<(String, String)> {
        self.coords().map(|(lat, lng)| (decimal(lat), decimal(lng)))
    }

    /// "lat, lng", for showing and copying.
    pub fn coords_text(&self) -> Option<String> {
        self.pair().map(|(lat, lng)| format!("{lat}, {lng}"))
    }

    /// The place on openstreetmap.org. Built from the numbers only, as the other two are.
    pub fn osm_url(&self) -> Option<String> {
        self.pair().map(|(lat, lng)| {
            format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lng}#map=16/{lat}/{lng}")
        })
    }

    /// The place on Google Maps.
    pub fn google_url(&self) -> Option<String> {
        self.pair().map(|(lat, lng)| {
            format!("https://www.google.com/maps/search/?api=1&query={lat}%2C{lng}")
        })
    }

    /// The place for the system's map app.
    pub fn geo_url(&self) -> Option<String> {
        self.pair()
            .map(|(lat, lng)| format!("geo:{lat},{lng}?q={lat},{lng}"))
    }

    /// The message this update is about, when this is no message of its own.
    pub fn update_of(&self) -> Option<&MsgId> {
        self.live.as_ref()?.update_of.as_ref()
    }
}

/// A poll message: a created poll as a card (live from the group board when it is loaded),
/// votes and changes as notices.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Poll {
    pub question: String,
    /// What happened: `None` for a new poll, else the notice line ("X voted ...").
    pub event: Option<String>,
    /// The poll on the group board ([`crate::group_tools::Board`]), when the message names it.
    pub poll_id: Option<crate::group_tools::PollId>,
}

zalo_redact::redacted_debug!(
    struct Poll {}
);

/// Where a picture sits in an album (several photos sent together).
#[derive(Clone, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Album {
    pub id: String,
    /// 0-based position.
    pub index: u32,
    pub total: u32,
}

zalo_redact::redacted_debug!(struct Album { index, total });
