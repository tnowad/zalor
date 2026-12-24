//! The versioned settings cache on disk ([`zalo_client::versions::VersionCache`]): one 0600 JSON
//! file per account under the data directory, `settings-cache/<uid>.json`.
//!
//! The official client keeps this data in its per-account `SQLite` store (`Index.db`: `label`,
//! `quick_message`, `alias`, ...; docs/re/cache-system.md). Deviations: JSON instead of `SQLite`,
//! and the file is removed on sign-out (the official client keeps its databases, which stay
//! readable by anyone with the profile directory).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zalo_client::versions::VersionCache;

/// `<root>/settings-cache/<uid>.json`; `None` for a uid that is not a plain id (never a path).
fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    (!uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| root.join("settings-cache").join(format!("{uid}.json")))
}

/// The stored cache; an empty one when the file is missing, unreadable or of another version.
pub(in crate::real) fn load(root: &Path, uid: &str) -> VersionCache {
    let Some(path) = path(root, uid) else {
        return VersionCache::new();
    };
    match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<VersionCache>(&bytes) {
            Ok(cache) => cache.compatible(),
            Err(e) => {
                log::warn!(
                    "the settings cache {} is not valid: {}",
                    path.display(),
                    zalo_redact::scrub(&e.to_string())
                );
                VersionCache::new()
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => VersionCache::new(),
        Err(e) => {
            log::warn!("cannot read the settings cache {}: {e}", path.display());
            VersionCache::new()
        }
    }
}

pub(in crate::real) fn save(root: &Path, uid: &str, cache: &VersionCache) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let result = serde_json::to_vec(cache)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            zalo_client::session::write_private_with(&path, &bytes, false)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::warn!("cannot write the settings cache {}: {e}", path.display());
    }
}

pub(in crate::real) fn remove(root: &Path, uid: &str) {
    if let Some(path) = path(root, uid)
        && let Err(e) = fs::remove_file(&path)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove the settings cache {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_isolation_and_removal() {
        let dir = std::env::temp_dir().join(format!("zalor-versions-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(load(&dir, "1"), VersionCache::new(), "nothing stored yet");
        let mut cache = VersionCache::new();
        cache.mutes = Some(zalo_client::api::MuteList::default());
        cache.profile_requested_ms.insert("u".into(), 42);
        save(&dir, "1", &cache);
        assert_eq!(load(&dir, "1").profile_requested_ms["u"], 42);
        assert!(
            load(&dir, "2").profile_requested_ms.is_empty(),
            "per account"
        );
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
        assert_eq!(load(&dir, "1"), VersionCache::new());
        save(&dir, "1", &cache);
        remove(&dir, "1");
        assert_eq!(load(&dir, "1"), VersionCache::new());
        assert!(path(&dir, "../x").is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
