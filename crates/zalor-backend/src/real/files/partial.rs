//! Decrypting into the user's own folder. It cannot be swept by name (a file there is the
//! user's), so the work happens in a hidden folder whose path is written down first: what a
//! crash leaves of it is removed at the next start, by that exact path.

use std::io::{self, Write as _};
use std::path::Path;

use tempfile::{NamedTempFile, TempDir};

use super::write::{TEMP_PREFIX, TEMP_SUFFIX};

/// Where the paths of the staging folders are written down, under the data folder.
const NOTES: &str = "partial-downloads";

/// A hidden folder in the user's folder, removed with what is in it when dropped.
pub(super) struct Staging {
    // Dropped in this order: the note goes once the folder has.
    dir: TempDir,
    _note: Option<NamedTempFile>,
}

impl Staging {
    /// A new one in `dir`. `root` is the data folder; a platform without one keeps no note.
    pub(super) fn new(dir: &Path, root: Option<&Path>) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let staging = tempfile::Builder::new()
            .prefix(TEMP_PREFIX)
            .suffix(TEMP_SUFFIX)
            .tempdir_in(dir)?;
        let note = root.map(|r| note(r, staging.path())).transpose()?;
        Ok(Self {
            dir: staging,
            _note: note,
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.dir.path()
    }
}

fn note(root: &Path, staging: &Path) -> io::Result<NamedTempFile> {
    let notes = root.join(NOTES);
    std::fs::create_dir_all(&notes)?;
    let staging = staging
        .to_str()
        .ok_or_else(|| io::Error::other("the folder's name is not text"))?;
    // Named after the process, so that a sweep leaves the notes of downloads under way.
    let mut note = tempfile::Builder::new()
        .prefix(&format!("{}-", std::process::id()))
        .tempfile_in(notes)?;
    note.write_all(staging.as_bytes())?;
    note.as_file().sync_all()?;
    Ok(note)
}

/// Removes the staging folders processes that are gone left behind. Blocks.
pub(in crate::real) fn sweep_staging(root: &Path) {
    sweep_but(root, std::process::id());
}

fn sweep_but(root: &Path, own: u32) {
    let Ok(notes) = std::fs::read_dir(root.join(NOTES)) else {
        return;
    };
    let own = format!("{own}-");
    for note in notes.flatten() {
        if note.file_name().to_string_lossy().starts_with(&own) {
            continue;
        }
        let Ok(staging) = std::fs::read_to_string(note.path()) else {
            continue;
        };
        let staging = Path::new(&staging);
        // A link put in its place is not followed.
        let there = staging.symlink_metadata();
        let gone = match there {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(staging).is_ok(),
            Ok(_) => true,
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        };
        if gone {
            let _ = std::fs::remove_file(note.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_crash_left_is_removed_by_its_recorded_path() {
        let root = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        // Looks like zalor's, but nothing wrote it down: it is the user's.
        let theirs = downloads.path().join(".zalor-Ab12cd.part");
        std::fs::write(&theirs, b"theirs").unwrap();

        let staging = Staging::new(downloads.path(), Some(root.path())).unwrap();
        let left = staging.path().to_owned();
        std::fs::write(left.join("half"), b"half of it").unwrap();
        // A crash: nothing is dropped.
        std::mem::forget(staging);

        // The process that made it may still be writing.
        sweep_staging(root.path());
        assert!(left.exists());
        sweep_but(root.path(), std::process::id().wrapping_add(1));
        assert!(!left.exists());
        assert!(theirs.exists());
        assert_eq!(std::fs::read_dir(root.path().join(NOTES)).unwrap().count(), 0);
    }

    #[test]
    fn a_finished_one_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        drop(Staging::new(downloads.path(), Some(root.path())).unwrap());
        assert_eq!(std::fs::read_dir(downloads.path()).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(root.path().join(NOTES)).unwrap().count(), 0);
    }
}
