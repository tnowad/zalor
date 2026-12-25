//! A received message is acknowledged only once it is saved (docs/re/delivery.md).
//!
//! The realtime client follows the events of each frame with a checkpoint that holds the
//! frame's queue cursors. It goes on to the model behind those events, as a
//! [`ClientEvent::SaveMark`]; whoever writes the model to disk ([`crate::cache::CacheSaver`])
//! calls it afterwards, and only then are the cursors saved. Until then a restart pulls the
//! same items again.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use zalo_client::Transport;
use zalo_realtime::Checkpoint;
use zalor_model::{AfterSave, ClientEvent, SaveMark};

use crate::real::Live;
use crate::real::e2ee::E2ee;
use crate::real::files::Fence;

struct Delivered {
    checkpoint: Checkpoint,
    /// End-to-end messages decrypted for the events before the mark, and session items still
    /// being handled then ([`crate::real::e2ee`]).
    decrypted: Vec<String>,
    jobs: Vec<Arc<AtomicBool>>,
    /// Held, not borrowed from the session: at exit the saver's last write comes after the
    /// session is gone, and the plaintexts must still be removed.
    e2ee: Arc<E2ee>,
    fence: Fence,
}

impl Delivered {
    fn jobs_done(&self) -> bool {
        self.jobs.iter().all(|done| done.load(Ordering::SeqCst))
    }

    fn forget(&self) {
        self.fence
            .write_unless_signed_out(|| self.e2ee.forget_decrypted(&self.decrypted));
    }
}

impl AfterSave for Delivered {
    fn on_disk(&self) {
        // The events are no longer only in memory, whatever else is still going on.
        self.checkpoint.release();
        if self.jobs_done() {
            self.forget();
        }
    }

    fn saved(&self) -> bool {
        if !self.jobs_done() {
            return false;
        }
        // Before the server is told: the plaintexts are gone from the disk (the messages are
        // in the cache), and the end-to-end state that read them is on it.
        self.forget();
        if self.fence.write_unless_signed_out(|| self.e2ee.flush()) == Some(false) {
            // With a change dropped, no later try can succeed: given up, never committed.
            return self.e2ee.lost();
        }
        self.checkpoint.commit();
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
        e2ee: live.e2ee.clone(),
        fence: live.fence.clone(),
    }))));
}
