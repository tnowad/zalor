//! A received message is acknowledged only once it is saved (docs/re/delivery.md).
//!
//! The realtime client follows the events of each frame with a checkpoint that holds the
//! frame's queue cursors. It goes on to the model behind those events, as a
//! [`ClientEvent::SaveMark`]; whoever writes the model to disk ([`crate::cache::CacheSaver`])
//! calls it afterwards, and only then are the cursors saved. Until then a restart pulls the
//! same items again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use zalo_client::Transport;
use zalo_realtime::Checkpoint;
use zalor_model::{AfterSave, ClientEvent, SaveMark};

use crate::real::Live;

struct Delivered<T> {
    checkpoint: Checkpoint,
    /// End-to-end messages decrypted for the events before the mark, and session items still
    /// being handled then ([`crate::real::e2ee`]).
    decrypted: Vec<String>,
    jobs: Vec<Arc<AtomicBool>>,
    live: Weak<Live<T>>,
}

impl<T: Transport + 'static> AfterSave for Delivered<T> {
    fn on_disk(&self) {
        // The events are no longer only in memory, whatever else is still going on.
        self.checkpoint.release();
    }

    fn saved(&self) -> bool {
        if !self.jobs.iter().all(|done| done.load(Ordering::SeqCst)) {
            return false;
        }
        self.checkpoint.commit();
        if !self.decrypted.is_empty()
            && let Some(live) = self.live.upgrade()
        {
            live.fence
                .write_unless_signed_out(|| live.e2ee.forget_decrypted(&self.decrypted));
        }
        true
    }
}

/// Sends `checkpoint` on behind the events it covers.
pub(in crate::real) fn mark<T: Transport + 'static>(live: &Arc<Live<T>>, checkpoint: Checkpoint) {
    let (decrypted, jobs) = live.e2ee.checkpoint();
    live.emit(ClientEvent::SaveMark(SaveMark(Arc::new(Delivered {
        checkpoint,
        decrypted,
        jobs,
        live: Arc::downgrade(live),
    }))));
}
