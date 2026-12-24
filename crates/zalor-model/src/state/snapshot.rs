//! A serialisable copy of what the UI shows first: the account, chat list, names and the latest
//! messages of the conversations that were opened. The desktop app stores it on disk and restores
//! it at startup, so the first frame needs no network.

use serde::{Deserialize, Serialize};

use super::{Session, State};
use crate::domain::{Account, Conversation, DeliveryStatus, IncomingMessage, Profile};
use crate::ids::ConvId;
use crate::segments::SegmentLog;
use crate::starred::StarredMessage;
use crate::vanish::VanishSnapshot;

/// Bumped when the stored shape changes incompatibly; older files are ignored.
pub const SNAPSHOT_VERSION: u32 = 1;

/// `new_msgcache.msgs_per_conv` of the original: the newest messages a stored snapshot keeps
/// per conversation.
pub const CACHED_MESSAGES: usize = 68;

/// `new_msgcache.max_conv` of the original: conversations whose messages a snapshot keeps.
pub const MAX_CACHED_CONVERSATIONS: usize = crate::segments::MAX_SEGMENT_CONVERSATIONS;

/// The latest messages of one conversation, oldest first.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedMessages {
    pub conv: ConvId,
    pub messages: Vec<IncomingMessage>,
}

zalo_redact::redacted_debug!(struct CachedMessages { conv });

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub account: Account,
    pub profiles: Vec<Profile>,
    /// In chat-list order.
    pub conversations: Vec<Conversation>,
    pub messages: Vec<CachedMessages>,
    /// Groups with an unread message that mentions the account (the row's "@" marker). Absent
    /// in caches written before it was kept.
    #[serde(default)]
    pub mentions: Vec<ConvId>,
    /// Which stretches of each group's history the cloud verified (`cloud_segment`). Absent in
    /// caches written before it was kept: every restored window is then fetched once.
    #[serde(default, skip_serializing_if = "SegmentLog::is_empty")]
    pub segments: SegmentLog,
    /// Starred messages ([`crate::starred`]), newest star first. Absent in caches written before
    /// they existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starred: Vec<StarredMessage>,
    /// The notification center's lists ([`crate::notices`]). Absent in caches written before
    /// they existed.
    #[serde(default, skip_serializing_if = "crate::notices::Saved::is_empty")]
    pub notices: crate::notices::Saved,
    /// Disappearing messages: the conversations' ttl and that of the cached messages
    /// ([`crate::vanish`]). Absent in caches written before they existed.
    #[serde(default, skip_serializing_if = "VanishSnapshot::is_empty")]
    pub vanish: VanishSnapshot,
    /// The hidden chats, so that they stay out from the first frame. `None` while they are not
    /// known, and in caches written before they were kept: the restored chats are then withheld.
    /// Private: the ids must not be logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<Vec<ConvId>>,
}

zalo_redact::redacted_debug!(struct Snapshot { version });

impl State {
    /// A copy of the chat list, names and the newest `per_conversation` messages of every
    /// conversation with a loaded window. `None` while nobody is signed in.
    pub fn snapshot(&self, per_conversation: usize) -> Option<Snapshot> {
        // An expired session's account counts until the next login: its chats stay cached.
        let account = self.account().or(self.kept_account.as_ref())?.clone();
        let mut profiles: Vec<Profile> = self.profiles.values().cloned().collect();
        profiles.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let messages = self
            .order
            .iter()
            .filter_map(|id| {
                let window = self.windows.get(id)?;
                let mut newest: Vec<IncomingMessage> = window
                    .iter()
                    .rev()
                    .filter(|m| {
                        !matches!(
                            m.status,
                            DeliveryStatus::Pending | DeliveryStatus::Failed { .. }
                        )
                    })
                    .filter_map(|m| {
                        Some(IncomingMessage {
                            server_id: m.server_id.clone()?,
                            local_id: m.local_id,
                            sender: m.sender.clone(),
                            ts: m.ts,
                            body: m.body.clone(),
                            reactions: m.reactions.clone(),
                        })
                    })
                    .take(per_conversation)
                    .collect();
                if newest.is_empty() {
                    return None;
                }
                newest.reverse();
                Some(CachedMessages {
                    conv: id.clone(),
                    messages: newest,
                })
            })
            .take(MAX_CACHED_CONVERSATIONS)
            .collect();
        let mut mentions: Vec<ConvId> = self.list.mentions.iter().cloned().collect();
        mentions.sort();
        Some(Snapshot {
            version: SNAPSHOT_VERSION,
            account,
            profiles,
            conversations: self.conversations().cloned().collect(),
            messages,
            mentions,
            segments: self.segments.clone(),
            starred: self.stars.items().to_vec(),
            notices: self.notices.saved(),
            vanish: self.vanish_snapshot(),
            hidden: self.hidden_snapshot(),
        })
    }

    /// Fills the state from `snapshot`, for the first frame. Does nothing once the account is
    /// signed in as somebody else, or the snapshot is from another version. The restored
    /// windows still count as not requested, so opening a conversation asks the server for the
    /// fresh newest page, which merges into the cached rows.
    pub fn restore(&mut self, snapshot: Snapshot) {
        if snapshot.version != SNAPSHOT_VERSION {
            return;
        }
        match &self.session {
            Session::SignedIn(a) if a.user_id != snapshot.account.user_id => return,
            Session::SignedIn(_) => {}
            _ => self.session = Session::SignedIn(snapshot.account.clone()),
        }
        self.restore_hidden(snapshot.hidden);
        self.restore_stars(snapshot.starred);
        self.restore_notices(snapshot.notices);
        self.restore_vanish(snapshot.vanish);
        for p in snapshot.profiles {
            self.profiles.entry(p.user_id.clone()).or_insert(p);
        }
        for mut c in snapshot.conversations {
            if self.conversations.contains_key(&c.id) {
                continue;
            }
            c.rev = 1;
            self.conversations.insert(c.id.clone(), c);
        }
        self.resort();
        let mut segments = snapshot.segments;
        segments.retain(|c| self.conversations.contains_key(c));
        self.segments.absorb(segments);
        for conv in snapshot.mentions {
            if self.conversations.contains_key(&conv) {
                self.list.mentions.insert(conv);
            }
        }
        for cached in snapshot.messages {
            if !self.conversations.contains_key(&cached.conv) {
                continue;
            }
            let floor = (cached.messages.len() >= CACHED_MESSAGES)
                .then(|| cached.messages.first().map(|m| m.ts))
                .flatten();
            for message in cached.messages {
                self.ingest(&cached.conv, message, false);
            }
            self.prune_window(&cached.conv);
            // More history may exist. The first open fetches the fresh page and its cursor,
            // unless the server's chat list turns out to end at the cached newest message
            // (`restored_tip`, see `State::verify_restored_windows`).
            let window = self.windows.entry(cached.conv).or_default();
            window.has_older = true;
            window.saved_floor = floor;
            window.restored_tip = window.newest_server_ts();
        }
        self.changes += 1;
    }

    /// The first chat list from the server after a restore: a restored window is up to date when
    /// its newest message is the list's last message for the conversation **and** the cloud
    /// segment log proves the cached messages contiguous with the server
    /// ([`crate::segments::SegmentLog::covers`], the original's `isVerifiedSegment`), so
    /// opening it asks for nothing. The tip is dropped either way: anything that arrives later
    /// (live messages) cannot prove the cached page has no gap.
    pub(crate) fn verify_restored_windows(&mut self, list: &[Conversation]) {
        for incoming in list {
            let Some(window) = self.windows.get_mut(&incoming.id) else {
                continue;
            };
            let Some(tip) = window.restored_tip.take() else {
                continue;
            };
            let current = incoming.last_message.as_ref().is_some_and(|p| p.ts == tip);
            if current
                && !self.windows[&incoming.id].requested
                && self.window_verified(&incoming.id)
                && let Some(window) = self.windows.get_mut(&incoming.id)
            {
                window.requested = true;
            }
        }
    }

    /// Call when something writes [`Self::snapshot`]s to disk: the marks of what was applied
    /// are then kept for it.
    pub fn keep_save_marks(&mut self) {
        self.keeps_save_marks = true;
    }

    /// The marks of what has been applied since the last call, oldest first. Take them with
    /// the snapshot they belong to, and call each once that snapshot is on disk.
    pub fn take_save_marks(&mut self) -> Vec<crate::SaveMark> {
        std::mem::take(&mut self.save_marks)
    }

    /// Counts changes worth saving (see [`Snapshot`]); equal values mean nothing to save.
    pub fn changes(&self) -> u64 {
        self.changes
    }
}
