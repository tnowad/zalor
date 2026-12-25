//! What is kept for writing ([`zalor_model::writing`]): one 0600 file per account,
//! `writing/<uid>.json`. Sign-out removes it, so nothing planned is sent after it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalor_model::writing::WritingData;

/// The directory of the files, in the data directory.
pub(crate) const DIR: &str = "writing";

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
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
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
    }
}

pub(in crate::real) fn save(root: &Path, uid: &str, data: &WritingData) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(data)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
