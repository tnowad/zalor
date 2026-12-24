//! What the platform does for the length of a call (the desktop keeps the system awake and pauses
//! other media players). The app installs a [`Hook`]; without one a call holds nothing.

use std::sync::OnceLock;

/// Starts the platform's side of a call and returns what to drop when its media stops. The
/// argument is the setting "Pause media during calls".
pub type Hook = fn(pause_others: bool) -> Box<dyn Send>;

static HOOK: OnceLock<Hook> = OnceLock::new();

/// Installs the hook; call it once, before the backend starts.
pub fn set_hook(hook: Hook) {
    if HOOK.set(hook).is_err() {
        log::warn!("the call media hook was already set");
    }
}

/// Held for the length of a call.
pub struct CallMedia {
    _held: Option<Box<dyn Send>>,
}

impl CallMedia {
    /// Runs the hook, if one is installed.
    pub fn start(pause_others: bool) -> Self {
        Self {
            _held: HOOK.get().map(|hook| hook(pause_others)),
        }
    }
}

impl std::fmt::Debug for CallMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallMedia").finish_non_exhaustive()
    }
}
