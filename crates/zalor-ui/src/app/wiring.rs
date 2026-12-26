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
pub struct Waker(Arc<RwLock<Option<egui::Context>>>, Arc<OnceLock<fn()>>);

impl Waker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Has `wake` called with every wake from now on, for what draws beside the window.
    #[cfg(target_os = "android")]
    pub(crate) fn also(&self, wake: fn()) {
        let _ = self.1.set(wake);
    }

    pub fn wake(&self) {
        if let Some(also) = self.1.get() {
            also();
        }
        if let Some(ctx) = self.context() {
            // The root, not whichever viewport the calling thread happens to see as current: the
            // root's pass handles shell requests and declares the window.
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    pub(crate) fn attach(&self, ctx: &egui::Context) {
        // Only the first context counts; a second `launch` with the same waker keeps the first.
        // Not on Android, where a new activity brings a new context and the old one is gone.
        let mut slot = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if cfg!(target_os = "android") || slot.is_none() {
            *slot = Some(ctx.clone());
        }
    }

    fn context(&self) -> Option<egui::Context> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waker")
            .field("attached", &self.context().is_some())
            .finish()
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
