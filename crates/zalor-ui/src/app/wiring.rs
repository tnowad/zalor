//! Channels between the UI thread and the client side.
//!
//! - Client → model: a `std::sync::mpsc` channel of [`ClientEvent`] ([`EventSink`]). The model
//!   thread ([`crate::ModelThread`]) applies the events and then wakes the UI ([`Waker`]), so
//!   events are applied whether or not a window exists.
//! - UI and model → client: anything implementing [`CommandSink`]; the app adapts its async
//!   channel.
//!
//! None of these types expose egui, so the app crate does not need to depend on it.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use zalor_model::{ClientEvent, Command};

/// Requests a pass of the UI's root viewport from any thread. The root runs with or without a
/// window (see [`crate::launch`]), so this works while the window is closed to the tray. Before
/// the UI starts, waking is a no-op; the first pass picks up whatever is queued.
#[derive(Clone, Default)]
pub struct Waker(
    Arc<OnceLock<egui::Context>>,
    // SPIKE: the contexts of the surface hosts.
    Arc<std::sync::Mutex<Vec<(u64, egui::Context)>>>,
);

impl Waker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn wake(&self) {
        for (_, ctx) in self.1.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            ctx.request_repaint();
        }
        if let Some(ctx) = self.0.get() {
            // The root, not whichever viewport the calling thread happens to see as current: the
            // root's pass handles shell requests and declares the window.
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    /// SPIKE: also wake `ctx` until [`Self::unsubscribe`].
    #[cfg(target_os = "android")]
    pub(crate) fn subscribe(&self, ctx: &egui::Context) -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, ctx.clone()));
        id
    }

    #[cfg(target_os = "android")]
    pub(crate) fn unsubscribe(&self, id: u64) {
        self.1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(of, _)| *of != id);
    }

    pub(crate) fn attach(&self, ctx: &egui::Context) {
        // Only the first context counts; a second `launch` with the same waker keeps the first.
        let _ = self.0.set(ctx.clone());
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waker")
            .field("attached", &self.0.get().is_some())
            .finish_non_exhaustive()
    }
}

/// The client side's handle for sending events to the model thread.
#[derive(Clone, Debug)]
pub struct EventSink {
    tx: Sender<ClientEvent>,
    /// Set on the web, where no model thread wakes the UI after the event is applied.
    waker: Option<Waker>,
    /// See [`EventSink::gated`].
    closed: Option<Arc<RwLock<bool>>>,
}

/// Closes a [gated](EventSink::gated) sink.
#[derive(Clone, Debug)]
pub struct EventGate(Arc<RwLock<bool>>);

impl EventGate {
    /// Nothing sent through the gated sink or its clones arrives from here on.
    pub fn close(&self) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = true;
    }
}

impl EventSink {
    /// A sink of its own for one sign-in, which its tasks keep: once another account takes
    /// over, what they still report must not reach it.
    pub fn gated(&self) -> (Self, EventGate) {
        let closed = Arc::new(RwLock::new(false));
        let sink = Self {
            closed: Some(closed.clone()),
            ..self.clone()
        };
        (sink, EventGate(closed))
    }

    /// Sends `event`. Returns `false` once the model thread is gone.
    pub fn send(&self, event: ClientEvent) -> bool {
        // Held while sending, so a close waits for what is being sent.
        let _open = match &self.closed {
            Some(closed) => {
                let closed = closed.read().unwrap_or_else(PoisonError::into_inner);
                if *closed {
                    return true;
                }
                Some(closed)
            }
            None => None,
        };
        let sent = self.tx.send(event).is_ok();
        if let Some(waker) = &self.waker {
            waker.wake();
        }
        sent
    }

    /// Makes every [`send`](Self::send) also request a UI pass.
    ///
    /// The desktop [`ModelThread`](crate::ModelThread) wakes the UI itself after it has applied a
    /// batch; the web pumps the model inside the frame loop, so the UI must be woken as events
    /// arrive. Setting this is harmless on the desktop (an extra repaint request).
    pub fn wake_on_send(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }
}

/// Creates the client → model event channel.
pub fn event_channel() -> (EventSink, Receiver<ClientEvent>) {
    let (tx, rx) = mpsc::channel();
    (
        EventSink {
            tx,
            waker: None,
            closed: None,
        },
        rx,
    )
}

/// Where the UI sends [`Command`]s. Sending must not block the frame.
pub trait CommandSink: Send {
    /// Returns `false` if the client side has gone away.
    fn send(&self, command: Command) -> bool;
}

impl CommandSink for Sender<Command> {
    fn send(&self, command: Command) -> bool {
        Sender::send(self, command).is_ok()
    }
}
