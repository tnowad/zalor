//! Marking a file received from somebody else as coming from the internet, so that the system
//! treats it like a browser's download: `SmartScreen` and Protected View on Windows (the
//! `Zone.Identifier` stream), Gatekeeper on macOS (the `com.apple.quarantine` attribute).
//! Elsewhere there is no such mark. **Not tried on a real Windows or macOS system.**
//!
//! Every path that writes a received file where the user or another program can open it calls
//! [`mark_received`] once the file is complete, under its final name, and before anything notes
//! its time of change (writing a stream changes it).

use std::path::Path;
#[cfg(any(windows, test))]
use std::path::PathBuf;

/// What the `Zone.Identifier` stream holds: zone 3 is the internet. No address is written, as
/// it could open the file for whoever reads the stream.
#[cfg(any(windows, test))]
const ZONE_IDENTIFIER: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// The stream of `path` the zone is kept in.
#[cfg(any(windows, test))]
fn zone_stream(path: &Path) -> PathBuf {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    PathBuf::from(stream)
}

/// The value of `com.apple.quarantine`: flags (downloaded, not yet approved), when in
/// hexadecimal seconds, and by which program.
#[cfg(any(target_os = "macos", test))]
fn quarantine(unix_secs: u64) -> String {
    format!("0081;{unix_secs:08x};zalor;")
}

#[cfg(windows)]
fn apply(path: &Path) -> std::io::Result<()> {
    std::fs::write(zone_stream(path), ZONE_IDENTIFIER)
}

#[cfg(target_os = "macos")]
fn apply(path: &Path) -> std::io::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    xattr::set(path, "com.apple.quarantine", quarantine(now).as_bytes())
}

#[cfg(not(any(windows, target_os = "macos")))]
#[allow(clippy::unnecessary_wraps)]
fn apply(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Marks the file at `path`. A file system without streams or attributes (FAT, some network
/// shares) cannot keep the mark: the file is saved all the same. Blocks.
pub fn mark_received(path: &Path) {
    #[cfg(any(test, feature = "mark-probe"))]
    probe::note(path);
    if let Err(e) = apply(path) {
        // The kind only: the path holds the file's name.
        log::debug!("cannot mark a received file: {:?}", e.kind());
    }
}

/// Which files were marked, for the tests of the code that writes them.
#[cfg(any(test, feature = "mark-probe"))]
pub mod probe {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    static MARKED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    pub(super) fn note(path: &Path) {
        let mut marked = MARKED.lock().unwrap_or_else(PoisonError::into_inner);
        marked.push(path.to_owned());
    }

    /// Whether `path` was marked (tests use folders of their own).
    #[must_use]
    pub fn marked(path: &Path) -> bool {
        let marked = MARKED.lock().unwrap_or_else(PoisonError::into_inner);
        marked.iter().any(|p| p == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_marks_say() {
        assert_eq!(ZONE_IDENTIFIER, "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert_eq!(
            zone_stream(Path::new("/d/a.pdf")),
            Path::new("/d/a.pdf:Zone.Identifier")
        );
        assert_eq!(quarantine(0x65a1_b2c3), "0081;65a1b2c3;zalor;");
    }

    #[test]
    fn a_file_that_cannot_be_marked_is_no_error() {
        mark_received(Path::new("/nonexistent/zalor/file"));
    }
}
