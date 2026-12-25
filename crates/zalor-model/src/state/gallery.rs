//! The state's side of the gallery ([`crate::gallery`]).

use super::State;
use super::history_log::HistoryOp;
use crate::gallery::{Gallery, GalleryCommand, GalleryEvent, GalleryItem, items_of};
use crate::{Command, DeliveryStatus};

impl State {
    pub fn gallery(&self) -> &Gallery {
        &self.gallery
    }

    /// Opens the gallery: what is loaded goes in at once, and the history is asked for.
    pub fn open_gallery(&mut self) -> Option<Command> {
        self.account()?;
        if self.gallery.wanted {
            return None;
        }
        self.gallery.wanted = true;
        let mut loaded = Vec::new();
        let mut recalled = Vec::new();
        for (conv, window) in &self.windows {
            for m in window.iter() {
                let Some(id) = &m.server_id else { continue };
                if matches!(
                    m.status,
                    DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
                ) {
                    continue;
                }
                if matches!(m.body, crate::MessageBody::Recalled) {
                    recalled.push((conv.clone(), id.clone()));
                    continue;
                }
                let ttl = self.message_ttl(m);
                let items = items_of(conv, id, &m.sender, m.ts, &m.body, ttl);
                if !items.is_empty() {
                    loaded.push((conv.clone(), id.clone(), items));
                }
            }
        }
        for (conv, msg) in recalled {
            self.gallery.remove(&conv, &msg);
        }
        for (conv, msg, items) in loaded {
            self.gallery.put(&conv, &msg, items);
        }
        self.gallery.loading = true;
        Some(Command::Gallery(GalleryCommand::Load))
    }

    /// Looks for similar pictures, unless a search runs already.
    pub fn find_similar_pictures(&mut self) -> Option<Command> {
        self.account()?;
        if self.gallery.searching {
            return None;
        }
        self.gallery.searching = true;
        self.gallery.forget_similar();
        Some(Command::Gallery(GalleryCommand::FindSimilar))
    }

    pub fn forget_similar_pictures(&mut self) {
        self.gallery.forget_similar();
    }

    /// The items that may be shown at `now_ms`, newest first: none of a hidden chat or of one
    /// that is not in the list (it may be hidden), and nothing that has disappeared.
    pub fn gallery_shown(&self, now_ms: i64) -> impl Iterator<Item = &GalleryItem> {
        let mut last: Option<(&crate::ConvId, bool)> = None;
        self.gallery.iter().filter(move |i| {
            let open = match last {
                Some((conv, open)) if *conv == i.conv => open,
                _ => self.gallery_chat_shown(&i.conv),
            };
            last = Some((&i.conv, open));
            open && !i.expired(now_ms)
        })
    }

    /// Whether the gallery may show anything of `conv`.
    pub fn gallery_chat_shown(&self, conv: &crate::ConvId) -> bool {
        self.conversations.contains_key(conv) && !self.is_hidden(conv)
    }

    pub(in crate::state) fn apply_gallery(&mut self, event: GalleryEvent) {
        // An answer that was not asked for (another account's, after a sign-out) is dropped.
        if !self.gallery.wanted || self.account().is_none() {
            return;
        }
        match event {
            GalleryEvent::Loaded { items, truncated } => {
                self.gallery.take_loaded(items, truncated);
            }
            GalleryEvent::Similar { groups, looked } => self.gallery.set_similar(groups, looked),
        }
    }

    pub(in crate::state) fn gallery_follow(&mut self, op: &HistoryOp) {
        if !self.gallery.wanted {
            return;
        }
        match op {
            HistoryOp::Put {
                conv, message, ttl, ..
            } => {
                if matches!(message.body, crate::MessageBody::Recalled) {
                    self.gallery.remove(conv, &message.server_id);
                } else {
                    let m = message;
                    let items = items_of(conv, &m.server_id, &m.sender, m.ts, &m.body, *ttl);
                    self.gallery.put(conv, &m.server_id, items);
                }
            }
            HistoryOp::Recall { conv, msg } | HistoryOp::Delete { conv, msg } => {
                self.gallery.remove(conv, msg);
            }
            HistoryOp::DropChat { conv, up_to } => self.gallery.drop_chat(conv, *up_to),
            HistoryOp::React { .. } | HistoryOp::LiveEnd { .. } => {}
        }
    }
}
