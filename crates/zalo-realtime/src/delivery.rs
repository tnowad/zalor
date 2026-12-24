//! What has been received but not yet saved by the consumer: the queue cursors
//! that wait for it and the bound on how much may wait.
//!
//! A queue cursor (`lastId`) tells the server what the client already has, so
//! it is saved only after the consumer says the events it covers are saved:
//! each frame with cursors is followed by a
//! [`Checkpoint`](crate::RealtimeEvent::Checkpoint) event, and
//! [`Checkpoint::commit`] writes them to the [`QueueStore`]. A consumer that
//! never commits gets the same items again after a restart, never too few.
//! Zalo PC does the same for its message queues (it saves the cursor after the
//! data is in its database, `docs/re/delivery.md`).
//!
//! The same events count against a bound until the consumer releases them (see
//! [`EventReceiver`]). At the bound the client stops reading the socket.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use tokio::sync::{Notify, mpsc};
use zalo_proto::ws::QueueId;

use crate::event::RealtimeEvent;
use crate::queue::QueueStore;

/// How much received but unreleased data there is, and may be.
pub(crate) struct Budget {
    max_events: usize,
    max_bytes: usize,
    events: AtomicUsize,
    bytes: AtomicUsize,
    freed: Notify,
}

impl Budget {
    pub(crate) fn new(max_events: usize, max_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            max_events: max_events.max(1),
            max_bytes: max_bytes.max(1),
            events: AtomicUsize::new(0),
            bytes: AtomicUsize::new(0),
            freed: Notify::new(),
        })
    }

    pub(crate) fn charge(self: &Arc<Self>, events: usize, bytes: usize) -> Permit {
        self.events.fetch_add(events, Ordering::SeqCst);
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
        Permit {
            budget: self.clone(),
            events,
            bytes,
        }
    }

    /// The bound is reached: no more should be read.
    pub(crate) fn full(&self) -> bool {
        self.events.load(Ordering::SeqCst) >= self.max_events
            || self.bytes.load(Ordering::SeqCst) >= self.max_bytes
    }

    /// Twice the bound: what may be read past it while a request waits for its
    /// answer.
    pub(crate) fn overrun(&self) -> bool {
        self.events.load(Ordering::SeqCst) > self.max_events.saturating_mul(2)
            || self.bytes.load(Ordering::SeqCst) > self.max_bytes.saturating_mul(2)
    }

    /// Waits until the bound is not reached. One waiter at a time (the
    /// connection task).
    pub(crate) async fn room(&self) {
        while self.full() {
            self.freed.notified().await;
        }
    }
}

/// A share of the [`Budget`], given back on drop.
pub(crate) struct Permit {
    budget: Arc<Budget>,
    events: usize,
    bytes: usize,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.budget.events.fetch_sub(self.events, Ordering::SeqCst);
        self.budget.bytes.fetch_sub(self.bytes, Ordering::SeqCst);
        self.budget.freed.notify_one();
    }
}

/// Saves committed cursors, never an older one over a newer one.
pub(crate) struct Cursors {
    store: Arc<dyn QueueStore>,
    next: AtomicU64,
    saved: Mutex<HashMap<QueueId, u64>>,
}

impl Cursors {
    pub(crate) fn new(store: Arc<dyn QueueStore>) -> Arc<Self> {
        Arc::new(Self {
            store,
            next: AtomicU64::new(1),
            saved: Mutex::default(),
        })
    }

    pub(crate) fn checkpoint(
        self: &Arc<Self>,
        cursors: Vec<(QueueId, String)>,
        permit: Permit,
    ) -> Checkpoint {
        Checkpoint(Arc::new(CheckpointState {
            seq: self.next.fetch_add(1, Ordering::SeqCst),
            to: self.clone(),
            cursors,
            permit: Mutex::new(Some(permit)),
        }))
    }
}

struct CheckpointState {
    seq: u64,
    to: Arc<Cursors>,
    cursors: Vec<(QueueId, String)>,
    permit: Mutex<Option<Permit>>,
}

/// The end of one received frame: everything it brought is in the events before
/// this one.
#[derive(Clone)]
pub struct Checkpoint(Arc<CheckpointState>);

impl Checkpoint {
    /// Saves the queue cursors. Call it only once the effect of every event
    /// received before this one is as durable as it is going to be, and in the
    /// order the checkpoints arrived.
    pub fn commit(&self) {
        {
            let mut saved = self
                .0
                .to
                .saved
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (queue, last_id) in &self.0.cursors {
                let newest = saved.entry(*queue).or_default();
                if *newest <= self.0.seq {
                    *newest = self.0.seq;
                    self.0.to.store.set_last_id(*queue, last_id);
                }
            }
        }
        self.release();
    }

    /// Stops counting the frame against the bound, without saving anything:
    /// for a consumer that keeps the events but cannot commit yet.
    pub fn release(&self) {
        drop(
            self.0
                .permit
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
    }

    /// The cursors [`Self::commit`] saves.
    pub fn cursors(&self) -> &[(QueueId, String)] {
        &self.0.cursors
    }
}

impl PartialEq for Checkpoint {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

zalo_redact::redacted_debug!(
    struct Checkpoint {}
);

/// An event in the channel, with what it holds of the budget.
pub(crate) struct Queued {
    pub(crate) event: RealtimeEvent,
    pub(crate) permit: Option<Permit>,
}

/// The receiving end of a client's events, in order.
///
/// An event counts against [`RealtimeConfig::max_pending_events`] and
/// [`RealtimeConfig::max_pending_bytes`] until it is received, except the
/// events of a frame with queue cursors: they count until that frame's
/// checkpoint is committed, released or dropped. So a consumer that hands events
/// on and saves them later keeps its own queue inside the same bound.
///
/// At the bound the client stops reading the socket, so nothing is dropped: the
/// server holds what was not read. While a [`RealtimeHandle::request`] waits for
/// its answer, reading goes on (a consumer may be waiting for that answer in its
/// event loop) up to twice the bound, then the client reconnects; the request
/// fails and the queues are pulled again from the saved cursors.
///
/// [`RealtimeConfig::max_pending_events`]: crate::RealtimeConfig::max_pending_events
/// [`RealtimeConfig::max_pending_bytes`]: crate::RealtimeConfig::max_pending_bytes
/// [`RealtimeHandle::request`]: crate::RealtimeHandle::request
pub struct EventReceiver {
    pub(crate) rx: mpsc::UnboundedReceiver<Queued>,
}

impl std::fmt::Debug for EventReceiver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventReceiver(..)")
    }
}

impl EventReceiver {
    /// Next event; `None` after [`RealtimeEvent::Terminated`].
    pub async fn recv(&mut self) -> Option<RealtimeEvent> {
        self.rx.recv().await.map(Self::open)
    }

    pub fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<RealtimeEvent>> {
        self.rx.poll_recv(cx).map(|q| q.map(Self::open))
    }

    fn open(queued: Queued) -> RealtimeEvent {
        drop(queued.permit);
        queued.event
    }
}

/// Roughly the memory a decoded body takes.
pub(crate) fn weight(v: &serde_json::Value) -> usize {
    use serde_json::Value;
    const NODE: usize = size_of::<Value>();
    match v {
        Value::String(s) => NODE + s.len(),
        Value::Array(a) => NODE + a.iter().map(weight).sum::<usize>(),
        Value::Object(o) => {
            NODE + o
                .iter()
                .map(|(k, v)| NODE + k.len() + weight(v))
                .sum::<usize>()
        }
        _ => NODE,
    }
}
