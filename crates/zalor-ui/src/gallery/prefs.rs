//! The account's choices for the gallery, kept with its other preferences
//! ([`crate::account_prefs`]).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use zalor_model::gallery::GalleryItem;
use zalor_model::{ConvId, UserId};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GalleryPrefs {
    /// "On this day" is shown inside the gallery.
    pub on_this_day: bool,
    /// A notification once a day when there is something to show. Off unless switched on.
    pub notify: bool,
    /// Chats and people "On this day" leaves out.
    pub left_out_chats: BTreeSet<ConvId>,
    pub left_out_people: BTreeSet<UserId>,
    /// The tile size step.
    pub zoom: u8,
    /// The day (days since 1970) the notification was last given.
    pub notified_day: i64,
}

impl Default for GalleryPrefs {
    fn default() -> Self {
        Self {
            on_this_day: true,
            notify: false,
            left_out_chats: BTreeSet::new(),
            left_out_people: BTreeSet::new(),
            zoom: 1,
            notified_day: 0,
        }
    }
}

/// Counts only: the keys are who the account talks to.
impl std::fmt::Debug for GalleryPrefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GalleryPrefs")
            .field("on_this_day", &self.on_this_day)
            .field("notify", &self.notify)
            .field("left_out_chats", &self.left_out_chats.len())
            .field("left_out_people", &self.left_out_people.len())
            .finish_non_exhaustive()
    }
}

impl GalleryPrefs {
    /// Whether "On this day" may bring `item` up.
    pub fn brings_up(&self, item: &GalleryItem) -> bool {
        !self.left_out_chats.contains(&item.conv) && !self.left_out_people.contains(&item.sender)
    }
}
