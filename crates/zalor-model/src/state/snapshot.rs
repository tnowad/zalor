//! A serialisable copy of what the UI shows first: the account, chat list, names and the latest
//! messages of the conversations that were opened. The desktop app stores it on disk and restores
//! it at startup, so the first frame needs no network.

use serde::{Deserialize, Serialize};

use super::{Session, State};
use crate::domain::{Account, Conversation, DeliveryStatus, IncomingMessage, Profile};
use crate::ids::ConvId;

/// Bumped when the stored shape changes incompatibly; older files are ignored.
pub const SNAPSHOT_VERSION: u32 = 1;

/// The latest messages of one conversation, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedMessages {
    pub conv: ConvId,
    pub messages: Vec<IncomingMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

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
        for conv in snapshot.mentions {
            if self.conversations.contains_key(&conv) {
                self.list.mentions.insert(conv);
            }
        }
        for cached in snapshot.messages {
            if !self.conversations.contains_key(&cached.conv) {
                continue;
            }
            for message in cached.messages {
                self.ingest(&cached.conv, message, false);
            }
            self.prune_window(&cached.conv);
            // More history may exist; the first open fetches the fresh page and its cursor.
            self.windows.entry(cached.conv).or_default().has_older = true;
        }
        self.changes += 1;
    }

    /// Counts changes worth saving (see [`Snapshot`]); equal values mean nothing to save.
    pub fn changes(&self) -> u64 {
        self.changes
    }
}
