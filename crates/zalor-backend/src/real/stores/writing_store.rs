//! What is kept for writing ([`zalor_model::writing`]): one 0600 file per account,
//! `writing/<uid>.json`. Sign-out removes it, so nothing planned is sent after it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalor_model::writing::{PlanState, WritingData};

/// The directory of the files, in the data directory.
use crate::backup::WRITING_DIR as DIR;

fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join(DIR).join(format!("{uid}.json")))
}

/// What is stored; empty when there is nothing. A file that cannot be read is set aside, so
/// that the next save does not write over it.
pub(in crate::real) fn load(root: &Path, uid: &str) -> WritingData {
    let Some(path) = path(root, uid) else {
        return WritingData::default();
    };
    let mut data: WritingData = match fs::read(&path) {
        Ok(bytes) => WritingData::from_file(&bytes).unwrap_or_else(|e| {
            log::warn!(
                "the file {} is not valid: {}",
                path.display(),
                zalo_redact::scrub(&e.to_string())
            );
            if let Err(e) = fs::rename(&path, path.with_extension("broken")) {
                log::warn!("cannot set it aside: {e}");
            }
            WritingData::default()
        }),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot read {}: {e}", path.display());
            }
            WritingData::default()
        }
    };
    // Something may have gone, or been cancelled, that the file does not know of.
    if path.with_extension("dirty").exists() {
        for p in &mut data.planned {
            if p.state == PlanState::Waiting {
                p.state = PlanState::Unsure;
            }
        }
    }
    data
}

/// Writes the file, synced: it is what stops a second send after a power cut. Returns whether
/// the disk now says so.
///
/// As for the send queue: `<uid>.ok` is renamed to `<uid>.dirty` before (a rename needs no
/// room on a full disk) and back once written. A start that finds it dirty asks before any
/// planned message goes.
pub(in crate::real) fn save(root: &Path, uid: &str, data: &WritingData) -> bool {
    let Some(path) = path(root, uid) else {
        return false;
    };
    let (ok, dirty) = (path.with_extension("ok"), path.with_extension("dirty"));
    if !dirty.exists() && path.parent().is_some_and(Path::exists) {
        if let Err(e) = fs::rename(&ok, &dirty).or_else(|_| fs::File::create(&dirty).map(drop)) {
            log::warn!("cannot mark {}: {e}", path.display());
        }
        sync_dir(&path);
    }
    let result = data.to_file().map_err(|e| e.to_string()).and_then(|bytes| {
        zalo_client::session::write_private_with(&path, &bytes, true).map_err(|e| e.to_string())
    });
    if let Err(e) = result {
        log::warn!("cannot write {}: {e}", path.display());
        return false;
    }
    // The rename itself has to outlive a power cut.
    sync_dir(&path);
    let cleaned = if dirty.exists() {
        fs::rename(&dirty, &ok)
    } else {
        // Made while there is room, for the rename above.
        fs::File::create(&ok).map(drop)
    };
    if let Err(e) = cleaned {
        log::warn!("cannot unmark {}: {e}", path.display());
    }
    true
}

/// Adds the file of a backup to the one at `root`: planned messages arrive switched off.
pub(crate) fn restore(root: &Path, uid: &str, bytes: &[u8]) -> io::Result<()> {
    let other = match WritingData::from_file(bytes) {
        Ok(other) => other,
        // The rest of the restore goes on.
        Err(e) => {
            log::warn!("the backup's writing file cannot be read: {e}");
            return Ok(());
        }
    };
    let mut data = load(root, uid);
    data.merge_moved(other);
    if save(root, uid, &data) {
        Ok(())
    } else {
        Err(io::Error::other("cannot write what is kept for writing"))
    }
}

fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Err(e) = fs::File::open(dir).and_then(|d| d.sync_all())
    {
        log::warn!("cannot sync {}: {e}", dir.display());
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::writing::Planned;
    use zalor_model::{ConvId, RichText};

    #[test]
    fn what_is_saved_is_read_back_and_a_broken_file_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let data = WritingData {
            words: vec!["zalor".into()],
            next_id: 3,
            ..WritingData::default()
        };
        save(dir.path(), "1", &data);
        assert_eq!(load(dir.path(), "1"), data);
        let file = path(dir.path(), "1").unwrap();
        fs::write(&file, "{").unwrap();
        assert_eq!(load(dir.path(), "1"), WritingData::default());
        assert!(file.with_extension("broken").exists());
        assert!(path(dir.path(), "../x").is_none());
    }

    #[test]
    fn a_save_that_fails_is_said_and_asks_at_the_next_start() {
        let dir = std::env::temp_dir().join(format!("zalor-writing-dirty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let data = WritingData {
            planned: vec![Planned {
                id: 1,
                conv: ConvId::new("u:2"),
                account: "1".into(),
                at: 1,
                text: RichText::plain("x"),
                quote: None,
                encrypted: false,
                ttl: 0,
                state: PlanState::Waiting,
                told: false,
            }],
            ..WritingData::default()
        };
        assert!(save(&dir, "1", &data));
        assert_eq!(load(&dir, "1"), data);
        // The file cannot be written: what it holds may be what was cancelled or sent since.
        fs::create_dir_all(path(&dir, "1").unwrap().with_extension("json.tmp")).unwrap();
        assert!(!save(&dir, "1", &WritingData::default()));
        assert_eq!(load(&dir, "1").planned[0].state, PlanState::Unsure);
        fs::remove_dir(path(&dir, "1").unwrap().with_extension("json.tmp")).unwrap();
        assert!(save(&dir, "1", &data));
        assert_eq!(load(&dir, "1"), data);
        fs::remove_dir_all(&dir).unwrap();
    }
}
