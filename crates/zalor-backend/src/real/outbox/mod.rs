//! The outbox: every message the user sends is queued here, kept on disk
//! ([`super::stores::outbox_store`]) before it goes, and dropped once the server has it.
//!
//! - **Order.** The queue goes first in, first out. A conversation never has two sends running;
//!   what had to wait goes one at a time, [`Limits::gap`] apart.
//! - **Never twice.** A send is repeated by itself only when it certainly did not reach the
//!   server (no connection could be made). Where the answer was lost ([`classify`]), and for a
//!   send that was running when zalor stopped, the message stays *unconfirmed*: its echo (the
//!   `clientId`, which is the message's local id) or a group's newest history page settles it,
//!   and otherwise only the user sends it again.
//! - **Not too late.** What waited longer than [`Limits::max_wait`] is held until the user says
//!   so.
//! - **Encryption.** A message written in a chat known as encrypted never goes without.
//!
//! The model is told the whole queue on every change ([`ClientEvent::Outbox`]).

pub(super) mod classify;
mod copies;
mod pump;
mod rows;

use crate::lock_order::{self, Rank, Ranked};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;
use zalo_client::Transport;
use zalor_model::outbox::{OutboxCommand, OutboxState};
use zalor_model::{AdminEvent, ClientEvent, ConvId, LocalId, MsgId};
use zalor_ui::EventSink;

use classify::{Kind, Noted, Outcome};
#[cfg(test)]
pub(super) use pump::CAPTION_GATE;
pub(super) use pump::{intercept, send_caption, start};

use super::attach::Attachments;
use super::e2ee::trust::STATE_UNKNOWN;
use super::files::Fence;
use super::stores::list_store::Writer;
use super::stores::outbox_store::{self as store, Item, Payload, Saved};
use super::{Live, map};
use zalo_client::at_rest::kept;

/// Take-backs being written now, in this process: quitting waits for them.
static PENDING: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn taking_back() -> bool {
    PENDING.load(Ordering::SeqCst) > 0
}

struct Pending;

impl Pending {
    fn begin() -> Self {
        PENDING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        PENDING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One write of the queue, under the writer's lock.
fn write(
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

/// Messages the queue holds at most; further ones are refused.
const MAX_QUEUED: usize = 200;
/// Why a queued message is refused when the chat lost its encryption.
const WAS_ENCRYPTED: &str = "outbox.reason_was_encrypted";
/// Why the queue takes no more.
const FULL: &str = "outbox.reason_full";
/// Why a queued file cannot go.
const FILE_GONE: &str = "outbox.reason_file_gone";
/// Why a waiting message is not sent by itself any more.
const LEFT: &str = "outbox.reason_left";
const CHAT_DELETED: &str = "outbox.reason_chat_deleted";
const BLOCKED: &str = "outbox.reason_blocked";
const QUOTE_RECALLED: &str = "outbox.reason_quote_recalled";
/// What an upload says when the server accepted it but gave no id.
pub(super) const NO_MESSAGE_ID: &str = "the server returned no message id";
/// How far the wall clock may be behind the time a message started waiting.
const CLOCK_SLACK_MS: i64 = 5 * 60 * 1000;

/// How the queue paces itself.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Waiting longer than this, a message is only sent when the user says so.
    pub max_wait: Duration,
    /// Between two sends of what had to wait.
    pub gap: Duration,
    /// Waits before the next try of a send that never reached the server (the last repeats).
    pub retry: Vec<Duration>,
    /// How long after a lost answer a group's history is looked at for the message.
    pub check_after: Duration,
    /// For the disappearing time of a chat.
    pub ttl: crate::real::vanish::Waits,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_wait: Duration::from_hours(1),
            gap: Duration::from_millis(1500),
            retry: [5, 15, 60, 300].map(Duration::from_secs).to_vec(),
            check_after: Duration::from_secs(10),
            ttl: crate::real::vanish::Waits::default(),
        }
    }
}

#[derive(Default)]
struct Inner {
    items: Vec<Item>,
    online: bool,
    /// Items being sent now (by their first id): which try, and what it has reported so far.
    running: HashMap<u64, (u64, Option<Outcome>)>,
    /// The number of the last try.
    sends: u64,
    /// Items whose files are being copied: not sent yet.
    preparing: HashSet<u64>,
    /// Tries that did not reach the server, and when the next may be made.
    tries: HashMap<u64, (usize, Instant)>,
    /// Items whose chat's disappearing time is being waited for.
    asking: HashSet<u64>,
    /// Items that have waited for it, on the connection with this mark.
    waited: HashMap<u64, u64>,
    last_backlog: Option<Instant>,
    /// Lost answers of group texts to look for, and when.
    check: HashMap<u64, Instant>,
    /// zalo-client's error of a send, by local id, until its failure is reported.
    noted: HashMap<u64, Noted>,
}

impl Inner {
    fn find(&self, local_id: u64) -> Option<usize> {
        self.items.iter().position(|i| i.ids.contains(&local_id))
    }

    fn by_key(&mut self, key: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.ids.first() == Some(&key))
    }
}

/// What waits is sent only when the user says so: also what waits for the key store, which
/// would otherwise go when that opens.
///
/// No wildcard here or in [`Outbox::stop_chat`]: a new state from which a message goes by
/// itself has to be named in both.
fn hold_waiting(inner: &mut Inner) {
    inner.items.iter_mut().for_each(hold);
}

/// `item` goes only when the user says so, if it would have gone by itself.
fn hold(item: &mut Item) {
    match item.state {
        Saved::Waiting | Saved::AskTime(_) => item.state = Saved::Held,
        Saved::Sending => {
            item.or_else.get_or_insert(Saved::Held);
        }
        Saved::Failed(ref why) if why == STATE_UNKNOWN => item.state = Saved::Held,
        Saved::Held | Saved::Unconfirmed | Saved::Failed(_) => {}
    }
}

fn not_saved(events: &EventSink, fence: &Fence) {
    fence.send(|| super::emit_to(events, ClientEvent::OutboxNotSaved));
}

/// Whether `item` waits for the key store, and goes by itself once that opens.
fn waits_for_store(item: &Item) -> bool {
    matches!(&item.state, Saved::Failed(why) if why == STATE_UNKNOWN)
}

/// Tells the model the queue. Called with the lock held, so that what it is told never goes
/// back in time; `fence` keeps a signed-out account quiet.
fn announce(inner: &Inner, events: &EventSink, fence: &Fence) {
    let entries = inner.items.iter().map(rows::entry).collect();
    fence.send(|| super::emit_to(events, ClientEvent::Outbox(entries)));
}

/// The queue of one sign-in.
pub(super) struct Outbox {
    inner: Mutex<Inner>,
    wake: Notify,
    /// A message came to wait for the key store, or the user asked to send again
    /// (`e2ee::watch`).
    pub(super) held_back: Notify,
    pub(super) try_now: Notify,
    writer: Writer,
    root: Option<PathBuf>,
    uid: String,
    limits: Limits,
    /// The last write of the queue failed: nothing is sent on the strength of it.
    unwritten: Arc<AtomicBool>,
    /// The ticket of the last take-back: an older write does not clear its mark.
    doubt: Arc<AtomicU64>,
    /// Keeps other processes off this queue while it is used.
    held: Option<Arc<File>>,
}

impl Outbox {
    /// The queue of `uid` as stored: a send that was running has lost its answer, and what is
    /// still waiting goes in turn.
    pub(super) fn open(
        root: Option<PathBuf>,
        uid: &str,
        limits: Limits,
        check_at: Instant,
    ) -> Self {
        // Without the lock another process sends the stored queue: this one keeps only its
        // own messages, and writes none of them.
        let lock = root.as_deref().and_then(|r| store::lock(r, uid));
        if root.is_some() && lock.is_none() {
            log::warn!("another process has the outbox of this account");
        }
        let mut root = root.filter(|_| lock.is_some());
        let stored = root.as_deref().map(|r| store::read(r, uid));
        let readable = !matches!(stored, Some(Err(())));
        let mut items = stored.and_then(Result::ok).unwrap_or_default();
        let mut check = HashMap::new();
        for item in &mut items {
            item.backlog = true;
            if item.state == Saved::Sending {
                item.state = Saved::Unconfirmed;
            }
            if item.state == Saved::Unconfirmed
                && let Some(&id) = item.ids.first()
            {
                check.insert(id, check_at);
            }
        }
        let doubtful = root.as_deref().is_some_and(|r| store::is_dirty(r, uid));
        if readable
            && let Some(root) = &root
            && !store::unread(root, uid)
        {
            store::sweep(root, uid, &items);
            // A queue still plain does not wait for its next change to be sealed.
            if zalo_client::at_rest::key(root, uid).is_some()
                && store::path(root, uid).is_some_and(|p| p.exists())
            {
                store::save(root, uid, &items);
            }
            store::seal_copies(root, uid, &items);
        }
        // A file that cannot even be set aside is left as it is.
        if !readable
            && root
                .as_deref()
                .and_then(|r| store::path(r, uid))
                .is_some_and(|p| p.exists() || kept::sealed_path(&p).exists())
        {
            root = None;
        }
        let mut inner = Inner {
            items,
            check,
            ..Inner::default()
        };
        // Something may have been taken back that the disk does not know of: the user says.
        if doubtful {
            hold_waiting(&mut inner);
        }
        Self {
            inner: Mutex::new(inner),
            wake: Notify::new(),
            held_back: Notify::new(),
            try_now: Notify::new(),
            writer: Writer::default(),
            root,
            uid: uid.to_owned(),
            limits,
            unwritten: Arc::default(),
            doubt: Arc::default(),
            held: lock,
        }
    }

    /// Whether this process holds the account's lock: `false` while another one has it.
    pub(super) fn owns_account(&self) -> bool {
        self.held.is_some()
    }

    fn lock(&self) -> Ranked<MutexGuard<'_, Inner>> {
        lock_order::ranked(Rank::Queue, || {
            self.inner.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }

    /// Takes in the queue that was behind a lock at sign-in, now that the key is there: what
    /// waited in it is held for the user to send. Written before anything else is.
    pub(super) fn recover(&self, events: &EventSink, fence: &Fence) {
        let Some(root) = &self.root else {
            return;
        };
        let mut inner = self.lock();
        let Some(sealed) = store::behind(root, &self.uid) else {
            return;
        };
        let mut older: Vec<Item> = sealed
            .into_iter()
            .filter(|old| inner.items.iter().all(|i| i.ids != old.ids))
            .collect();
        for item in &mut older {
            item.backlog = true;
            match item.state {
                Saved::Waiting => item.state = Saved::Held,
                Saved::Sending => item.state = Saved::Unconfirmed,
                _ => {}
            }
        }
        inner.items.splice(0..0, older);
        // An older write still under way is dropped for this one.
        let ticket = self.writer.ticket();
        self.writer.run(ticket, || {
            store::seen(root, &self.uid);
            write(
                root,
                &self.uid,
                &inner.items,
                ticket,
                &self.doubt,
                &self.unwritten,
            );
        });
        announce(&inner, events, fence);
    }

    /// Whether what was last written of the queue is on disk, and may still be written.
    fn is_written(&self) -> bool {
        !self.unwritten.load(Ordering::SeqCst) && !self.writer.is_closed()
    }

    /// The disappearing times the user chose, as kept, and where they are written: nowhere
    /// while another process has the account.
    pub(super) fn choices(&self) -> (store::Choices, Option<PathBuf>) {
        let kept = self.root.as_deref();
        let kept = kept.map(|r| store::read_choices(r, &self.uid));
        (kept.unwrap_or_default(), self.root.clone())
    }

    /// Takes note of the error of the send of `local_id`, ahead of its failure event.
    pub(super) fn note(&self, local_id: u64, error: &zalo_client::Error) {
        self.lock()
            .noted
            .insert(local_id, classify::of_error(error));
    }

    /// The send of `local_id` gave up before anything was asked of the server to send it.
    pub(super) fn note_unsent(&self, local_id: u64) {
        let noted = Noted {
            outcome: Kind::Refused,
            limit: false,
        };
        self.lock().noted.entry(local_id).or_insert(noted);
    }

    /// A send that may have several steps failed. What the server was asked has noted its
    /// error; unless it accepted the message without giving an id, the rest gave up before.
    /// Returns whether it may have arrived.
    pub(super) fn gave_up(&self, local_id: u64, reason: &str) -> bool {
        if reason == NO_MESSAGE_ID || reason == zalor_ui::i18n::t("err.no_message_id") {
            return true;
        }
        self.note_unsent(local_id);
        let noted = self.lock().noted.get(&local_id).map(|n| n.outcome);
        noted == Some(Kind::Lost)
    }

    /// The writer of the file, for sign-out to wait for.
    pub(super) fn writer(&self) -> Writer {
        self.writer.clone()
    }

    /// Writes the queue as it is now, in the background. Returns the write, to wait for.
    fn save(&self, inner: &Inner) -> Option<tokio::task::JoinHandle<()>> {
        let root = self.root.clone()?;
        let (ticket, items) = (self.writer.ticket(), inner.items.clone());
        let (uid, writer) = (self.uid.clone(), self.writer.clone());
        let (unwritten, doubt) = (self.unwritten.clone(), self.doubt.clone());
        Some(tokio::task::spawn_blocking(move || {
            writer.run(ticket, || {
                write(&root, &uid, &items, ticket, &doubt, &unwritten);
            });
        }))
    }

    /// [`Self::save`], done when it returns, and marked first: for what the user takes back.
    /// It is shown as done only when this says the disk has it, or a quit or kill would bring
    /// it back and send it. Returns whether it has.
    fn save_now(&self, inner: &Inner) -> bool {
        let Some(root) = &self.root else {
            return true;
        };
        let _pending = Pending::begin();
        let ticket = self.writer.ticket();
        self.doubt.fetch_max(ticket, Ordering::SeqCst);
        store::mark_dirty(root, &self.uid);
        self.writer.run(ticket, || {
            write(
                root,
                &self.uid,
                &inner.items,
                ticket,
                &self.doubt,
                &self.unwritten,
            );
        });
        !self.unwritten.load(Ordering::SeqCst)
    }

    /// Tells that what was taken back is being written: it shows as such until it is.
    fn announce_deleting(inner: &Inner, at: usize, events: &EventSink, fence: &Fence) {
        let mut entries: Vec<_> = inner.items.iter().map(rows::entry).collect();
        entries[at].state = OutboxState::Deleting;
        fence.send(|| super::emit_to(events, ClientEvent::Outbox(entries)));
    }

    fn remove_copies(&self, ids: &[u64]) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let (uid, ids) = (self.uid.clone(), ids.to_vec());
        drop(tokio::task::spawn_blocking(move || {
            for id in ids {
                store::remove_copies(&root, &uid, id);
            }
        }));
    }

    /// Tells the model the queue, if anything is in it (at sign-in).
    pub(super) fn show(&self, events: &EventSink, fence: &Fence) {
        let inner = self.lock();
        if !inner.items.is_empty() {
            announce(&inner, events, fence);
        }
    }

    /// Takes note of an event of this account on its way to the model. Returns whether the
    /// model should still get it: the failure of a send that is simply tried again is not news.
    pub(super) fn observe(
        &self,
        event: &ClientEvent,
        events: &EventSink,
        fence: &Fence,
        attachments: &Attachments,
    ) -> bool {
        match event {
            ClientEvent::SendAcked { local_id, .. } => self.arrived(&[local_id.0], events, fence),
            ClientEvent::MessageReceived { message, .. } if message.sender.as_str() == self.uid => {
                if let Some(id) = message.local_id {
                    self.arrived(&[id.0], events, fence);
                }
            }
            ClientEvent::HistoryLoaded { messages, .. } => {
                let ids: Vec<u64> = messages
                    .iter()
                    .filter(|m| m.sender.as_str() == self.uid)
                    .filter_map(|m| m.local_id.map(|l| l.0))
                    .collect();
                if !ids.is_empty() {
                    self.arrived(&ids, events, fence);
                }
            }
            ClientEvent::SendFailed {
                local_id, reason, ..
            } => return self.failed(local_id.0, reason, events, fence),
            ClientEvent::GroupAdmin(AdminEvent::Left { conv } | AdminEvent::Disbanded { conv }) => {
                self.stop_and_say(conv, LEFT, attachments, events, fence);
            }
            ClientEvent::GroupAdmin(AdminEvent::MembersRemoved { conv, users, .. })
                if users.iter().any(|u| u.as_str() == self.uid) =>
            {
                self.stop_and_say(conv, LEFT, attachments, events, fence);
            }
            ClientEvent::MessageRecalled { conv, msg } => self.recalled(conv, msg, events, fence),
            _ => {}
        }
        true
    }

    /// Whether `local_id` of `conv` is still in the queue.
    pub(super) fn holds(&self, conv: &ConvId, local_id: LocalId) -> bool {
        let inner = self.lock();
        let at = inner.find(local_id.0);
        at.is_some_and(|at| inner.items[at].conv == conv.as_str())
    }

    /// The server has these: they leave the queue.
    fn arrived(&self, ids: &[u64], events: &EventSink, fence: &Fence) {
        let mut inner = self.lock();
        let mut gone = Vec::new();
        for &id in ids {
            let Some(at) = inner.find(id) else {
                continue;
            };
            let item = &mut inner.items[at];
            let key = item.ids.first().copied();
            item.ids.retain(|i| *i != id);
            item.payload = rows::without(&item.payload, id);
            gone.push(id);
            // A batch keeps its running mark under its new first id.
            let now = item.ids.first().copied();
            if key != now
                && let (Some(old), Some(new)) = (key, now)
                && let Some(mark) = inner.running.remove(&old)
            {
                inner.running.insert(new, mark);
            }
            if inner.items[at].ids.is_empty() {
                inner.items.remove(at);
            }
        }
        if gone.is_empty() {
            return;
        }
        drop(self.save(&inner));
        announce(&inner, events, fence);
        drop(inner);
        self.remove_copies(&gone);
        self.wake.notify_one();
    }

    fn failed(&self, id: u64, reason: &str, events: &EventSink, fence: &Fence) -> bool {
        let mut inner = self.lock();
        let noted = inner.noted.remove(&id);
        let Some(at) = inner.find(id) else {
            return true;
        };
        let outcome = match &noted {
            _ if reason == "cancelled" => Outcome::Cancelled,
            Some(n) => match n.outcome {
                Kind::NotSent => Outcome::NotSent,
                Kind::Lost => Outcome::Lost,
                Kind::Refused => Outcome::Refused(reason.to_owned()),
                Kind::Cancelled => Outcome::Cancelled,
            },
            None => classify::by_reason(reason),
        };
        // A cancel too: its row does not stay as being sent.
        let forward = !matches!(outcome, Outcome::NotSent);
        let key = inner.items[at].ids.first().copied().unwrap_or(id);
        // A batch is settled when its send ends: the rest of it may still be going. A single
        // message is settled now, so that the model learns where it stands before the failure.
        let batch = inner.items[at].ids.len() > 1;
        if noted.is_some_and(|n| n.limit) && inner.items[at].backlog {
            hold_waiting(&mut inner);
        }
        // One file of a batch the user cancelled: the others still go.
        if batch && outcome == Outcome::Cancelled {
            let item = &mut inner.items[at];
            item.ids.retain(|i| *i != id);
            item.payload = rows::without(&item.payload, id);
            let now = item.ids.first().copied();
            if key == id
                && let Some(new) = now
                && let Some(mark) = inner.running.remove(&key)
            {
                inner.running.insert(new, mark);
            }
            drop(self.save(&inner));
            announce(&inner, events, fence);
            drop(inner);
            self.remove_copies(&[id]);
            return forward;
        }
        if let Some((_, mark)) = inner.running.get_mut(&key)
            && batch
        {
            if mark.as_ref().is_none_or(|m| outcome.outranks(m)) {
                *mark = Some(outcome);
            }
            return forward;
        }
        inner.running.remove(&key);
        self.apply(&mut inner, key, outcome);
        drop(self.save(&inner));
        announce(&inner, events, fence);
        drop(inner);
        self.wake.notify_one();
        forward
    }

    /// Whether a message waits for the key store.
    pub(super) fn holds_for_store(&self) -> bool {
        self.lock().items.iter().any(waits_for_store)
    }

    /// The key store can be used again: what waited for it goes, in the order it was written
    /// and each once. What waited too long is asked about, like anything else.
    pub(super) fn release_holds<T: Transport + 'static>(&self, live: &Live<T>) {
        let mut inner = self.lock();
        let mut changed = false;
        let mut released = HashSet::new();
        for at in 0..inner.items.len() {
            // What queued up behind one of them had to wait too, and goes in the same turn.
            if inner.items[at].state == Saved::Waiting && released.contains(&inner.items[at].conv) {
                inner.items[at].backlog = true;
            }
            if !waits_for_store(&inner.items[at]) {
                continue;
            }
            let conv = ConvId::new(inner.items[at].conv.as_str());
            let encrypted = pump::known_encrypted(live, &conv);
            let item = &mut inner.items[at];
            item.encrypted |= encrypted;
            item.state = Saved::Waiting;
            item.backlog = true;
            released.insert(item.conv.clone());
            if let Some(&key) = item.ids.first() {
                inner.tries.remove(&key);
            }
            changed = true;
        }
        if changed {
            drop(self.save(&inner));
            announce(&inner, &live.events, &live.fence);
            drop(inner);
            self.wake.notify_one();
        }
    }

    /// Puts the item `key` where `outcome` of its send leaves it.
    fn apply(&self, inner: &mut Inner, key: u64, outcome: Outcome) {
        let tries = inner.tries.get(&key).map_or(0, |t| t.0);
        let retry_at = |tries: usize| {
            let wait = self.limits.retry.get(tries).or(self.limits.retry.last());
            Instant::now() + wait.copied().unwrap_or_default()
        };
        let Some(item) = inner.by_key(key) else {
            return;
        };
        // Stopped while it was on its way, and it did not leave: it does not go by itself.
        let unsent = match &outcome {
            Outcome::NotSent => true,
            Outcome::Refused(reason) => reason == STATE_UNKNOWN,
            _ => false,
        };
        if let Some(stopped) = item.or_else.take()
            && unsent
        {
            item.state = stopped;
            return;
        }
        match outcome {
            Outcome::NotSent => {
                item.state = Saved::Waiting;
                item.backlog = true;
                inner.tries.insert(key, (tries + 1, retry_at(tries)));
            }
            Outcome::Lost => {
                item.state = Saved::Unconfirmed;
                inner
                    .check
                    .insert(key, Instant::now() + self.limits.check_after);
            }
            Outcome::Refused(reason) => {
                if reason == STATE_UNKNOWN {
                    self.held_back.notify_one();
                }
                item.state = Saved::Failed(reason);
            }
            Outcome::Cancelled => {
                let ids = item.ids.clone();
                inner.items.retain(|i| i.ids.first() != Some(&key));
                self.remove_copies(&ids);
            }
        }
    }

    /// Nothing more of `conv` is sent by itself: each message of it waits for the user.
    /// Returns what is being sent already (its ids, and whether they are uploads).
    fn stop_chat(
        &self,
        conv: &ConvId,
        why: &str,
        attachments: &Attachments,
        events: &EventSink,
        fence: &Fence,
    ) -> (Vec<(u64, bool)>, Vec<LocalId>) {
        let mut inner = self.lock();
        let mut changed = false;
        let mut sending = Vec::new();
        for item in &mut inner.items {
            if item.conv != conv.as_str() {
                continue;
            }
            match item.state {
                Saved::Waiting | Saved::Held | Saved::AskTime(_) => {
                    item.state = Saved::Failed(why.to_owned());
                    changed = true;
                }
                Saved::Sending => {
                    item.or_else = Some(Saved::Failed(why.to_owned()));
                    let upload = !item.payload.files().is_empty();
                    sending.extend(item.ids.iter().map(|&id| (id, upload)));
                    changed = true;
                }
                // It would go when the key store opens.
                Saved::Failed(ref reason) if reason == STATE_UNKNOWN => {
                    item.state = Saved::Failed(why.to_owned());
                    changed = true;
                }
                Saved::Unconfirmed | Saved::Failed(_) => {}
            }
        }
        // All at once and before the queue is let go of or written: nothing of these starts.
        let uploads = sending.iter().filter(|(_, upload)| *upload);
        let uploads: Vec<_> = uploads.map(|&(id, _)| LocalId(id)).collect();
        let late = attachments.cancel_all(&uploads);
        if changed {
            let written = self.save_now(&inner);
            announce(&inner, events, fence);
            if !written {
                not_saved(events, fence);
            }
        }
        (sending, late)
    }

    /// [`Self::stop_chat`], with what is on its way: an upload whose sending request is not
    /// made is stopped, and what may still arrive is said.
    fn stop_and_say(
        &self,
        conv: &ConvId,
        why: &str,
        attachments: &Attachments,
        events: &EventSink,
        fence: &Fence,
    ) {
        let (sending, late) = self.stop_chat(conv, why, attachments, events, fence);
        for (id, upload) in sending {
            let local_id = LocalId(id);
            // A file whose sending request is not made yet is stopped for certain.
            if !upload || late.contains(&local_id) {
                let event = ClientEvent::OutboxRemoved {
                    local_id,
                    removed: false,
                };
                fence.send(|| super::emit_to(events, event));
            }
        }
    }

    /// The user cancelled an upload that is on its way: kept with it, so that a send tried
    /// again, also after a restart, is cancelled too.
    pub(super) fn note_cancel(&self, id: u64) {
        let mut inner = self.lock();
        let Some(at) = inner.find(id) else {
            return;
        };
        let item = &mut inner.items[at];
        if item.state == Saved::Sending && !item.cancelled.contains(&id) {
            item.cancelled.push(id);
            if !self.save_now(&inner) {
                log::warn!("a cancel is not on disk: the next start asks before it sends");
            }
        }
    }

    /// Whether `item`, picked to be sent, was stopped since.
    fn is_stopped(&self, item: &Item) -> bool {
        let inner = self.lock();
        let id = item.ids.first().and_then(|&id| inner.find(id));
        id.is_some_and(|at| inner.items[at].or_else.is_some())
    }

    /// `msg` was recalled: a waiting reply to it loses the quote, with its copy of the
    /// recalled words, and waits for the user.
    fn recalled(&self, conv: &ConvId, msg: &MsgId, events: &EventSink, fence: &Fence) {
        let mut inner = self.lock();
        let mut changed = false;
        for item in &mut inner.items {
            if item.conv != conv.as_str() {
                continue;
            }
            if let Payload::Rich { quote, .. } = &mut item.payload
                && quote.as_ref().is_some_and(|q| q.msg == *msg)
            {
                *quote = None;
                if item.state == Saved::Sending {
                    item.or_else = Some(Saved::Failed(QUOTE_RECALLED.to_owned()));
                } else if item.state != Saved::Unconfirmed {
                    item.state = Saved::Failed(QUOTE_RECALLED.to_owned());
                }
                changed = true;
            }
        }
        if changed {
            self.save_now(&inner);
            announce(&inner, events, fence);
        }
    }

    /// Whether there is a connection. Coming back, what waited is tried at once. Returns whether
    /// that changed.
    pub(super) fn set_online(&self, online: bool, events: &EventSink, fence: &Fence) -> bool {
        let mut inner = self.lock();
        if inner.online == online {
            return false;
        }
        inner.online = online;
        if online {
            inner.tries.clear();
            // What the server kept while offline arrives first (a recall, a chat left):
            // what waited starts one pause later.
            inner.last_backlog = Some(Instant::now());
        } else {
            for item in &mut inner.items {
                if item.state == Saved::Waiting {
                    item.backlog = true;
                }
            }
        }
        announce(&inner, events, fence);
        drop(inner);
        self.wake.notify_one();
        true
    }

    /// Deletes the queued message of `local_id`, or hands its text back to be written again
    /// (`edit`), and says which of it happened. Returns the ids that left the queue.
    fn take_back<T: Transport + 'static>(
        &self,
        live: &Live<T>,
        inner: &mut Inner,
        local_id: LocalId,
        edit: bool,
    ) -> Vec<u64> {
        let found = inner
            .find(local_id.0)
            .filter(|at| inner.items[*at].state != Saved::Sending);
        let mut removed = Vec::new();
        if let Some(at) = found {
            Self::announce_deleting(inner, at, &live.events, &live.fence);
            let Some(item) = self.take_out(inner, at) else {
                not_saved(&live.events, &live.fence);
                return removed;
            };
            removed = item.ids;
        }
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
        live.fence.send(|| super::emit_to(&live.events, event));
        removed
    }

    /// What the user does with a queued message.
    pub(super) fn command<T: Transport + 'static>(&self, live: &Live<T>, command: OutboxCommand) {
        let now = map::now().millis();
        let mut inner = self.lock();
        let release = |inner: &mut Inner, at: usize, backlog: bool| {
            let encrypted = inner
                .items
                .get(at)
                .is_some_and(|i| pump::known_encrypted(live, &ConvId::new(i.conv.as_str())));
            let item = &mut inner.items[at];
            // Only a user who was told the chat's encryption went sends it without: any other
            // "send" keeps what it was written as.
            let told = matches!(&item.state, Saved::Failed(why) if why == WAS_ENCRYPTED);
            item.encrypted = encrypted || (item.encrypted && !told);
            item.state = Saved::Waiting;
            item.or_else = None;
            item.cancelled.clear();
            item.backlog = backlog;
            // Asked for again: an old cancel does not stop it.
            for &id in &item.ids {
                live.attachments.forget(LocalId(id));
            }
            item.waiting_since = now;
            if let Some(&key) = item.ids.first() {
                inner.tries.remove(&key);
                inner.check.remove(&key);
            }
        };
        let mut removed = Vec::new();
        let mut chose = None;
        if matches!(
            command,
            OutboxCommand::Retry { .. } | OutboxCommand::SendHeld
        ) {
            self.try_now.notify_one();
        }
        match command {
            OutboxCommand::SendWithTime { local_id, ttl_ms } => match inner.find(local_id.0) {
                Some(at) if matches!(inner.items[at].state, Saved::AskTime(_)) => {
                    inner.items[at].chosen = Some(ttl_ms);
                    chose = Some((ConvId::new(inner.items[at].conv.as_str()), ttl_ms));
                    let backlog = !inner.online;
                    release(&mut inner, at, backlog);
                }
                _ => return announce(&inner, &live.events, &live.fence),
            },
            OutboxCommand::Retry { local_id } => match inner.find(local_id.0) {
                Some(at) if inner.items[at].state != Saved::Sending => {
                    let backlog = !inner.online;
                    release(&mut inner, at, backlog);
                }
                // The model may not know yet that it is on its way: tell it again.
                _ => return announce(&inner, &live.events, &live.fence),
            },
            OutboxCommand::Delete { local_id } => {
                removed = self.take_back(live, &mut inner, local_id, false);
            }
            OutboxCommand::Edit { local_id } => {
                removed = self.take_back(live, &mut inner, local_id, true);
            }
            OutboxCommand::Hold => hold_waiting(&mut inner),
            OutboxCommand::SendHeld => {
                for at in 0..inner.items.len() {
                    if inner.items[at].state == Saved::Held {
                        release(&mut inner, at, true);
                    }
                }
            }
        }
        let written = if matches!(command, OutboxCommand::Hold) {
            self.save_now(&inner)
        } else {
            drop(self.save(&inner));
            true
        };
        announce(&inner, &live.events, &live.fence);
        if !written {
            not_saved(&live.events, &live.fence);
        }
        drop(inner);
        if let Some((conv, ttl_ms)) = chose {
            live.vanish.choose(&conv, ttl_ms);
        }
        self.remove_copies(&removed);
        self.wake.notify_one();
    }

    /// The user cancelled the upload of a message that had not started.
    /// Takes the item at `at` out, once the disk has the queue without it. If that cannot be
    /// written it stays, held: nothing is shown as gone that a restart would bring back.
    fn take_out(&self, inner: &mut Inner, at: usize) -> Option<Item> {
        let item = inner.items.remove(at);
        if self.save_now(inner) {
            return Some(item);
        }
        inner.items.insert(at, item);
        hold(&mut inner.items[at]);
        None
    }

    pub(super) fn cancel_waiting<T: Transport + 'static>(
        &self,
        live: &Live<T>,
        local_id: LocalId,
    ) -> bool {
        let mut inner = self.lock();
        let Some(at) = inner
            .find(local_id.0)
            .filter(|&at| inner.items[at].state != Saved::Sending)
        else {
            return false;
        };
        // One file of a batch: the others still wait.
        Self::announce_deleting(&inner, at, &live.events, &live.fence);
        let before = inner.items[at].clone();
        let item = &mut inner.items[at];
        let conv = ConvId::new(item.conv.as_str());
        item.ids.retain(|i| *i != local_id.0);
        item.payload = rows::without(&item.payload, local_id.0);
        if item.ids.is_empty() {
            inner.items.remove(at);
        }
        if !self.save_now(&inner) {
            if before.ids.len() == 1 {
                inner.items.insert(at, before);
            } else {
                inner.items[at] = before;
            }
            hold(&mut inner.items[at]);
            announce(&inner, &live.events, &live.fence);
            not_saved(&live.events, &live.fence);
            return true;
        }
        live.fence.send(|| {
            super::emit_to(
                &live.events,
                ClientEvent::SendFailed {
                    conv,
                    local_id,
                    reason: "cancelled".to_owned(),
                },
            );
        });
        announce(&inner, &live.events, &live.fence);
        drop(inner);
        self.remove_copies(&[local_id.0]);
        self.wake.notify_one();
        true
    }
}
