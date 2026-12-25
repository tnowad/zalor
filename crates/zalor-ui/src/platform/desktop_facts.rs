//! What the desktop turned out to offer, as the app found it: for settings and messages that would
//! otherwise look switched on and do nothing.

use std::sync::atomic::{AtomicBool, Ordering};

static SCREEN_LOCK_UNSEEN: AtomicBool = AtomicBool::new(false);
static TRAY_MISSING: AtomicBool = AtomicBool::new(false);
static AUTOSTART_REFUSED: AtomicBool = AtomicBool::new(false);

/// Whether anything tells zalor that the screen locked.
pub fn set_screen_lock_watched(watched: bool) {
    SCREEN_LOCK_UNSEEN.store(!watched, Ordering::Relaxed);
}

pub(crate) fn screen_lock_watched() -> bool {
    !SCREEN_LOCK_UNSEEN.load(Ordering::Relaxed)
}

/// Whether a tray icon is shown.
pub fn set_tray_shown(shown: bool) {
    TRAY_MISSING.store(!shown, Ordering::Relaxed);
}

pub(crate) fn tray_shown() -> bool {
    !TRAY_MISSING.load(Ordering::Relaxed)
}

/// Whether the system refused to start zalor at login.
pub fn set_autostart_refused(refused: bool) {
    AUTOSTART_REFUSED.store(refused, Ordering::Relaxed);
}

pub(crate) fn autostart_refused() -> bool {
    AUTOSTART_REFUSED.load(Ordering::Relaxed)
}

/// Whether this is the Flatpak.
#[must_use]
pub fn in_flatpak() -> bool {
    cfg!(target_os = "linux") && std::path::Path::new("/.flatpak-info").exists()
}
