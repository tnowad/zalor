//! The account's key for what is kept encrypted on this device ([`zalo_client::at_rest`]): had
//! at sign-in from the system's secret store, gone with the account at sign-out.

use std::fs;
use std::path::Path;

use zalo_client::at_rest::{self, NoKey};
use zalo_client::session::SecretBackend;

/// Fetches the key of `uid`, making one when there is none and nothing sealed yet, and registers
/// it. Without it the files stay as they are and new ones are written plain. Blocks, possibly
/// for as long as the secret store does.
pub(in crate::real) fn open(
    root: &Path,
    uid: &str,
    store: Option<&dyn SecretBackend>,
) -> Result<(), NoKey> {
    let sealed = has_sealed(root, uid);
    let key = match store {
        Some(store) => at_rest::fetch(store, uid, sealed),
        None if sealed => Err(NoKey::Locked),
        None => Err(NoKey::NoStore),
    };
    match key {
        Ok(key) => {
            at_rest::set_key(root, uid, Some(key));
            Ok(())
        }
        Err(why) => {
            at_rest::set_key(root, uid, None);
            Err(why)
        }
    }
}

/// Deletes the key of a signed-out account: what is left of its files cannot be read any more.
/// `false` when the store holds it and would not delete it.
pub(in crate::real) fn forget(root: &Path, uid: &str, store: Option<&dyn SecretBackend>) -> bool {
    at_rest::set_key(root, uid, None);
    let Some(store) = store else {
        return true;
    };
    let account = at_rest::key_account(uid);
    store.delete(&account).is_ok() || matches!(store.get(&account), Ok(None))
}

/// Whether any file of `uid` is sealed.
pub(in crate::real) fn has_sealed(root: &Path, uid: &str) -> bool {
    let history = crate::cache::history::path_for(root, uid).is_some_and(|dir| {
        entries(&dir).any(|conv| {
            entries(&conv).any(|f| {
                f.file_name().is_some_and(|n| n == "meta.s")
                    || f.extension().is_some_and(|x| x == "sseg")
            })
        })
    });
    history
        || [("outbox", "json.s"), ("drafts", "json.s")]
            .iter()
            .any(|(dir, x)| root.join(dir).join(format!("{uid}.{x}")).exists())
        || fs::read(root.join("ocr-index").join(format!("{uid}.json")))
            .is_ok_and(|bytes| bytes.starts_with(b"zalor-rest-1\n"))
}

fn entries(dir: &Path) -> impl Iterator<Item = std::path::PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
}

#[cfg(test)]
mod tests {
    use zalo_client::testing::MemorySecrets;

    use super::*;

    #[test]
    fn a_key_is_made_once_and_never_again_over_sealed_files() {
        let d = tempfile::tempdir().unwrap();
        let store = MemorySecrets::default();
        assert_eq!(open(d.path(), "7", None), Err(NoKey::NoStore));
        assert_eq!(open(d.path(), "7", Some(&store)), Ok(()));
        let first = store.get(&at_rest::key_account("7")).unwrap().unwrap();
        assert_eq!(open(d.path(), "7", Some(&store)), Ok(()));
        assert_eq!(
            store.get(&at_rest::key_account("7")).unwrap().unwrap(),
            first
        );

        let conv = d.path().join("messages/7/abc");
        fs::create_dir_all(&conv).unwrap();
        fs::write(conv.join("meta.s"), "x").unwrap();
        assert!(forget(d.path(), "7", Some(&store)));
        assert!(at_rest::key(d.path(), "7").is_none());
        // The entry is gone: no new one takes its place over files sealed under it.
        assert_eq!(open(d.path(), "7", Some(&store)), Err(NoKey::Locked));
        assert_eq!(open(d.path(), "7", None), Err(NoKey::Locked));
        assert!(store.get(&at_rest::key_account("7")).unwrap().is_none());
    }
}
