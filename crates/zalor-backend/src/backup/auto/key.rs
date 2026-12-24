//! The key derived from the passphrase: kept in the system's secret store (the desktop's keyring,
//! the phone's Keystore), or else only in memory. No file of zalor's holds it in the clear.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use zalo_client::session::SecretBackend;

use crate::backup::archive::Key;

/// The name of `uid`'s entry.
fn account(uid: &str) -> String {
    format!("backup-key:{uid}")
}

/// The stored form: with the salt, so that a key is never used with another one.
fn text(key: &Key) -> String {
    format!("{}.{}", STANDARD.encode(key.salt), STANDARD.encode(key.key))
}

/// A key from its base64 salt and key.
pub(super) fn parse(salt: &str, key: &str) -> Option<Key> {
    Some(Key {
        salt: STANDARD.decode(salt).ok()?.try_into().ok()?,
        key: STANDARD.decode(key).ok()?.try_into().ok()?,
    })
}

/// Stores `key` and reads it back; false when it is not kept there.
pub(super) fn keep(secrets: Option<&dyn SecretBackend>, uid: &str, key: &Key) -> bool {
    let Some(secrets) = secrets else {
        return false;
    };
    let name = account(uid);
    let text = text(key);
    let kept = secrets
        .set(&name, &text)
        .and_then(|()| secrets.get(&name))
        .map(|back| back.as_deref() == Some(text.as_str()));
    match kept {
        Ok(kept) => kept,
        Err(e) => {
            log::warn!("the backup key is not stored: {e}");
            false
        }
    }
}

/// The stored key of `uid` for the salt `salt`.
pub(super) fn kept(secrets: Option<&dyn SecretBackend>, uid: &str, salt: &str) -> Option<Key> {
    match secrets?.get(&account(uid)) {
        Ok(text) => {
            let text = text?;
            let (of, key) = text.split_once('.')?;
            parse(of, key).filter(|_| of == salt)
        }
        Err(e) => {
            log::warn!("the backup key cannot be read: {e}");
            None
        }
    }
}

/// Removes the stored key of `uid`: its sign-out.
pub fn forget(secrets: &dyn SecretBackend, uid: &str) -> zalo_client::Result<()> {
    secrets.delete(&account(uid))
}
