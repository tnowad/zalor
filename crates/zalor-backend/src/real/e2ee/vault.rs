//! The key that wraps the E2EE store, kept in the keyring.

use super::{OsRng, RngCore, SecretBackend};

/// The keyring account that holds the store's wrapping key.
pub(in crate::real) fn vault_account(uid: &str) -> String {
    format!("e2ee:{uid}")
}

/// The store's wrapping key (zeroed when dropped).
pub(super) struct WrapKey(pub(super) [u8; 32]);

impl Drop for WrapKey {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

/// How the store is kept, decided when it is opened.
pub(super) enum Vault {
    /// Sealed under a key from the keyring.
    Sealed(WrapKey),
    /// A plain 0600 file (no keyring, or the keyring refused the key).
    Plain,
    /// The file is sealed but its key is not available (keyring locked, entry gone), or it
    /// could not be read: nothing is written, so it is not overwritten.
    Locked,
}

/// The wrapping key from the keyring: an existing one, or a new one stored there. `Ok(None)`
/// when the keyring cannot hold one (then the store stays plain).
pub(super) fn wrap_key(
    backend: &dyn SecretBackend,
    account: &str,
    sealed: bool,
) -> Result<Option<WrapKey>, String> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    match backend.get(account) {
        Ok(Some(s)) => b64
            .decode(s.trim())
            .ok()
            .and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok())
            .map(|k| Some(WrapKey(k)))
            .ok_or_else(|| "the keyring entry is not a key".to_owned()),
        Ok(None) if sealed => {
            Err("the store is sealed and its key is gone from the keyring".into())
        }
        Ok(None) => {
            let mut k = WrapKey([0; 32]);
            OsRng.fill_bytes(&mut k.0);
            match backend.set(account, &b64.encode(k.0)) {
                Ok(()) => Ok(Some(k)),
                Err(e) => {
                    log::warn!(
                        "e2ee: the keyring cannot keep the key store's key ({e}); the store stays \
                         a plain file readable only by you"
                    );
                    Ok(None)
                }
            }
        }
        Err(e) if sealed => Err(format!("the keyring is not available: {e}")),
        Err(e) => {
            log::warn!(
                "e2ee: no keyring ({e}); the key store stays a plain file readable only by you"
            );
            Ok(None)
        }
    }
}

#[cfg(test)]
mod vault_tests {
    //! The key store's keyring wrapping, with a fake keyring.
    use std::collections::HashMap;

    use super::super::*;

    /// A keyring in memory; `broken` refuses everything, as a missing Secret Service does.
    #[derive(Default)]
    struct FakeKeyring {
        entries: Mutex<HashMap<String, String>>,
        broken: bool,
        /// Like a phone's key store: a missing key never comes back.
        final_loss: bool,
    }

    impl SecretBackend for FakeKeyring {
        fn get(&self, account: &str) -> zalo_client::Result<Option<String>> {
            if self.broken {
                return Err(zalo_client::Error::Storage("no keyring".into()));
            }
            Ok(self.entries.lock().unwrap().get(account).cloned())
        }
        fn set(&self, account: &str, secret: &str) -> zalo_client::Result<()> {
            if self.broken {
                return Err(zalo_client::Error::Storage("no keyring".into()));
            }
            self.entries
                .lock()
                .unwrap()
                .insert(account.to_owned(), secret.to_owned());
            Ok(())
        }
        fn delete(&self, account: &str) -> zalo_client::Result<()> {
            self.entries.lock().unwrap().remove(account);
            Ok(())
        }
        fn loss_is_final(&self) -> bool {
            self.final_loss
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("zalor-e2ee-vault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn put_identity(e: &E2ee) -> u32 {
        let mut store = e.store();
        let local = LocalIdentity::generate(&mut OsRng, device::PC, 0);
        let reg = local.registration_id;
        *store = E2eeStore::with_identity(local);
        e.save(&store);
        reg
    }

    #[test]
    fn the_store_is_sealed_under_a_keyring_key() {
        let root = dir("sealed");
        let keyring = FakeKeyring::default();
        let e = E2ee::open(Some(&root), "42", Some(&keyring));
        let reg = put_identity(&e);
        let path = store_path(&root, "42");
        assert!(E2eeStore::is_sealed(&path));
        assert!(keyring.entries.lock().unwrap().contains_key("e2ee:42"));
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("registration_id"));
        // Reopened with the same keyring: the keys are back.
        let again = E2ee::open(Some(&root), "42", Some(&keyring));
        assert_eq!(again.store().local.as_ref().unwrap().registration_id, reg);
        assert!(again.blocked().is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn without_a_keyring_the_store_stays_a_private_file() {
        let root = dir("plain");
        let keyring = FakeKeyring {
            broken: true,
            ..FakeKeyring::default()
        };
        let e = E2ee::open(Some(&root), "42", Some(&keyring));
        let reg = put_identity(&e);
        let path = store_path(&root, "42");
        assert!(!E2eeStore::is_sealed(&path));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // A keyring that works later seals it on the next save.
        let working = FakeKeyring::default();
        let e = E2ee::open(Some(&root), "42", Some(&working));
        assert_eq!(e.store().local.as_ref().unwrap().registration_id, reg);
        let store = e.store();
        e.save(&store);
        drop(store);
        assert!(E2eeStore::is_sealed(&path));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_plain_store_is_sealed_as_soon_as_there_is_a_key() {
        let root = dir("migrate");
        let e = E2ee::open(Some(&root), "42", None);
        let reg = put_identity(&e);
        let path = store_path(&root, "42");
        std::fs::write(path.with_extension("tmp"), "left over").unwrap();
        assert!(!E2eeStore::is_sealed(&path));
        let e = E2ee::open(Some(&root), "42", Some(&FakeKeyring::default()));
        assert!(E2eeStore::is_sealed(&path));
        assert!(!path.with_extension("tmp").exists());
        assert!(!path.with_extension("sealing").exists());
        assert_eq!(e.store().local.as_ref().unwrap().registration_id, reg);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_key_lost_for_good_keeps_the_old_store_aside_and_starts_anew() {
        let root = dir("final");
        let e = E2ee::open(Some(&root), "42", Some(&FakeKeyring::default()));
        put_identity(&e);
        let path = store_path(&root, "42");
        let before = std::fs::read(&path).unwrap();
        let emptied = FakeKeyring {
            final_loss: true,
            ..FakeKeyring::default()
        };
        let e = E2ee::open(Some(&root), "42", Some(&emptied));
        assert!(e.blocked().is_none());
        assert!(e.store().local.is_none());
        let kept = root.join("e2ee").join("42.json.unreadable");
        assert_eq!(std::fs::read(kept).unwrap(), before);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_sealed_store_without_its_key_is_left_alone() {
        let root = dir("locked");
        let keyring = FakeKeyring::default();
        let e = E2ee::open(Some(&root), "42", Some(&keyring));
        put_identity(&e);
        let path = store_path(&root, "42");
        let before = std::fs::read(&path).unwrap();
        for other in [
            FakeKeyring::default(),
            FakeKeyring {
                broken: true,
                ..FakeKeyring::default()
            },
        ] {
            let locked = E2ee::open(Some(&root), "42", Some(&other));
            assert_eq!(locked.blocked(), Some(STORE_LOCKED));
            assert!(locked.store().local.is_none());
            // Saving does not overwrite the sealed file.
            let store = locked.store();
            locked.save(&store);
            drop(store);
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert!(!locked.register);
        }
        // No keyring at all: the same.
        assert_eq!(
            E2ee::open(Some(&root), "42", None).blocked(),
            Some(STORE_LOCKED)
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// On a phone, the stores of accounts that are not signed in are sealed at start-up too.
    #[test]
    fn a_phone_seals_every_accounts_store_at_start_up() {
        let root = dir("startup-seal");
        let plain = [store_path(&root, "42"), store_path(&root, "43")];
        for uid in ["42", "43"] {
            put_identity(&E2ee::open(Some(&root), uid, None));
        }
        std::fs::write(plain[0].with_extension("tmp"), "left over").unwrap();
        // A desktop keyring can be locked or another user's: nothing moves without a sign-in.
        seal_stores(&root, &FakeKeyring::default());
        assert!(plain.iter().all(|p| !E2eeStore::is_sealed(p)));
        let phone = FakeKeyring {
            final_loss: true,
            ..FakeKeyring::default()
        };
        seal_stores(&root, &phone);
        assert!(plain.iter().all(|p| E2eeStore::is_sealed(p)));
        assert!(!plain[0].with_extension("tmp").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
