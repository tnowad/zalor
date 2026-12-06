//! Rich message content: formatted text, replies, link previews, contact cards, locations,
//! polls and albums. Mapped from Zalo's message types in the desktop app (docs/re/message-types.md).

use crate::ids::{MsgId, UserId};

/// A text message with formatting, mentions or a quoted reply. Plain text without any of these
/// stays [`crate::MessageBody::Text`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichText {
    pub text: String,
    /// Character ranges (not bytes) of `text` and their style. They may overlap.
    pub spans: Vec<TextSpan>,
    /// The message this one replies to.
    pub quote: Option<Quote>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSpan {
    /// First character, counted in `char`s (Zalo counts UTF-16 units; the mapping converts).
    pub start: usize,
    pub len: usize,
    pub style: TextStyle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextStyle {
    Bold,
    Italic,
    Underline,
    Strike,
    /// `0xRRGGBB`.
    Color(u32),
    /// Zalo's font size class: 13 small, 18 big.
    Size(u8),
    /// `@name`; `None` for @All.
    Mention(Option<UserId>),
}

/// The quoted message of a reply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quote {
    pub sender: Option<UserId>,
    /// The quoted message's server id, to jump to it.
    pub msg: Option<MsgId>,
    /// The quoted text, or a short description of quoted media (`[Photo]`).
    pub text: String,
    /// A thumbnail of quoted media.
    pub thumb_url: Option<String>,
}

/// A shared web link with its preview.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPreview {
    pub url: String,
    pub title: String,
    pub description: String,
    pub thumb_url: Option<String>,
    /// The site's name or host.
    pub site: String,
}

/// A shared contact (business card).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactCard {
    pub user_id: Option<UserId>,
    pub name: String,
    pub avatar_url: Option<String>,
    /// A phone number or other second line.
    pub detail: String,
}

/// A shared location. Coordinates are kept as the decimal strings Zalo sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Location {
    pub lat: String,
    pub lng: String,
    pub label: String,
}

impl Location {
    /// The location on OpenStreetMap.
    pub fn map_url(&self) -> String {
        format!(
            "https://www.openstreetmap.org/?mlat={0}&mlon={1}#map=16/{0}/{1}",
            self.lat, self.lng
        )
    }
}

/// A poll, read-only: a created poll as a card, votes and changes as notices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Poll {
    pub question: String,
    /// What happened: `None` for a new poll, else the notice line ("X voted ...").
    pub event: Option<String>,
}

/// Where a picture sits in an album (several photos sent together).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Album {
    pub id: String,
    /// 0-based position.
    pub index: u32,
    pub total: u32,
}
