//! The loaded slice of one conversation's history.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::domain::Message;
use crate::ids::{LocalId, MsgId, Timestamp};

/// How far apart (ms) the client's own line for a finished call and the server's call log can
/// be and still be the same call: the two are stamped by different clocks, the server's after
/// the call has been logged.
pub(crate) const CALL_LINE_WINDOW_MS: i64 = 120_000;

/// Order key: time first, then the model's insertion counter for ties.
type OrderKey = (Timestamp, u64);

/// Messages of one conversation in time order, with lookups by row uid, server id and local id.
#[derive(Clone, Default)]
pub struct MessageWindow {
    items: BTreeMap<OrderKey, Message>,
    by_uid: HashMap<u64, OrderKey>,
    by_server: HashMap<MsgId, u64>,
    by_local: HashMap<LocalId, u64>,
    pub(crate) has_older: bool,
    /// Older messages the user paged back to, held above [`crate::MAX_WINDOW_MESSAGES`] until
    /// the conversation is left.
    pub(crate) extra: usize,
    pub(crate) loading_older: bool,
    pub(crate) requested: bool,
    /// Set when the window was restored from the cache: the time of its newest server
    /// message. If the chat list the server then sends ends at the same message, the cached
    /// page is current and opening the conversation needs no history request (the PC client
    /// reads the same page from its local store, `MessageCache.getLastMessagesAndLoadVerify`).
    pub(crate) restored_tip: Option<Timestamp>,
    /// Set when the window was restored from a full cache: the time of the oldest message kept.
    /// Anything older that arrives again was saved, and counted, before.
    pub(crate) saved_floor: Option<Timestamp>,
    pub(crate) rev: u64,
    /// See [`Self::stamp`].
    stamp: u64,
    pub(crate) notice: Option<String>,
    /// The server ids [`Self::forget_oldest`] let go, hashed, and whether each was ours.
    forgotten: std::collections::VecDeque<(u64, bool)>,
    /// How old the oldest message was before [`Self::forget_oldest`] first took some: down to
    /// there the history on this device has what was here.
    pub(crate) trimmed_to: Option<Timestamp>,
    /// Changes not known to be in that history yet: their number in the history's log and the
    /// row they changed.
    unsaved: Vec<(u64, u64)>,
}

zalo_redact::redacted_debug!(struct MessageWindow { has_older, loading_older, requested, restored_tip, rev });

impl MessageWindow {
    /// Messages, oldest first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Message> + ExactSizeIterator {
        self.items.values()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The server has messages older than the oldest loaded one.
    pub fn has_older(&self) -> bool {
        self.has_older
    }

    /// Why history cannot be loaded, if it cannot (shown where older messages would be).
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// A request for older history is in flight.
    pub fn is_loading_older(&self) -> bool {
        self.loading_older
    }

    /// Bumped on every change in this window (insert, reconcile, status, reaction).
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Identifies the messages held: a number no other set of messages of this process has had,
    /// unlike [`Self::rev`], which starts over when a window is dropped and made again. Equal
    /// stamps mean equal messages, so what was built from them (the chat cache) is still right.
    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    pub fn last(&self) -> Option<&Message> {
        self.items.values().next_back()
    }

    pub fn by_uid(&self, uid: u64) -> Option<&Message> {
        self.by_uid.get(&uid).and_then(|k| self.items.get(k))
    }

    pub fn by_server_id(&self, id: &MsgId) -> Option<&Message> {
        self.by_server.get(id).and_then(|uid| self.by_uid(*uid))
    }

    pub fn by_local_id(&self, id: LocalId) -> Option<&Message> {
        self.by_local.get(&id).and_then(|uid| self.by_uid(*uid))
    }

    /// The oldest message the server knows, used as the cursor for older pages. System notices
    /// are skipped: those made from group events carry a local id the server does not know.
    pub fn oldest_server_id(&self) -> Option<&MsgId> {
        self.items.values().find_map(cursor_id)
    }

    /// The time of [`Self::newest_server_id`]'s message.
    pub(crate) fn newest_server_ts(&self) -> Option<Timestamp> {
        self.items
            .values()
            .rev()
            .find(|m| cursor_id(m).is_some())
            .map(|m| m.ts)
    }

    /// The newest message the server knows, used for read receipts (notices skipped).
    pub fn newest_server_id(&self) -> Option<&MsgId> {
        self.items.values().rev().find_map(cursor_id)
    }

    /// The row of a call line made by the same call as one at `ts` that went the same way
    /// (`outgoing`): a call line within [`CALL_LINE_WINDOW_MS`] of `ts` that has a server id
    /// (`on_server`) or has not (the line the client wrote when the call ended).
    pub(crate) fn call_line_near(
        &self,
        outgoing: bool,
        ts: Timestamp,
        on_server: bool,
    ) -> Option<u64> {
        let from = (Timestamp(ts.0.saturating_sub(CALL_LINE_WINDOW_MS)), 0);
        let to = (
            Timestamp(ts.0.saturating_add(CALL_LINE_WINDOW_MS)),
            u64::MAX,
        );
        self.items.range(from..=to).find_map(|(_, m)| {
            (matches!(m.body, crate::domain::MessageBody::Call(_))
                && m.outgoing == outgoing
                && m.server_id.is_some() == on_server)
                .then_some(m.uid)
        })
    }

    pub(crate) fn uid_for_server(&self, id: &MsgId) -> Option<u64> {
        self.by_server.get(id).copied()
    }

    pub(crate) fn uid_for_local(&self, id: LocalId) -> Option<u64> {
        self.by_local.get(&id).copied()
    }

    /// Room for `n` messages more: growing the maps one by one hashes everything again.
    pub(crate) fn reserve(&mut self, n: usize) {
        self.by_uid.reserve(n);
        self.by_server.reserve(n);
    }

    pub(crate) fn insert(&mut self, message: Message) {
        let key = (message.ts, message.uid);
        self.by_uid.insert(message.uid, key);
        if let Some(id) = &message.server_id {
            self.by_server.insert(id.clone(), message.uid);
        }
        if let Some(id) = message.local_id {
            self.by_local.insert(id, message.uid);
        }
        self.items.insert(key, message);
        self.changed();
    }

    /// Gives our unsent message `from` the id `to`. Another one with `from` keeps it.
    pub(crate) fn rekey_local(&mut self, from: LocalId, to: LocalId) {
        let Some(&uid) = self.by_local.get(&from) else {
            return;
        };
        let Some(&key) = self.by_uid.get(&uid) else {
            return;
        };
        match self.items.get_mut(&key) {
            Some(m) if m.server_id.is_none() => m.local_id = Some(to),
            _ => return,
        }
        self.by_local.remove(&from);
        self.by_local.insert(to, uid);
        if let Some(other) = self.items.values().rev().find(|m| m.local_id == Some(from)) {
            self.by_local.insert(from, other.uid);
        }
        self.changed();
    }

    pub(crate) fn remove(&mut self, uid: u64) -> Option<Message> {
        let key = *self.by_uid.get(&uid)?;
        let message = self.items.remove(&key)?;
        self.unindex(&message);
        self.changed();
        Some(message)
    }

    /// The messages changed.
    fn changed(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.stamp = NEXT.fetch_add(1, Ordering::Relaxed);
        self.rev += 1;
    }

    fn unindex(&mut self, message: &Message) {
        self.by_uid.remove(&message.uid);
        if let Some(id) = &message.server_id {
            self.by_server.remove(id);
        }
        if let Some(id) = message.local_id {
            self.by_local.remove(&id);
        }
    }

    /// Drops the oldest rows until at most `max` remain. Returns how many were dropped.
    ///
    /// The retained slice is always the newest one (that is what the chat shows and what a
    /// [`crate::Snapshot`] writes), so messages still on the server but no longer in memory are
    /// older than everything left. `has_older` therefore stays `true`: history above the
    /// retained slice is still pageable. The trade-off is that paging up past the cap reloads
    /// rows that are then evicted again; the cap bounds memory, not the reachable history.
    pub(crate) fn trim_oldest(&mut self, max: usize) -> usize {
        let before = self.items.len();
        while self.items.len() > max {
            let Some((_, message)) = self.items.pop_first() else {
                break;
            };
            self.unindex(&message);
        }
        let dropped = before - self.items.len();
        if dropped > 0 {
            self.has_older = true;
            self.changed();
        }
        dropped
    }

    /// [`Self::trim_oldest`] by `n` messages, remembering their ids. Returns how many went.
    pub(crate) fn forget_oldest(&mut self, n: usize) -> usize {
        let ids: Vec<(u64, bool)> = self
            .items
            .values()
            .take(n)
            .filter_map(|m| Some((hashed(m.server_id.as_ref()?), m.outgoing)))
            .collect();
        self.forgotten.extend(ids);
        // As far back as a full window reaches.
        let over = self
            .forgotten
            .len()
            .saturating_sub(crate::MAX_WINDOW_MESSAGES);
        self.forgotten.drain(..over);
        let oldest = self.iter().next().map(|m| m.ts);
        self.trimmed_to = self.trimmed_to.into_iter().chain(oldest).min();
        self.trim_oldest(self.items.len().saturating_sub(n))
    }

    /// Whether `id` was held until [`Self::forget_oldest`], and if so whether it was ours.
    pub(crate) fn forgot(&self, id: &MsgId) -> Option<bool> {
        if self.forgotten.is_empty() {
            return None;
        }
        let hash = hashed(id);
        self.forgotten
            .iter()
            .find(|(h, _)| *h == hash)
            .map(|(_, ours)| *ours)
    }

    /// The row `uid` changed as the `n`th entry of the history's log, of which everything up
    /// to `written` is on the disk.
    pub(crate) fn note_unsaved(&mut self, n: u64, uid: u64, written: u64) {
        self.unsaved.retain(|(n, _)| *n > written);
        self.unsaved.push((n, uid));
    }

    /// The rows with a change after `written`.
    pub(crate) fn unsaved(&self, written: u64) -> std::collections::HashSet<u64> {
        let newer = self.unsaved.iter().filter(|(n, _)| *n > written);
        newer.map(|(_, uid)| *uid).collect()
    }

    /// The log lost what it held after `written`: those changes will never be on the disk.
    pub(crate) fn lose_unsaved(&mut self, written: u64) {
        for (n, _) in &mut self.unsaved {
            if *n > written {
                *n = u64::MAX;
            }
        }
    }

    /// Changes one message in place. The closure may change `ts` and `server_id`; the indexes
    /// follow. Bumps the message's and the window's `rev`.
    pub(crate) fn update(&mut self, uid: u64, f: impl FnOnce(&mut Message)) -> Option<&Message> {
        let mut message = self.remove(uid)?;
        f(&mut message);
        message.rev += 1;
        self.insert(message);
        self.by_uid(uid)
    }
}

fn hashed(id: &MsgId) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(id)
}

/// The server id of `m` as a paging or read cursor; `None` for system notices.
fn cursor_id(m: &Message) -> Option<&MsgId> {
    if matches!(m.body, crate::domain::MessageBody::Notice(_)) {
        None
    } else {
        m.server_id.as_ref()
    }
}
