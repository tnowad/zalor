//! The voice message that goes on while no frame is drawn (Android behind another app).
//!
//! The player lives in the frames of the UI. What it plays is offered here after each of them,
//! and the media notification works on the [`Remote`] until the frames are back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use zalor_audio::Remote;

/// The voice message the player held at the last frame.
#[derive(Clone, Debug)]
pub struct Offered {
    pub audio: Remote,
    /// Its number on the media hub.
    pub id: u64,
    /// The app was locked then: nothing may be made to sound.
    pub locked: bool,
}

static OFFERED: Mutex<Option<Offered>> = Mutex::new(None);
/// Whether it was worked on from outside since the last frame.
static LEFT: AtomicBool = AtomicBool::new(false);

/// What can go on without frames, if anything.
pub fn offered() -> Option<Offered> {
    OFFERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

pub(crate) fn offer(now: Option<Offered>) {
    *OFFERED.lock().unwrap_or_else(PoisonError::into_inner) = now;
}

/// Says that the frames stopped: what ends from now on starts nothing after it.
pub fn left_alone() {
    LEFT.store(true, Ordering::SeqCst);
}

/// Whether [`left_alone`] was said since the last call.
pub(crate) fn take_left() -> bool {
    LEFT.swap(false, Ordering::SeqCst)
}
