//! The state's side of the gallery ([`crate::gallery`]).

use super::State;
use super::history_log::HistoryOp;
use crate::gallery::{
    Gallery, GalleryCommand, GalleryEvent, GalleryItem, GallerySnapshot, items_of,
};
use crate::{Command, ConvId, DeliveryStatus, MsgId};

/// The most messages forwarded or deleted in one go.
pub const GALLERY_MAX_ACT: usize = 100;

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
        self.gallery
            .start_similar()
            .then_some(Command::Gallery(GalleryCommand::FindSimilar))
    }

    pub fn forget_similar_pictures(&mut self) {
        self.gallery.forget_similar();
    }

    /// The command to forward `picks` to `targets`: nothing of a chat that blocks sharing or is
    /// not shown, at most [`GALLERY_MAX_ACT`] messages.
    pub fn gallery_forward(
        &mut self,
        picks: &[(ConvId, MsgId)],
        targets: &[ConvId],
        note: &str,
    ) -> Option<Command> {
        self.account()?;
        // Until the list of chats that block sharing is read, any of them may be one.
        if self.sharing_read() != Some(true) {
            return None;
        }
        let picks = self.gallery_picks(picks, |s, conv| !s.sharing_blocked(conv));
        let targets: Vec<ConvId> = targets
            .iter()
            .filter(|t| self.gallery_chat_shown(t))
            .cloned()
            .collect();
        let note = note.trim();
        (!picks.is_empty() && !targets.is_empty()).then(|| {
            Command::Gallery(GalleryCommand::Forward {
                picks,
                targets,
                note: (!note.is_empty()).then(|| note.to_owned()),
            })
        })
    }

    /// Asks which of `picks` can be deleted and forwarded.
    pub fn gallery_check(&mut self, picks: &[(ConvId, MsgId)]) -> Option<Command> {
        self.account()?;
        self.gallery.forget_checked();
        let picks = self.gallery_picks(picks, |_, _| true);
        (!picks.is_empty()).then_some(Command::Gallery(GalleryCommand::Check { picks }))
    }

    /// The command to delete `picks` for this account only.
    pub fn gallery_delete_for_me(&mut self, picks: &[(ConvId, MsgId)]) -> Option<Command> {
        self.account()?;
        let picks = self.gallery_picks(picks, |_, _| true);
        (!picks.is_empty()).then_some(Command::Gallery(GalleryCommand::DeleteForMe { picks }))
    }

    /// `picks` by chat, oldest first, each message once.
    fn gallery_picks(
        &self,
        picks: &[(ConvId, MsgId)],
        allowed: impl Fn(&Self, &ConvId) -> bool,
    ) -> Vec<(ConvId, Vec<MsgId>)> {
        let mut by_chat: Vec<(ConvId, Vec<MsgId>)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (conv, msg) in picks.iter().take(GALLERY_MAX_ACT) {
            if !self.gallery_chat_shown(conv) || !allowed(self, conv) || !seen.insert((conv, msg)) {
                continue;
            }
            match by_chat.iter_mut().find(|(c, _)| c == conv) {
                Some((_, msgs)) => msgs.push(msg.clone()),
                None => by_chat.push((conv.clone(), vec![msg.clone()])),
            }
        }
        for (_, msgs) in &mut by_chat {
            msgs.sort_by(|a, b| {
                (a.as_str().len(), a.as_str()).cmp(&(b.as_str().len(), b.as_str()))
            });
        }
        by_chat
    }

    /// The items that may be shown at `now_ms`, newest first: none of a hidden chat or of one
    /// that is not in the list (it may be hidden), and nothing that has disappeared.
    pub fn gallery_shown(&self, now_ms: i64) -> impl Iterator<Item = &std::sync::Arc<GalleryItem>> {
        let mut last: Option<(&ConvId, bool)> = None;
        self.gallery.iter().filter(move |i| {
            let open = match last {
                Some((conv, open)) if *conv == i.conv => open,
                _ => self.gallery_chat_shown(&i.conv),
            };
            last = Some((&i.conv, open));
            open && !i.expired(now_ms)
        })
    }

    /// A copy to make a list from elsewhere; its cost is in the chats, not the items.
    pub fn gallery_snapshot(&self) -> GallerySnapshot {
        let shown = self
            .conversations
            .keys()
            .filter(|c| !self.is_hidden(c))
            .cloned()
            .collect();
        self.gallery.snapshot(shown)
    }

    /// Whether the gallery may show anything of `conv`.
    pub fn gallery_chat_shown(&self, conv: &ConvId) -> bool {
        self.conversations.contains_key(conv) && !self.is_hidden(conv)
    }

    pub(in crate::state) fn apply_gallery(&mut self, event: GalleryEvent) {
        // An answer that was not asked for (another account's, after a sign-out) is dropped.
        if !self.gallery.wanted || self.account().is_none() {
            return;
        }
        match event {
            GalleryEvent::Loaded { index, truncated } => {
                self.gallery.take_loaded(*index, truncated);
            }
            GalleryEvent::Checked(checked) => self.gallery.set_checked(*checked),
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
