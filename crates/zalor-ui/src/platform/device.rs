//! What a phone adds around the app lock: unlocking with a fingerprint or face, keeping the
//! window out of screenshots and the recent apps, and keeping notifications off the lock screen.
//!
//! The app installs a [`Device`] ([`set_device`]); without one (desktop, web) nothing of this is
//! offered. Linux has no unlock of this kind here: fprintd cannot tie the unlock to a key that a
//! newly enrolled finger invalidates.

use std::sync::{Arc, Mutex, PoisonError};

/// Unlocking with the system's biometrics, for one account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Biometric {
    /// No enrolled finger or face that is strong enough, or a system too old.
    #[default]
    Unavailable,
    Off,
    On,
    /// It was on, and a finger or face was added since: off until turned on again.
    Changed,
}

/// Every method is called on the UI thread and must not block.
pub trait Device: Send + Sync {
    fn biometric(&self, account: &str) -> Biometric;
    /// Turning it on asks for the finger or face first.
    fn set_biometric(&self, account: &str, on: bool);
    /// Shows the system's prompt to unlock. `ticket` names this lock of the window: the answer
    /// ([`Self::take_unlocked`]) carries it, so that a late one opens nothing else. Returns
    /// false when the prompt cannot be shown now (the app is not in front).
    fn ask_biometric(&self, account: &str, ticket: u64) -> bool;
    /// The ticket of a prompt that was passed since the last call.
    fn take_unlocked(&self) -> Option<u64>;
    /// Whether screenshots and the recent-apps preview are hidden while a passcode is set.
    fn hides_screen(&self) -> bool;
    fn set_hides_screen(&self, on: bool);
    /// Says whether the signed-in account has a passcode, on which [`Self::hides_screen`] and
    /// the lock screen's notifications depend.
    fn passcode_set(&self, set: bool);
    /// Whether message notifications may show on the lock screen while no passcode is set.
    fn on_lock_screen(&self) -> bool;
    fn set_on_lock_screen(&self, on: bool);
}

static DEVICE: Mutex<Option<Arc<dyn Device>>> = Mutex::new(None);

pub fn set_device(device: Arc<dyn Device>) {
    *DEVICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(device);
}

pub(crate) fn device() -> Option<Arc<dyn Device>> {
    DEVICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}
