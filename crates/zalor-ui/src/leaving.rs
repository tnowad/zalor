//! How often an account has left this window. Work on its own thread that would write or say
//! something of an account takes [`mark`] when asked for, and checks [`stands`] before it does.

use std::sync::atomic::{AtomicU64, Ordering};

static LEFT: AtomicU64 = AtomicU64::new(0);

/// The account that was signed in is not any more.
pub(crate) fn left() {
    LEFT.fetch_add(1, Ordering::SeqCst);
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) fn mark() -> u64 {
    LEFT.load(Ordering::SeqCst)
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) fn stands(mark: u64) -> bool {
    LEFT.load(Ordering::SeqCst) == mark
}
