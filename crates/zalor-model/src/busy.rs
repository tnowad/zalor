//! What arrived while the account was "busy", for the summary shown afterwards (the PC client's
//! `BUSY_PREVIEW`, its `busyCache`: per chat, what kind of messages and who mentioned).

use std::collections::BTreeMap;

use crate::domain::{AttachmentKind, MessageBody};
use crate::ids::{ConvId, Timestamp, UserId};
use crate::notices::mention_kind;

/// One chat's share.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct BusyChat {
    /// Messages that are neither photos nor files.
    pub messages: u32,
    pub photos: u32,
    pub files: u32,
    /// Who mentioned the account or everyone, last.
    pub mentioned_by: Option<UserId>,
    /// The newest of them.
    pub last: Timestamp,
}

zalo_redact::redacted_debug!(struct BusyChat { messages, photos, files, mentioned_by, last });

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BusyStats {
    chats: BTreeMap<ConvId, BusyChat>,
}

impl BusyStats {
    pub fn is_empty(&self) -> bool {
        self.chats.is_empty()
    }

    /// The chats, the newest message first.
    pub fn chats(&self) -> Vec<(&ConvId, &BusyChat)> {
        let mut out: Vec<_> = self.chats.iter().collect();
        out.sort_by(|a, b| b.1.last.cmp(&a.1.last).then_with(|| a.0.cmp(b.0)));
        out
    }

    pub(crate) fn add(
        &mut self,
        conv: &ConvId,
        sender: &UserId,
        me: &UserId,
        ts: Timestamp,
        body: &MessageBody,
    ) {
        let chat = self.chats.entry(conv.clone()).or_default();
        chat.last = chat.last.max(ts);
        match body {
            MessageBody::Attachment(a) if matches!(a.kind, AttachmentKind::Image { .. }) => {
                chat.photos += 1;
            }
            MessageBody::Attachment(a) if a.kind == AttachmentKind::File => chat.files += 1,
            _ => chat.messages += 1,
        }
        if mention_kind(body, me).is_some() {
            chat.mentioned_by = Some(sender.clone());
        }
    }

    pub(crate) fn remove(&mut self, conv: &ConvId) {
        self.chats.remove(conv);
    }

    pub(crate) fn clear(&mut self) {
        self.chats.clear();
    }
}
