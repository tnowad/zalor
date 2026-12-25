//! The notes written about calls: `call-notes/<uid>.json` (0600) in the data directory. They are
//! never sent anywhere, and are not in backups. Sign-out removes them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalor_model::{CallNote, MAX_CALL_NOTES};

/// The directory of the files.
const DIR: &str = "call-notes";
/// A file larger than this is not read.
const MAX_BYTES: u64 = 8 * 1024 * 1024;

fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join(DIR).join(format!("{uid}.json")))
}

/// The stored notes; none when the file is missing or unreadable.
pub(in crate::real) fn load(root: &Path, uid: &str) -> Vec<CallNote> {
    let Some(path) = path(root, uid) else {
        return Vec::new();
    };
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        log::warn!("the call notes are too large; not read");
        return Vec::new();
    }
    match fs::read(&path) {
        Ok(bytes) => {
            let mut notes: Vec<CallNote> = serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!(
                    "the call notes are not valid: {}",
                    zalo_redact::scrub(&e.to_string())
                );
                Vec::new()
            });
            notes.truncate(MAX_CALL_NOTES);
            notes
        }
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot read the call notes: {e}");
            }
            Vec::new()
        }
    }
}

pub(in crate::real) fn save(root: &Path, uid: &str, notes: &[CallNote]) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(notes)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the call notes: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalo_client::testing::TempDir;
    use zalor_model::ConvId;

    #[test]
    fn notes_round_trip_and_a_bad_uid_is_never_a_path() {
        let dir = TempDir::new("call-notes");
        let notes = vec![CallNote {
            conv: ConvId::new("u:1"),
            started: 5,
            outgoing: true,
            video: false,
            text: "gọi lại thứ hai".into(),
        }];
        save(dir.path(), "100", &notes);
        assert_eq!(load(dir.path(), "100"), notes);
        assert!(load(dir.path(), "101").is_empty());
        assert_eq!(path(dir.path(), "../x"), None);
    }
}
