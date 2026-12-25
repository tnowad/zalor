//! A serialisable copy of what the UI shows first: the account, chat list, names and the latest
//! messages of the conversations that were opened. The desktop app stores it on disk and restores
//! it at startup, so the first frame needs no network.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{Rejected, Session, State};
use crate::domain::{Account, Conversation, DeliveryStatus, IncomingMessage, Profile};
use crate::ids::{ConvId, MsgId};
use crate::organizer::Organizer;
use crate::organizer::arrange::Arrangement;
use crate::segments::{CloudSegment, SegmentLog};
use crate::starred::StarredMessage;
use crate::vanish::VanishSnapshot;
use crate::window::MessageWindow;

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

impl CachedMessages {
    /// The newest `per_conversation` messages of `window` that the server has; `None` when it
    /// holds none.
    pub fn newest(conv: &ConvId, window: &MessageWindow, per_conversation: usize) -> Option<Self> {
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
        Some(Self {
            conv: conv.clone(),
            messages: newest,
        })
    }
}

/// `M` is the messages part: what [`State::snapshot`] copies, or what a writer that keeps the
/// unchanged conversations already serialized puts there ([`State::snapshot_with`]).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot<M = Vec<CachedMessages>> {
    pub version: u32,
    pub account: Account,
    pub profiles: Vec<Profile>,
    /// In chat-list order.
    pub conversations: Vec<Conversation>,
    pub messages: M,
    /// Groups with an unread message that mentions the account (the row's "@" marker). Absent
    /// in caches written before it was kept.
    #[serde(default)]
    pub mentions: Vec<ConvId>,
    /// Cached messages of encrypted chats that came in the clear. Absent in caches written
    /// before it was kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unencrypted: Vec<crate::ids::MsgId>,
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
    /// The Media Box settings, collections and notes ([`crate::organizer`]). Absent in caches
    /// written before they existed.
    #[serde(default, skip_serializing_if = "Organizer::is_empty")]
    pub organizer: Organizer,
    /// Folders, the archive and snoozes. Absent in caches written before they existed.
    #[serde(default, skip_serializing_if = "Arrangement::is_empty")]
    pub arrangement: Arrangement,
    /// The messages the user was already told could not be shown, so that they are not told
    /// again in every session. Ids only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unshown: Vec<(ConvId, MsgId)>,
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
        let messages: Vec<CachedMessages> = self
            .cached_windows()
            .filter_map(|(id, window)| CachedMessages::newest(id, window, per_conversation))
            .take(MAX_CACHED_CONVERSATIONS)
            .collect();
        let unencrypted = messages
            .iter()
            .flat_map(|c| &c.messages)
            .filter(|m| self.unencrypted.contains(&m.server_id))
            .map(|m| m.server_id.clone())
            .collect();
        let mut snapshot = self.snapshot_with(messages)?;
        snapshot.unencrypted = unencrypted;
        Some(snapshot)
    }

    /// The loaded windows in chat-list order, which is the order a snapshot keeps them in.
    pub fn cached_windows(&self) -> impl Iterator<Item = (&ConvId, &MessageWindow)> {
        self.order
            .iter()
            .filter_map(|id| Some((id, self.windows.get(id)?)))
    }

    /// [`Self::snapshot`] with `messages` as its messages part.
    pub fn snapshot_with<M>(&self, messages: M) -> Option<Snapshot<M>> {
        // An expired session's account counts until the next login: its chats stay cached.
        let account = self.account().or(self.kept_account.as_ref())?.clone();
        let mut profiles: Vec<Profile> = self.profiles.values().cloned().collect();
        profiles.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let mut mentions: Vec<ConvId> = self.list.mentions.iter().cloned().collect();
        mentions.sort();
        Some(Snapshot {
            version: SNAPSHOT_VERSION,
            account,
            profiles,
            conversations: self.conversations().cloned().collect(),
            messages,
            mentions,
            // [`Self::snapshot`] sets it: only it knows what `messages` holds.
            unencrypted: Vec::new(),
            segments: self.segments.clone(),
            starred: self.stars.items().to_vec(),
            notices: self.notices.saved(),
            organizer: self.organizer.clone(),
            arrangement: self.arrangement.clone(),
            unshown: self.announced(),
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
        self.restore_organizer(snapshot.organizer);
        self.restore_arrangement(snapshot.arrangement);
        // Before the messages: a cached one that panics again is not news.
        self.restore_announced(snapshot.unshown);
        self.restore_vanish(snapshot.vanish);
        self.mark_unencrypted(snapshot.unencrypted);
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
            let conv = &cached.conv;
            self.windows
                .entry(conv.clone())
                .or_default()
                .reserve(cached.messages.len());
            // What a panic would put back is the same for the whole conversation: cached
            // messages are not news. Copying it for each was a fifth of the start.
            let mut before = None;
            for message in cached.messages {
                match &mut before {
                    None => before = Some(self.before(conv, &message)),
                    Some(before) => self.held_before(conv, &message, before),
                }
                let Some(before) = &before else {
                    continue;
                };
                let kept = message.clone();
                let added = self.caught(conv, before, |s| {
                    s.ingest(conv, message, false);
                    super::messaging::panic_seam(s.windows.get(conv), &kept.server_id);
                });
                if added.is_none() {
                    self.drop_half_added(conv, &kept.server_id, before);
                    self.reject(Rejected::Live {
                        conv: conv.clone(),
                        message: Box::new(kept),
                    });
                }
            }
            self.prune_window(&cached.conv);
            // More history may exist. The first open fetches the fresh page and its cursor,
            // unless the server's chat list turns out to end at the cached newest message
            // (`restored_tip`, see `State::verify_restored_windows`).
            let window = self.windows.entry(cached.conv).or_default();
            // A window the server has answered for keeps what it was told (a cache taken in
            // late, once its key arrived).
            if window.requested {
                continue;
            }
            window.has_older = true;
            window.saved_floor = floor;
            window.restored_tip = window.newest_server_ts();
        }
        self.mark_changed();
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

    /// The part of [`Self::snapshot`] that belongs to no single conversation, for a cache that
    /// stores each conversation on its own: profiles, conversations, messages, mentions and
    /// segments are empty, and `vanish` has the ttl of those messages only that no window of a
    /// listed conversation holds ([`Self::cached_ttls`] has the others).
    pub fn cache_head(&self) -> Option<Snapshot<()>> {
        let account = self.account().or(self.kept_account.as_ref())?.clone();
        let mut vanish = self.vanish.snapshot();
        if self.vanish.any_message() {
            // A window of no listed conversation is stored nowhere else.
            let (listed, unlisted): (Vec<_>, Vec<_>) = self
                .windows
                .iter()
                .partition(|(conv, _)| self.conversations.contains_key(*conv));
            let held: HashSet<&MsgId> = listed
                .into_iter()
                .flat_map(|(_, window)| window.iter())
                .filter_map(|m| m.server_id.as_ref())
                .collect();
            vanish.messages.retain(|(id, _)| !held.contains(id));
            for (_, window) in unlisted {
                vanish.messages.extend(self.cached_ttls(window));
            }
            // Stable: what was remembered by id wins, as in a full snapshot.
            vanish.messages.sort_by(|a, b| a.0.cmp(&b.0));
            vanish.messages.dedup_by(|a, b| a.0 == b.0);
        }
        Some(Snapshot {
            version: SNAPSHOT_VERSION,
            account,
            profiles: Vec::new(),
            conversations: Vec::new(),
            messages: (),
            mentions: Vec::new(),
            unencrypted: Vec::new(),
            segments: SegmentLog::default(),
            starred: self.stars.items().to_vec(),
            notices: self.notices.saved(),
            organizer: self.organizer.clone(),
            arrangement: self.arrangement.clone(),
            unshown: self.announced(),
            vanish,
            hidden: self.hidden_snapshot(),
        })
    }

    /// The names a snapshot keeps, in no order.
    pub fn cached_profiles(&self) -> impl ExactSizeIterator<Item = &Profile> {
        self.profiles.values()
    }

    /// Stays the same while [`Self::cached_profiles`] holds the same.
    pub fn profiles_rev(&self) -> u64 {
        super::revised::Revised::rev(&self.profiles)
    }

    /// Whether `conv` has an unread message that mentions the account.
    pub fn cached_mention(&self, conv: &ConvId) -> bool {
        self.list.mentions.contains(conv)
    }

    /// The verified stretches of `conv`'s history.
    pub fn cached_segment(&self, conv: &ConvId) -> Option<&CloudSegment> {
        self.segments.get(conv)
    }

    /// The ttl of the disappearing messages in `window`, by message id.
    pub fn cached_ttls(&self, window: &MessageWindow) -> Vec<(MsgId, i64)> {
        if !self.vanish.any_message() {
            return Vec::new();
        }
        let mut ttls: Vec<(MsgId, i64)> = window
            .iter()
            .filter_map(|m| {
                let ttl = self.message_ttl(m);
                Some((m.server_id.clone()?, ttl)).filter(|(_, ttl)| *ttl > 0)
            })
            .collect();
        ttls.sort();
        ttls
    }

    /// The messages in `window` marked as not encrypted, oldest first.
    pub fn cached_unencrypted(&self, window: &MessageWindow) -> Vec<MsgId> {
        if self.unencrypted.is_empty() {
            return Vec::new();
        }
        window
            .iter()
            .filter_map(|m| m.server_id.as_ref())
            .filter(|id| self.unencrypted.contains(*id))
            .cloned()
            .collect()
    }

    /// The conversations in which messages have disappeared, been recalled or been deleted
    /// since the account's data was loaded: no stored copy of what they held may stay.
    pub fn expired_in(&self) -> impl ExactSizeIterator<Item = &ConvId> {
        self.expired_in.iter()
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

    /// Has `listener` called whenever [`Self::changes`] moves, so that a writer can sleep until
    /// then. It runs inside the change, with the state borrowed: it may only signal. One
    /// listener at a time.
    pub fn on_change(&mut self, listener: Arc<dyn Fn() + Send + Sync>) {
        self.listener = Some(listener);
    }

    /// Counts the changes worth keeping: what is worked out from them is stale when it moves.
    pub fn change_count(&self) -> u64 {
        self.changes
    }

    pub(super) fn mark_changed(&mut self) {
        self.changes += 1;
        self.wake_writer();
    }

    /// Calls the listener of [`Self::on_change`].
    pub(super) fn wake_writer(&self) {
        if let Some(listener) = &self.listener {
            listener();
        }
    }
}
