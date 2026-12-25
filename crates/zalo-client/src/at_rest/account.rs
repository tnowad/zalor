//! The key of a signed-in account: had from the system's secret store, gone with the account.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use super::{MAGIC, NoKey, fetch, key_account, set_key};
use crate::session::SecretBackend;

/// Counts the sign-outs of each account: a key fetched before one is not registered after it.
static SIGNED_OUT: LazyLock<Mutex<HashMap<(PathBuf, String), u64>>> = LazyLock::new(Mutex::default);
/// Sealing is off by default: an account with nothing sealed keeps its plain files, gets no key
/// and is not changed over. These data folders have it turned on; only tests do.
static SEALING: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// Turns sealing on under `root`.
pub fn turn_sealing_on(root: &Path) {
    let mut on = SEALING.lock().unwrap_or_else(PoisonError::into_inner);
    on.insert(root.to_owned());
}

fn sealing(root: &Path) -> bool {
    let on = SEALING.lock().unwrap_or_else(PoisonError::into_inner);
    on.contains(root)
}

/// One fetch at a time for a data folder, so that two do not both make a first key.
static FETCHING: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Mutex::default);

fn fetching(root: &Path) -> Arc<Mutex<()>> {
    let mut all = FETCHING.lock().unwrap_or_else(PoisonError::into_inner);
    all.entry(root.to_owned()).or_default().clone()
}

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
    let one = fetching(root);
    let _one = one.lock().unwrap_or_else(PoisonError::into_inner);
    let _processes = between_processes(root);
    let sealed = has_sealed(root, uid);
    // The one place that decides. What is sealed already opens as ever.
    if !sealed && !sealing(root) {
        set_key(root, uid, None);
        return Err(NoKey::Off);
    }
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
        && ["", ".unreadable", ".unreadable.last", ".sealed"]
            .map(str::to_owned)
            .into_iter()
            .chain((1..10).map(|n| format!(".sealed.{n}")))
            .any(|suffix| {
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
        turn_sealing_on(d.path());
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
        turn_sealing_on(d.path());
        let store = SignsOut {
            store: MemorySecrets::default(),
            root: d.path().to_owned(),
        };
        assert_eq!(open(d.path(), "7", Some(&store)), Err(NoKey::Locked));
        assert!(store.get(&key_account("7")).unwrap().is_none());
        assert!(crate::at_rest::key(d.path(), "7").is_none());
    }

    /// A store both processes see.
    struct InFiles(std::path::PathBuf);

    impl SecretBackend for InFiles {
        fn get(&self, account: &str) -> crate::Result<Option<String>> {
            // Slow, so that the two would both find nothing without the lock.
            let found = std::fs::read_to_string(self.0.join(account.replace(':', "-"))).ok();
            std::thread::sleep(std::time::Duration::from_millis(100));
            Ok(found)
        }

        fn set(&self, account: &str, secret: &str) -> crate::Result<()> {
            std::fs::write(self.0.join(account.replace(':', "-")), secret)?;
            Ok(())
        }

        fn delete(&self, account: &str) -> crate::Result<()> {
            drop(std::fs::remove_file(self.0.join(account.replace(':', "-"))));
            Ok(())
        }
    }

    const CHILD: &str = "ZALOR_TEST_AT_REST_CHILD";

    /// Two real processes ask for the first key at once: they end with one.
    #[test]
    fn two_processes_make_one_key() {
        let run = |root: &Path| {
            turn_sealing_on(root);
            assert_eq!(open(root, "7", Some(&InFiles(root.to_owned()))), Ok(()));
            crate::at_rest::seal_blob(root, "7", "t", b"words").unwrap()
        };
        if let Some(root) = std::env::var_os(CHILD) {
            let root = std::path::PathBuf::from(root);
            std::fs::write(root.join("child"), run(&root)).unwrap();
            return;
        }
        let d = tempfile::tempdir().unwrap();
        turn_sealing_on(d.path());
        let test = "at_rest::account::tests::two_processes_make_one_key";
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(CHILD, d.path())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        run(d.path());
        assert!(child.wait().unwrap().success());
        let theirs = std::fs::read(d.path().join("child")).unwrap();
        let opened = crate::at_rest::open_blob(d.path(), "7", "t", theirs);
        assert!(matches!(
            opened,
            crate::at_rest::Blob::Bytes { sealed: true, .. }
        ));
    }

    #[test]
    fn nothing_is_asked_of_the_store_while_sealing_is_off() {
        let d = tempfile::tempdir().unwrap();
        let store = MemorySecrets::default();
        assert_eq!(open(d.path(), "7", Some(&store)), Err(NoKey::Off));
        assert!(store.get(&key_account("7")).unwrap().is_none());
        assert!(crate::at_rest::key(d.path(), "7").is_none());
    }
}
