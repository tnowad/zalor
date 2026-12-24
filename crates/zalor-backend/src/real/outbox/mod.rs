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
mod pump;
mod rows;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;
use zalo_client::Transport;
use zalor_model::outbox::OutboxCommand;
use zalor_model::{ClientEvent, ConvId, LocalId};
use zalor_ui::EventSink;

use classify::Outcome;
pub(super) use pump::{intercept, start};

use super::files::Fence;
use super::stores::list_store::Writer;
use super::stores::outbox_store::{self as store, Item, Saved};
use super::{Live, map};

/// Messages the queue holds at most; further ones are refused.
const MAX_QUEUED: usize = 200;
/// Why a queued message is refused when the chat lost its encryption.
const WAS_ENCRYPTED: &str = "outbox.reason_was_encrypted";
/// Why the queue takes no more.
const FULL: &str = "outbox.reason_full";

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
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_wait: Duration::from_hours(1),
            gap: Duration::from_millis(1500),
            retry: [5, 15, 60, 300].map(Duration::from_secs).to_vec(),
            check_after: Duration::from_secs(10),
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
    last_backlog: Option<Instant>,
    /// Lost answers of group texts to look for, and when.
    check: HashMap<u64, Instant>,
}

impl Inner {
    fn find(&self, local_id: u64) -> Option<usize> {
        self.items.iter().position(|i| i.ids.contains(&local_id))
    }

    fn by_key(&mut self, key: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.ids.first() == Some(&key))
    }
}

/// The queue of one sign-in.
pub(super) struct Outbox {
    inner: Mutex<Inner>,
    wake: Notify,
    writer: Writer,
    root: Option<PathBuf>,
    uid: String,
    limits: Limits,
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
        let mut items = root
            .as_deref()
            .map(|r| store::load(r, uid))
            .unwrap_or_default();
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
        if let Some(root) = &root {
            store::sweep(root, uid, &items);
        }
        Self {
            inner: Mutex::new(Inner {
                items,
                check,
                ..Inner::default()
            }),
            wake: Notify::new(),
            writer: Writer::default(),
            root,
            uid: uid.to_owned(),
            limits,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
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
        Some(tokio::task::spawn_blocking(move || {
            writer.run(ticket, || store::save(&root, &uid, &items));
        }))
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

    /// Tells the model the queue. Called with the lock held, so that what it is told never goes
    /// back in time; `fence` keeps a signed-out account quiet.
    fn announce(&self, inner: &Inner, events: &EventSink, fence: &Fence) {
        let entries = inner.items.iter().map(rows::entry).collect();
        fence.send(|| super::emit_to(events, ClientEvent::Outbox(entries)));
    }

    /// Tells the model the queue, if anything is in it (at sign-in).
    pub(super) fn show(&self, events: &EventSink, fence: &Fence) {
        let inner = self.lock();
        if !inner.items.is_empty() {
            self.announce(&inner, events, fence);
        }
    }

    /// Takes note of an event of this account on its way to the model. Returns whether the
    /// model should still get it: the failure of a send that is simply tried again is not news.
    pub(super) fn observe(&self, event: &ClientEvent, events: &EventSink, fence: &Fence) -> bool {
        match event {
            ClientEvent::SendAcked { local_id, .. } => self.arrived(&[local_id.0], events, fence),
            ClientEvent::MessageReceived { message, .. }
                if message.sender.as_str() == self.uid =>
            {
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
            _ => {}
        }
        true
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
            if key != now {
                if let (Some(old), Some(new)) = (key, now) {
                    if let Some(mark) = inner.running.remove(&old) {
                        inner.running.insert(new, mark);
                    }
                }
            }
            if inner.items[at].ids.is_empty() {
                inner.items.remove(at);
            }
        }
        if gone.is_empty() {
            return;
        }
        drop(self.save(&inner));
        self.announce(&inner, events, fence);
        drop(inner);
        self.remove_copies(&gone);
        self.wake.notify_one();
    }

    fn failed(&self, id: u64, reason: &str, events: &EventSink, fence: &Fence) -> bool {
        let mut inner = self.lock();
        let Some(at) = inner.find(id) else {
            return true;
        };
        let outcome = classify::classify(reason);
        let forward = matches!(outcome, Outcome::Lost | Outcome::Refused(_));
        let key = inner.items[at].ids.first().copied().unwrap_or(id);
        // A batch is settled when its send ends: the rest of it may still be going. A single
        // message is settled now, so that the model learns where it stands before the failure.
        let batch = inner.items[at].ids.len() > 1;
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
        self.announce(&inner, events, fence);
        drop(inner);
        self.wake.notify_one();
        forward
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
            Outcome::Refused(reason) => item.state = Saved::Failed(reason),
            Outcome::Cancelled => {
                let ids = item.ids.clone();
                inner.items.retain(|i| i.ids.first() != Some(&key));
                self.remove_copies(&ids);
            }
        }
    }

    /// Whether there is a connection. Coming back, what waited is tried at once.
    pub(super) fn set_online(&self, online: bool, events: &EventSink, fence: &Fence) {
        let mut inner = self.lock();
        if inner.online == online {
            return;
        }
        inner.online = online;
        if online {
            inner.tries.clear();
        } else {
            for item in &mut inner.items {
                if item.state == Saved::Waiting {
                    item.backlog = true;
                }
            }
        }
        self.announce(&inner, events, fence);
        drop(inner);
        self.wake.notify_one();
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
            // The user saw why it did not go and says send: as the chat is now.
            item.encrypted = encrypted;
            item.state = Saved::Waiting;
            item.backlog = backlog;
            item.waiting_since = now;
            if let Some(&key) = item.ids.first() {
                inner.tries.remove(&key);
                inner.check.remove(&key);
            }
        };
        let mut removed = Vec::new();
        match command {
            OutboxCommand::Retry { local_id } => match inner.find(local_id.0) {
                Some(at) if inner.items[at].state != Saved::Sending => {
                    let backlog = !inner.online;
                    release(&mut inner, at, backlog);
                }
                _ => return,
            },
            OutboxCommand::Delete { local_id } => match inner.find(local_id.0) {
                Some(at) if inner.items[at].state != Saved::Sending => {
                    removed = inner.items.remove(at).ids;
                }
                _ => return,
            },
            OutboxCommand::SendHeld => {
                for at in 0..inner.items.len() {
                    if inner.items[at].state == Saved::Held {
                        release(&mut inner, at, true);
                    }
                }
            }
        }
        drop(self.save(&inner));
        self.announce(&inner, &live.events, &live.fence);
        drop(inner);
        self.remove_copies(&removed);
        self.wake.notify_one();
    }

    /// The user cancelled the upload of a message that had not started.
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
        let item = inner.items.remove(at);
        drop(self.save(&inner));
        for id in &item.ids {
            live.fence.send(|| {
                super::emit_to(
                    &live.events,
                    ClientEvent::SendFailed {
                        conv: ConvId::new(item.conv.as_str()),
                        local_id: LocalId(*id),
                        reason: "cancelled".to_owned(),
                    },
                );
            });
        }
        self.announce(&inner, &live.events, &live.fence);
        drop(inner);
        self.remove_copies(&item.ids);
        true
    }
}
