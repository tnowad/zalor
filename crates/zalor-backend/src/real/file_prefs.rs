//! The "Files" preferences (`zalor_model::storage::FilePrefs`) as the backend sees them: the
//! Settings dialog edits them and `desktop.rs` hands each change to [`set`]; the backend reads
//! them on every download ([`current`]), so a change applies to the next file.
//!
//! In tests the auto-download switch starts off, so scripted servers see only the requests a test
//! asks for.

use std::sync::{PoisonError, RwLock};

use zalor_model::storage::FilePrefs;

static PREFS: RwLock<Option<FilePrefs>> = RwLock::new(None);

fn initial() -> FilePrefs {
    FilePrefs {
        auto_download: !cfg!(any(test, feature = "testing")),
        ..FilePrefs::default()
    }
}

/// The preferences in force.
pub fn current() -> FilePrefs {
    PREFS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(initial)
}

/// Takes the preferences the Settings dialog saved.
pub fn set(prefs: &FilePrefs) {
    *PREFS.write().unwrap_or_else(PoisonError::into_inner) = Some(prefs.clone());
}
