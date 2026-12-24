//! The recent searches on disk: one 0600 JSON file per account, `recent-search/<uid>.json` (the
//! conversation ids, newest first). Sign-out removes it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalor_model::{ConvId, SearchWords};

/// The directory of the files, in the data directory.
const DIR: &str = "recent-search";

/// `<root>/recent-search/<uid>.json`; `None` for a uid that is not a plain id (never a path).
fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join(DIR).join(format!("{uid}.json")))
}

/// The stored list; empty when the file is missing or unreadable.
pub(in crate::real) fn load(root: &Path, uid: &str) -> Vec<ConvId> {
    let Some(path) = path(root, uid) else {
        return Vec::new();
    };
    let ids: Vec<String> = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log::warn!(
                "the recent searches {} are not valid: {}",
                path.display(),
                zalo_redact::scrub(&e.to_string())
            );
            Vec::new()
        }),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("cannot read the recent searches {}: {e}", path.display());
            }
            Vec::new()
        }
    };
    ids.into_iter().map(ConvId::new).collect()
}

pub(in crate::real) fn save(root: &Path, uid: &str, list: &[ConvId]) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let ids: Vec<String> = list.iter().map(ToString::to_string).collect();
    let result = serde_json::to_vec(&ids)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the recent searches {}: {e}", path.display());
    }
}

/// The searched keywords, beside the list: `recent-search/<uid>.words.json`.
fn words_path(root: &Path, uid: &str) -> Option<PathBuf> {
    path(root, uid).map(|p| p.with_extension("words.json"))
}

pub(in crate::real) fn load_words(root: &Path, uid: &str) -> SearchWords {
    words_path(root, uid)
        .and_then(|p| fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(in crate::real) fn save_words(root: &Path, uid: &str, words: &SearchWords) {
    let Some(path) = words_path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(words)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the search keywords {}: {e}", path.display());
    }
}

pub(in crate::real) fn remove(root: &Path, uid: &str) {
    for path in [path(root, uid), words_path(root, uid)]
        .into_iter()
        .flatten()
    {
        if let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("cannot remove the recent searches {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalo_client::testing::TempDir;

    #[test]
    fn the_list_round_trips_and_a_bad_uid_is_never_a_path() {
        let dir = TempDir::new("recent-search");
        let list = vec![ConvId::new("u:1"), ConvId::new("g:2")];
        save(dir.path(), "100", &list);
        assert_eq!(load(dir.path(), "100"), list);
        let words = SearchWords {
            words: vec!["huế".into()],
            paused: true,
        };
        save_words(dir.path(), "100", &words);
        assert_eq!(load_words(dir.path(), "100"), words);
        assert_eq!(load(dir.path(), "100"), list);
        remove(dir.path(), "100");
        assert!(load(dir.path(), "100").is_empty());
        assert_eq!(path(dir.path(), "../x"), None);
    }
}
