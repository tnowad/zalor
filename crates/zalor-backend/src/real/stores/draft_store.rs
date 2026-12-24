//! The composer drafts on disk: one 0600 JSON file per account under the data directory,
//! `drafts/<uid>.json` (a map from conversation id to [`StoredDraft`]).
//!
//! The official client keeps drafts in memory only and loses them at quit
//! (`PreviewDataManager.onChangeDraft`, compact-app-pc.js @7137884); nothing goes to the server.
//! Here they survive restarts. Unlike the derived caches they cannot be rebuilt, so the backup
//! includes them ([`crate::backup`]); like the other per-account files, sign-out removes the
//! file.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use zalor_model::{ConvId, StoredDraft};

use super::list_store::Writer;

/// The directory of the files, in the data directory.
pub(crate) const DIR: &str = "drafts";

/// `<root>/drafts/<uid>.json`; `None` for a uid that is not a plain id (never a path).
pub(crate) fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join(DIR).join(format!("{uid}.json")))
}

type Map = BTreeMap<String, StoredDraft>;

/// The stored drafts; empty when the file is missing or unreadable.
pub(in crate::real) fn load(root: &Path, uid: &str) -> Map {
    let Some(path) = path(root, uid) else {
        return Map::new();
    };
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log::warn!(
                "the drafts {} are not valid: {}",
                path.display(),
                zalo_redact::scrub(&e.to_string())
            );
            Map::new()
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Map::new(),
        Err(e) => {
            log::warn!("cannot read the drafts {}: {e}", path.display());
            Map::new()
        }
    }
}

fn save(root: &Path, uid: &str, drafts: &Map) {
    let Some(path) = path(root, uid) else {
        return;
    };
    if drafts.is_empty() {
        remove(root, uid);
        return;
    }
    let result = serde_json::to_vec(drafts)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the drafts {}: {e}", path.display());
    }
}

pub(in crate::real) fn remove(root: &Path, uid: &str) {
    if let Some(path) = path(root, uid)
        && let Err(e) = fs::remove_file(&path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove the drafts {}: {e}", path.display());
    }
}

/// The signed-in account's drafts: the map in memory and the ordered writes of it.
#[derive(Default)]
pub(in crate::real) struct Store {
    map: Mutex<Map>,
    writer: Writer,
}

impl Store {
    pub(in crate::real) fn with(map: Map) -> Self {
        Self {
            map: Mutex::new(map),
            writer: Writer::default(),
        }
    }

    /// What was stored, as the model's event wants it.
    pub(in crate::real) fn list(&self) -> Vec<(ConvId, StoredDraft)> {
        self.lock()
            .iter()
            .map(|(c, d)| (ConvId::new(c.as_str()), d.clone()))
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Map> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(in crate::real) fn writer(&self) -> Writer {
        self.writer.clone()
    }

    /// Records `draft` for `conv` (`None` removes it) and writes the file in the background.
    pub(in crate::real) fn set(
        &self,
        root: Option<PathBuf>,
        uid: &str,
        conv: &ConvId,
        draft: Option<StoredDraft>,
    ) {
        let (ticket, snapshot) = {
            let mut map = self.lock();
            match draft {
                Some(d) => {
                    map.insert(conv.as_str().to_owned(), d);
                }
                None => {
                    map.remove(conv.as_str());
                }
            }
            (self.writer.ticket(), map.clone())
        };
        let Some(root) = root else {
            return;
        };
        let (uid, writer) = (uid.to_owned(), self.writer.clone());
        drop(tokio::task::spawn_blocking(move || {
            writer.run(ticket, || save(&root, &uid, &snapshot));
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{RichText, Timestamp};

    fn draft(text: &str) -> StoredDraft {
        StoredDraft {
            text: RichText::plain(text),
            quote: None,
            time: Timestamp(5),
        }
    }

    #[test]
    fn round_trip_per_account_and_removal() {
        let dir = std::env::temp_dir().join(format!("zalor-drafts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(load(&dir, "1").is_empty());
        let mut map = Map::new();
        map.insert("u:7".into(), draft("xin chào"));
        save(&dir, "1", &map);
        assert_eq!(load(&dir, "1"), map);
        assert!(load(&dir, "2").is_empty(), "per account");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(&dir, "1").unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "private");
        }
        fs::write(path(&dir, "1").unwrap(), b"{broken").unwrap();
        assert!(load(&dir, "1").is_empty());
        save(&dir, "1", &map);
        // An empty map removes the file.
        save(&dir, "1", &Map::new());
        assert!(!path(&dir, "1").unwrap().exists());
        assert!(path(&dir, "../x").is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_store_lists_what_it_holds() {
        let mut map = Map::new();
        map.insert("g:3".into(), draft("a"));
        let store = Store::with(map);
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, ConvId::new("g:3"));
    }
}
