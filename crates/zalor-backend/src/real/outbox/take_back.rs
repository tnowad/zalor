//! What the user takes back (and what Zalo stops) is shown as done only once the disk says so,
//! or a quit or kill would bring it back and send it. The write runs on a thread of its own,
//! so that a slow disk holds up neither the runtime nor the queue's lock. Until it ends:
//!
//! - a message leaving the queue is left out of what is written and shows as being deleted;
//! - one that is only stopped or held is already so, and still shows as it was before.
//!
//! A write that fails is said, what was to leave stays and is held, and it is tried again.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::time::Instant;
use zalor_model::outbox::OutboxState;
use zalor_model::{ClientEvent, LocalId};
use zalor_ui::EventSink;

use super::{Inner, Outbox, hold, rows};
use crate::real::files::Fence;
use crate::real::stores::outbox_store::{self as store, Item, Saved};

/// Until a write that failed is tried again.
const AGAIN: Duration = Duration::from_secs(2);

/// Take-backs being written now, in this process: quitting waits for them.
static PENDING: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn taking_back() -> bool {
    PENDING.load(Ordering::SeqCst) > 0
}

pub(super) struct Pending;

impl Pending {
    pub(super) fn begin() -> Self {
        PENDING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        PENDING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What one take-back waits to say.
pub(super) struct TakeBack {
    ticket: u64,
    /// The ids leaving the queue with it.
    leaving: Vec<u64>,
    /// The items (by first id) that show as before until it is written.
    frozen: Vec<u64>,
    /// What the model is told once the disk has it.
    then: Vec<ClientEvent>,
}

/// One write of the queue, under the writer's lock.
pub(super) fn write(
    root: &Path,
    uid: &str,
    items: &[Item],
    ticket: u64,
    doubt: &AtomicU64,
    unwritten: &AtomicBool,
) {
    let written = store::save(root, uid, items);
    unwritten.store(!written, Ordering::SeqCst);
    if !written {
        store::mark_dirty(root, uid);
    } else if ticket >= doubt.load(Ordering::SeqCst) {
        // An older snapshot than the last take-back would not clear its mark.
        store::mark_clean(root, uid);
    }
}

fn first(item: &Item) -> u64 {
    item.ids.first().copied().unwrap_or_default()
}

/// `item` without the ids of `gone`; `None` when nothing of it stays.
fn without(mut item: Item, gone: impl Fn(u64) -> bool) -> Option<Item> {
    for id in item.ids.clone() {
        if gone(id) {
            item.payload = rows::without(&item.payload, id);
        }
    }
    item.ids.retain(|&id| !gone(id));
    (!item.ids.is_empty()).then_some(item)
}

impl Inner {
    /// The queue as it is to be on disk: without what is leaving.
    pub(super) fn to_disk(&self) -> Vec<Item> {
        if self.leaving.is_empty() {
            return self.items.clone();
        }
        let kept = |item: &Item| without(item.clone(), |id| self.leaving.contains(&id));
        self.items.iter().filter_map(kept).collect()
    }

    pub(super) fn is_leaving(&self, item: &Item) -> bool {
        item.ids.iter().any(|id| self.leaving.contains(id))
    }

    /// Whether `item` leaves the queue altogether.
    pub(super) fn is_gone(&self, item: &Item) -> bool {
        item.ids.iter().all(|id| self.leaving.contains(id))
    }

    /// Before `item` is stopped or held: what it shows as until that is written.
    pub(super) fn freeze(&mut self, key: u64, state: Saved) {
        self.before.entry(key).or_insert(state);
    }

    pub(super) fn entry(&self, item: &Item) -> zalor_model::outbox::OutboxEntry {
        let mut entry = match self.before.get(&first(item)) {
            Some(state) => rows::entry(&Item {
                state: state.clone(),
                ..item.clone()
            }),
            None => rows::entry(item),
        };
        if self.is_leaving(item) {
            entry.state = OutboxState::Deleting;
        }
        entry
    }
}

impl Outbox {
    /// Writes the queue without `leaving`, marked first, and says `then` and shows the change
    /// once that is on disk. `frozen` are the items that show as before until then.
    pub(super) fn take_back_write(
        self: &Arc<Self>,
        inner: &mut Inner,
        leaving: Vec<u64>,
        frozen: Vec<u64>,
        then: Vec<ClientEvent>,
        events: &EventSink,
        fence: &Fence,
    ) {
        inner.leaving.extend(&leaving);
        let ticket = self.writer.ticket();
        self.doubt.fetch_max(ticket, Ordering::SeqCst);
        inner.taking.push(TakeBack {
            ticket,
            leaving,
            frozen,
            then,
        });
        let Some(root) = self.root.clone() else {
            self.written(inner, ticket, true, events, fence);
            return;
        };
        let items = inner.to_disk();
        let (queue, events, fence) = (self.clone(), events.clone(), fence.clone());
        let pending = Pending::begin();
        std::thread::spawn(move || {
            // Before waiting behind a write under way: a kill now must not leave the old queue
            // to be sent.
            if !queue.writer.is_closing() {
                store::mark_dirty(&root, &queue.uid);
            }
            if !queue.write_now(&root, ticket, &items) {
                // A newer write went first, maybe before the mark: written once more, so
                // that the mark goes. A closed writer leaves it, for the next start to ask.
                let (ticket, items) = {
                    let inner = queue.lock();
                    (queue.writer.ticket(), inner.to_disk())
                };
                if !queue.write_now(&root, ticket, &items) && queue.writer.is_closed() {
                    drop(pending);
                    return;
                }
            }
            let ok = !queue.unwritten.load(Ordering::SeqCst);
            let gone = queue.written(&mut queue.lock(), ticket, ok, &events, &fence);
            for id in gone {
                store::remove_copies(&root, &queue.uid, id);
            }
            drop(pending);
        });
    }

    /// Writes `items` unless a newer snapshot was written or the writer is closed.
    fn write_now(&self, root: &Path, ticket: u64, items: &[Item]) -> bool {
        let mut ran = false;
        self.writer.run(ticket, || {
            ran = true;
            write(root, &self.uid, items, ticket, &self.doubt, &self.unwritten);
        });
        ran
    }

    /// The disk has (`ok`) or could not take what was asked up to `ticket`. Returns the ids
    /// that left the queue.
    fn written(
        &self,
        inner: &mut Inner,
        ticket: u64,
        ok: bool,
        events: &EventSink,
        fence: &Fence,
    ) -> Vec<u64> {
        let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut inner.taking)
            .into_iter()
            .partition(|t| t.ticket <= ticket);
        inner.taking = waiting;
        if done.is_empty() {
            return Vec::new();
        }
        let tell = |event: ClientEvent| {
            fence.send(|| crate::real::emit_to(events, event));
        };
        let mut gone = Vec::new();
        let mut then = Vec::new();
        for take in done {
            for key in take.frozen {
                inner.before.remove(&key);
            }
            for &id in &take.leaving {
                inner.leaving.remove(&id);
                if !ok && let Some(at) = inner.find(id) {
                    hold(&mut inner.items[at]);
                }
            }
            if ok {
                gone.extend(take.leaving);
                then.extend(take.then);
            }
        }
        if ok {
            inner.retry = None;
            inner.items = std::mem::take(&mut inner.items)
                .into_iter()
                .filter_map(|item| without(item, |id| gone.contains(&id)))
                .collect();
        } else if inner.retry.replace(Instant::now() + AGAIN).is_none() {
            // Said once, however often it is tried.
            tell(ClientEvent::OutboxNotSaved);
        }
        then.into_iter().for_each(tell);
        inner.drop_applied(ok);
        super::announce(inner, events, fence);
        self.wake.notify_one();
        gone
    }

    /// Deletes the queued message of `local_id`, or hands its text back to be written again
    /// (`edit`), and says which of it happened, once the disk has it.
    pub(super) fn take_back(
        self: &Arc<Self>,
        inner: &mut Inner,
        local_id: LocalId,
        edit: bool,
        events: &EventSink,
        fence: &Fence,
    ) {
        let found = inner
            .find(local_id.0)
            .filter(|&at| inner.items[at].state != Saved::Sending);
        let done = found.is_some();
        let event = if edit {
            ClientEvent::OutboxTaken {
                local_id,
                taken: done,
            }
        } else {
            ClientEvent::OutboxRemoved {
                local_id,
                removed: done,
            }
        };
        match found {
            // Asked twice: it is on its way out already.
            Some(at) if inner.is_gone(&inner.items[at]) => {}
            Some(at) => {
                let ids = inner.items[at].ids.clone();
                self.take_back_write(inner, ids, Vec::new(), vec![event], events, fence);
                super::announce(inner, events, fence);
            }
            None => fence.send(|| crate::real::emit_to(events, event)),
        }
    }

    /// Writes again after a write that failed, once it is time. Returns when to look again.
    pub(super) fn try_write_again(
        self: &Arc<Self>,
        inner: &mut Inner,
        events: &EventSink,
        fence: &Fence,
    ) -> Option<Instant> {
        let at = inner.retry?;
        if at > Instant::now() {
            return Some(at);
        }
        // Not the first failure any more: `written` says nothing while this is set.
        inner.retry = Some(Instant::now() + AGAIN);
        self.take_back_write(inner, Vec::new(), Vec::new(), Vec::new(), events, fence);
        inner.retry
    }
}
