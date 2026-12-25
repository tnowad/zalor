//! What a list is made from on another thread: the items as they were, and which chats may be
//! shown.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::GalleryItem;
use super::index::Sorted;
use crate::ConvId;

pub(super) fn dropped(chats: &HashMap<ConvId, i64>, item: &GalleryItem) -> bool {
    chats
        .get(&item.conv)
        .is_some_and(|up_to| item.ts.millis() <= *up_to)
}

pub struct GallerySnapshot {
    pub(super) items: Sorted,
    pub(super) dropped: Arc<HashMap<ConvId, i64>>,
    pub(super) shown: HashSet<ConvId>,
}

impl GallerySnapshot {
    /// The items that may be shown at `now_ms`, newest first, as
    /// [`crate::State::gallery_shown`] gave them when this was taken.
    pub fn shown(&self, now_ms: i64) -> impl Iterator<Item = &Arc<GalleryItem>> {
        self.items.iter().filter(move |i| {
            self.shown.contains(&i.conv) && !dropped(&self.dropped, i) && !i.expired(now_ms)
        })
    }
}
