//! The key of a signed-in account: had from the system's secret store, gone with the account.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use super::{MAGIC, NoKey, fetch, key_account, set_key};
use crate::session::SecretBackend;

/// Counts the sign-outs of each account: a key fetched before one is not registered after it.
static SIGNED_OUT: LazyLock<Mutex<HashMap<(PathBuf, String), u64>>> = LazyLock::new(Mutex::default);
/// One fetch at a time, so that two do not both make a first key.
static FETCHING: Mutex<()> = Mutex::new(());

fn signed_out(root: &Path, uid: &str) -> u64 {
    let all = SIGNED_OUT.lock().unwrap_or_else(PoisonError::into_inner);
    let name = (root.to_owned(), uid.to_owned());
    all.get(&name).copied().unwrap_or(0)
}

/// The same for two processes: held while the store is read and written.
fn between_processes(root: &Path) -> Option<fs::File> {
    fs::create_dir_all(root).ok()?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(root.join("key.lock")).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// Fetches the key of `uid`, making one when there is none and nothing sealed yet, and registers
/// it. Without it the files stay as they are and new ones are written plain. Blocks, possibly
/// for as long as the secret store does.
pub fn open(root: &Path, uid: &str, store: Option<&dyn SecretBackend>) -> Result<(), NoKey> {
    let began = signed_out(root, uid);
    let _one = FETCHING.lock().unwrap_or_else(PoisonError::into_inner);
    let _processes = between_processes(root);
    let sealed = has_sealed(root, uid);
    let key = match store {
        Some(store) => fetch(store, uid, sealed),
        None if sealed => Err(NoKey::Locked),
        None => Err(NoKey::NoStore),
    };
    // Signed out while the store was taking its time.
    if signed_out(root, uid) != began {
        // Nor is one left in the store: the sign-out has removed it already, or meant to.
        if let Some(store) = store
            && let Err(e) = store.delete(&key_account(uid))
        {
            log::warn!("cannot remove the key of a signed-out account: {e}");
        }
        return Err(NoKey::Locked);
    }
    match key {
        Ok(key) => {
            set_key(root, uid, Some(key));
            Ok(())
        }
        Err(why) => {
            set_key(root, uid, None);
            Err(why)
        }
    }
}

/// Deletes the key of a signed-out account: what is left of its files cannot be read any more.
/// `false` when the store holds it and would not delete it.
pub fn forget(root: &Path, uid: &str, store: Option<&dyn SecretBackend>) -> bool {
    {
        let mut all = SIGNED_OUT.lock().unwrap_or_else(PoisonError::into_inner);
        *all.entry((root.to_owned(), uid.to_owned())).or_default() += 1;
    }
    set_key(root, uid, None);
    let Some(store) = store else {
        return true;
    };
    let account = key_account(uid);
    store.delete(&account).is_ok() || matches!(store.get(&account), Ok(None))
}

/// Whether any file of `uid` is sealed.
pub fn has_sealed(root: &Path, uid: &str) -> bool {
    let synced = crate::session::is_account_id(uid)
        && entries(&root.join(crate::sync2::HISTORY_DIR).join(uid))
            .any(|f| f.extension().is_some_and(|x| x == "s"));
    // The chat cache seals its files under their own names (`zalor-backend`, `cache/sealed.rs`).
    let cache = crate::session::is_account_id(uid)
        && ["", ".sealed"].iter().any(|suffix| {
            let index = root
                .join("chat-cache")
                .join(format!("{uid}{suffix}"))
                .join("index");
            std::fs::read(index).is_ok_and(|b| super::is_sealed(&b))
        });
    let history = crate::session::is_account_id(uid) && {
        entries(&root.join("messages").join(uid)).any(|conv| {
            entries(&conv).any(|f| {
                f.file_name().is_some_and(|n| n == "meta.s")
                    || f.extension().is_some_and(|x| x == "sseg")
            })
        })
    };
    history
        || cache
        || synced
        || [("outbox", "json.s"), ("drafts", "json.s")]
            .iter()
            .any(|(dir, x)| root.join(dir).join(format!("{uid}.{x}")).exists())
        || fs::read(root.join("ocr-index").join(format!("{uid}.json")))
            .is_ok_and(|bytes| bytes.starts_with(MAGIC))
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
    use crate::testing::MemorySecrets;

    use super::*;

    #[test]
    fn a_key_is_made_once_and_never_again_over_sealed_files() {
        let d = tempfile::tempdir().unwrap();
        let store = MemorySecrets::default();
        assert_eq!(open(d.path(), "7", None), Err(NoKey::NoStore));
        assert_eq!(open(d.path(), "7", Some(&store)), Ok(()));
        let first = store.get(&key_account("7")).unwrap().unwrap();
        assert_eq!(open(d.path(), "7", Some(&store)), Ok(()));
        assert_eq!(store.get(&key_account("7")).unwrap().unwrap(), first);

        let conv = d.path().join("messages/7/abc");
        fs::create_dir_all(&conv).unwrap();
        fs::write(conv.join("meta.s"), "x").unwrap();
        assert!(forget(d.path(), "7", Some(&store)));
        assert!(crate::at_rest::key(d.path(), "7").is_none());
        // The entry is gone: no new one takes its place over files sealed under it.
        assert_eq!(open(d.path(), "7", Some(&store)), Err(NoKey::Locked));
        assert_eq!(open(d.path(), "7", None), Err(NoKey::Locked));
        assert!(store.get(&key_account("7")).unwrap().is_none());
    }

    /// A store so slow that the account is signed out before it answers.
    struct SignsOut {
        store: MemorySecrets,
        root: std::path::PathBuf,
    }

    impl SecretBackend for SignsOut {
        fn get(&self, account: &str) -> crate::Result<Option<String>> {
            self.store.get(account)
        }

        fn set(&self, account: &str, secret: &str) -> crate::Result<()> {
            assert!(forget(&self.root, "7", Some(&self.store)));
            self.store.set(account, secret)
        }

        fn delete(&self, account: &str) -> crate::Result<()> {
            self.store.delete(account)
        }
    }

    #[test]
    fn a_key_made_after_the_sign_out_does_not_stay() {
        let d = tempfile::tempdir().unwrap();
        let store = SignsOut {
            store: MemorySecrets::default(),
            root: d.path().to_owned(),
        };
        assert_eq!(open(d.path(), "7", Some(&store)), Err(NoKey::Locked));
        assert!(store.get(&key_account("7")).unwrap().is_none());
        assert!(crate::at_rest::key(d.path(), "7").is_none());
    }
}
