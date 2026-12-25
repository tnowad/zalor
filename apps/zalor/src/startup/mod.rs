//! How a launch starts, hands over to the running instance, and how the app quits.
//!
//! [`StartGuard`] is here: a crash "start guard" for the window startup (docs/stage2-ui.md §5).
//!
//! The app writes a marker file when it starts and removes it once the window has painted its
//! first frames (or on a clean exit). If the marker is still there at the next start, the
//! previous start never got that far: the app launches in safe mode, preferring a software GPU
//! adapter and ignoring the saved window placement, so a bad driver or a bad saved placement
//! cannot keep it from starting twice.
//!
//! The marker is deliberately **not** removed in [`Drop`]: a panic while starting would erase the
//! evidence the next launch needs.

pub mod autostart;
pub mod launch;
pub mod logging;
pub mod signals;
pub mod single_instance;
pub mod usage;

use std::fs;
use std::path::{Path, PathBuf};

/// The marker a start leaves behind until the window is up.
pub struct StartGuard {
    marker: PathBuf,
    recovered: bool,
}

impl StartGuard {
    /// Claims the marker. Call after the single-instance guard confirmed this is the primary
    /// instance. Returns the I/O error if the runtime dir cannot be created or written.
    pub fn begin(dir: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let marker = dir.join("window-starting");
        let recovered = marker.exists();
        if recovered && let Ok(old) = fs::read_to_string(&marker) {
            log::warn!("previous start did not finish: {}", old.trim());
        }
        fs::write(
            &marker,
            format!(
                "pid {} {:?}\n",
                std::process::id(),
                std::time::SystemTime::now()
            ),
        )?;
        Ok(Self { marker, recovered })
    }

    /// Whether a previous start left its marker behind (it crashed before the window was up).
    pub fn recovered(&self) -> bool {
        self.recovered
    }

    /// Called after the first painted frames, or on a clean exit.
    pub fn clear(&mut self) {
        if let Err(e) = fs::remove_file(&self.marker) {
            log::warn!(
                "cannot remove {}: {e}",
                zalo_redact::file_label(&self.marker)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_detects_and_clear_removes_the_marker() {
        let dir = std::env::temp_dir().join(format!("zalor-start-guard-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        // A fresh start leaves a marker and reports no recovery.
        let guard = StartGuard::begin(&dir).unwrap();
        assert!(!guard.recovered());
        assert!(dir.join("window-starting").exists());

        // A crash: the guard is dropped without clearing (`StartGuard` has no `Drop`), so the
        // marker survives.
        drop(guard);
        assert!(dir.join("window-starting").exists());

        // The next start sees the leftover marker and reports recovery.
        let mut guard = StartGuard::begin(&dir).unwrap();
        assert!(guard.recovered());
        guard.clear();
        assert!(!dir.join("window-starting").exists());

        fs::remove_dir_all(&dir).unwrap();
    }
}
