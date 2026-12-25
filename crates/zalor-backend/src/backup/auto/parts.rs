//! The temporary file of a backup being written is noted in `<data>/backup-parts/`, so that
//! what the app's quitting leaves in the user's folder goes at the next start, not at that
//! account's next backup. Only what is noted here, under a name only zalor makes, is removed.
//!
//! A note is named as the temporary file and holds the folder. The one writing keeps it locked:
//! another running copy of the app leaves its file alone.

use std::fs::{self, File, TryLockError};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use super::Host;
use super::files::{OK, is_temp_name};

pub(super) const DIR: &str = "backup-parts";

/// The note of one write. Dropped when the file is named or removed.
pub(super) struct Note {
    path: PathBuf,
    _lock: File,
}

impl Note {
    /// Notes that `name` is about to be written in `folder`. `None` if it cannot be noted: the
    /// next backup of the account removes a leftover then.
    pub(super) fn new(data: &Path, folder: &str, name: &str) -> Option<Self> {
        let dir = data.join(DIR);
        let path = dir.join(name);
        let written = || -> io::Result<File> {
            fs::create_dir_all(&dir)?;
            let mut file = File::options()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&path)?;
            // A system without file locks (some Android versions) runs one process.
            drop(file.try_lock());
            file.write_all(folder.as_bytes())?;
            file.sync_all()?;
            Ok(file)
        };
        match written() {
            Ok(file) => Some(Self { path, _lock: file }),
            Err(e) => {
                log::warn!("the backup's temporary file is not noted: {}", e.kind());
                None
            }
        }
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Removes what earlier runs left. Blocks.
pub(super) fn sweep(data: &Path, host: &dyn Host) {
    let Ok(entries) = fs::read_dir(data.join(DIR)) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().filter(|n| is_temp_name(n)) else {
            continue;
        };
        let Ok(mut note) = File::options().read(true).write(true).open(entry.path()) else {
            continue;
        };
        if matches!(note.try_lock(), Err(TryLockError::WouldBlock)) {
            continue;
        }
        let mut folder = String::new();
        if note.read_to_string(&mut folder).is_err() || folder.is_empty() {
            let _ = fs::remove_file(entry.path());
            continue;
        }
        // A folder that is not reachable now is tried again.
        let Ok(names) = host.list(&folder) else {
            continue;
        };
        // With its marker the file is a whole backup; the second name is what a write of the
        // desktop goes through.
        let marked = names.contains(&format!("{name}{OK}"));
        let gone = [
            (!marked).then(|| name.to_owned()),
            Some(format!("{name}.tmp")),
        ]
        .into_iter()
        .flatten()
        .filter(|file| names.contains(file))
        .all(|file| {
            host.remove(&folder, &file)
                .inspect_err(|e| log::warn!("a backup's leftover stays: {}", e.kind()))
                .is_ok()
        });
        if gone {
            let _ = fs::remove_file(entry.path());
        }
    }
}
