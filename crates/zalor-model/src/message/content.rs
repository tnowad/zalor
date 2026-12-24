//! Rich message content: reply quotes, link previews, contact cards, locations,
//! polls and albums. Mapped from Zalo's message types in the desktop app (docs/re/message-types.md).

use crate::ids::{MsgId, UserId};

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

/// A shared location. Coordinates are kept as the decimal strings Zalo sent.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Location {
    pub lat: String,
    pub lng: String,
    pub label: String,
}

zalo_redact::redacted_debug!(
    struct Location {}
);

impl Location {
    /// The location on OpenStreetMap.
    pub fn map_url(&self) -> String {
        format!(
            "https://www.openstreetmap.org/?mlat={0}&mlon={1}#map=16/{0}/{1}",
            self.lat, self.lng
        )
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
