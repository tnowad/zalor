//! What the account keeps on this device only, beside its chats: the Media Box settings, the
//! user's collections of messages, notes about people and reminder switches. Stored in the
//! per-account chat cache (so it goes at sign-out) and never sent to Zalo.

pub mod collections;

use serde::{Deserialize, Serialize};

use collections::Collections;

/// Everything of [`crate::State::organizer`].
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Organizer {
    /// Official accounts are listed as ordinary chats instead of in the Media Box folder.
    pub media_box_off: bool,
    /// The Media Box line stays at the top of the chat list.
    pub media_box_pinned: bool,
    pub collections: Collections,
}

impl Organizer {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

zalo_redact::redacted_debug!(struct Organizer { media_box_off, media_box_pinned });
