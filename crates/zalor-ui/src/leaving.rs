//! How often an account has left this window. Work on its own thread that would write or say
//! something of an account takes [`mark`] when asked for, and checks [`stands`] before it does.

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// The count; [`LEFT`] is the app's.
pub(crate) struct Leaving(AtomicU64);

static LEFT: Leaving = Leaving(AtomicU64::new(0));

impl Leaving {
    fn left(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn mark(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    /// Writes the file the user chose, unless an account left since `asked`.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn save(&self, asked: u64, path: &Path, text: impl AsRef<[u8]>) -> Option<std::io::Result<()>> {
        (self.mark() == asked).then(|| std::fs::write(path, text))
    }
}

/// The account that was signed in is not any more.
pub(crate) fn left() {
    LEFT.left();
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) fn mark() -> u64 {
    LEFT.mark()
}

/// The save of the vCard and report dialogs ([`Leaving::save`]).
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) fn save(asked: u64, path: &Path, text: impl AsRef<[u8]>) -> Option<std::io::Result<()>> {
    LEFT.save(asked, path, text)
}

#[cfg(all(test, not(any(target_arch = "wasm32", target_os = "android"))))]
mod tests {
    use super::*;

    #[test]
    fn a_file_asked_for_before_the_account_left_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("contacts.vcf");
        let leaving = Leaving(AtomicU64::new(0));
        let asked = leaving.mark();
        leaving.left();
        assert!(leaving.save(asked, &file, "BEGIN").is_none());
        assert!(!file.exists());
        leaving
            .save(leaving.mark(), &file, "BEGIN")
            .unwrap()
            .unwrap();
        assert!(file.exists());
    }
}
