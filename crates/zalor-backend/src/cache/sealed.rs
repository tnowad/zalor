//! The chat cache sealed on this device ([`zalo_client::at_rest`], docs/history.md): every file
//! of an account's folder is one sealed blob bound to its name. Plain and sealed files are told
//! apart by their first bytes, so a folder changes over file by file.
//!
//! A folder that cannot be opened now (the key is missing, late or another) is never written
//! over. While its key is being asked for it stays where it is; after a refusal, or a wait that
//! ran out, it is moved to `<uid>.sealed` and a plain one is made. Once the key is there, in this
//! run or a later one, the writer joins the two ([`super::join`]).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use zalo_client::at_rest::{self, Blob};
use zalo_client::session::SecretBackend;

use super::store::{self, beside};
use super::{DIR_NAME, path_for};

/// The suffix of a folder waiting for its key.
pub(super) const WAITING: &str = ".sealed";

/// How long a sealed folder is left where it is for a key that has been asked for.
pub(super) const KEY_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });

/// The fetches under way, and until when each is waited for.
static ASKED: LazyLock<Mutex<HashMap<(PathBuf, String), Instant>>> = LazyLock::new(Mutex::default);

fn asked() -> MutexGuard<'static, HashMap<(PathBuf, String), Instant>> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the secret store may still answer for the sealed cache `folder`.
fn awaited(folder: &Path) -> bool {
    let index = folder.join(store::INDEX);
    let Some((root, uid, _)) = owner(&index) else {
        return false;
    };
    asked()
        .get(&(root.to_owned(), uid.to_owned()))
        .is_some_and(|until| Instant::now() < *until)
}

/// Whose cache `path` is a file of: the data directory, the account and the file's name.
fn owner(path: &Path) -> Option<(&Path, &str, String)> {
    let name = path.file_name()?.to_str()?;
    let mut folder = path.parent()?;
    let mut name = name.to_owned();
    // What could not be applied is in a folder of its own.
    if folder.file_name()? == store::ASIDE {
        name = format!("{}/{name}", store::ASIDE);
        folder = folder.parent()?;
    }
    let caches = folder.parent()?;
    if caches.file_name()? != DIR_NAME {
        return None;
    }
    // `<uid>`, or `<uid>.new`, `.sealed` and the like.
    let uid = folder.file_name()?.to_str()?.split('.').next()?;
    Some((caches.parent()?, uid, name))
}

fn context(name: &str) -> String {
    format!("chat-cache/{name}")
}

/// The words of the file at `path`, of which `bytes` were read. `PermissionDenied` when they
/// are sealed and the key is not at hand.
pub(super) fn open(path: &Path, bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    let Some((root, uid, name)) = owner(path) else {
        return Ok(bytes);
    };
    match at_rest::open_blob(root, uid, &context(&name), bytes) {
        Blob::Bytes { bytes, .. } => Ok(bytes),
        Blob::Locked => Err(io::ErrorKind::PermissionDenied.into()),
        Blob::Damaged => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// What to put in the file `path` for it to hold `bytes`.
pub(super) fn seal(path: &Path, bytes: &[u8]) -> io::Result<Vec<u8>> {
    match owner(path) {
        Some((root, uid, name)) => at_rest::seal_blob(root, uid, &context(&name), bytes),
        None => Ok(bytes.to_vec()),
    }
}

/// Seals the files of `folder` that are still plain.
pub(super) fn seal_folder(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let Some((root, uid, _)) = owner(&path) else {
            return Ok(());
        };
        if at_rest::key(root, uid).is_none() {
            return Ok(());
        }
        if entry.file_type()?.is_dir() && entry.file_name() == store::ASIDE {
            seal_folder(&path)?;
        } else if entry.file_type()?.is_file() && !at_rest::is_sealed(&store::read_raw(&path)?) {
            store::write_file(&path, &store::read_raw(&path)?)?;
        }
    }
    Ok(())
}

/// Whether the folder holds a cache that cannot be opened now.
fn locked(folder: &Path) -> bool {
    store::read_file(&folder.join(store::INDEX))
        .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
}

/// How many sealed folders can wait for their key at once.
const WAITING_FOLDERS: u32 = 10;

/// The names a sealed folder can wait under.
pub(super) fn waiting_names(folder: &Path) -> impl Iterator<Item = PathBuf> {
    (0..WAITING_FOLDERS).map(move |n| match n {
        0 => beside(folder, WAITING),
        n => beside(folder, &format!("{WAITING}.{n}")),
    })
}

/// Moves a folder that cannot be opened now out of the way of this run's writes. `false` when
/// it is still in the way, and nothing may be written.
pub(super) fn step_aside(folder: &Path) -> bool {
    if !locked(folder) {
        return true;
    }
    // Left in place, and nothing written, while the answer may still come.
    if awaited(folder) {
        return false;
    }
    // Looked at again: the key may have arrived between the two.
    if !locked(folder) {
        return true;
    }
    let Some(free) = waiting_names(folder).find(|w| fs::symlink_metadata(w).is_err()) else {
        return false;
    };
    match fs::rename(folder, free) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("cannot keep the sealed chat cache aside: {}", e.kind());
            false
        }
    }
}

/// Whether the account's cache is sealed and its key still has to be had.
fn wants_key(data_dir: &Path, uid: &str) -> bool {
    at_rest::key(data_dir, uid).is_none()
        && path_for(data_dir, uid).is_some_and(|folder| {
            std::iter::once(folder.clone())
                .chain(waiting_names(&folder))
                .any(|f| {
                    store::read_raw(&f.join(store::INDEX)).is_ok_and(|b| at_rest::is_sealed(&b))
                })
        })
}

/// [`fetch_key`] that waits for the store: for a caller that may, and bounds the wait itself.
pub(super) fn fetch_key_now(data_dir: &Path, uid: &str, keyring: Option<Arc<dyn SecretBackend>>) {
    let Some(keyring) = keyring.filter(|_| wants_key(data_dir, uid)) else {
        return;
    };
    if at_rest::account::open(data_dir, uid, Some(&*keyring)).is_err() {
        log::warn!("the chat cache is sealed and its key is not at hand");
    }
}

/// Asks for the key of `uid` when a sealed cache of it is there, without waiting: the window
/// comes first, and the writer takes the chats in once the key is registered.
pub(super) fn fetch_key(data_dir: &Path, uid: &str, keyring: Option<Arc<dyn SecretBackend>>) {
    let Some(keyring) = keyring.filter(|_| wants_key(data_dir, uid)) else {
        return;
    };
    let (root, uid): (PathBuf, String) = (data_dir.to_owned(), uid.to_owned());
    asked().insert((root.clone(), uid.clone()), Instant::now() + KEY_WAIT);
    drop(std::thread::spawn(move || {
        if at_rest::account::open(&root, &uid, Some(&*keyring)).is_err() {
            log::warn!("the chat cache is sealed and its key is not at hand");
        }
        asked().remove(&(root, uid));
    }));
}

/// The secret store of this device.
#[cfg_attr(
    not(target_os = "android"),
    allow(clippy::unnecessary_wraps, reason = "a phone may have none")
)]
pub(crate) fn system_store() -> Option<Arc<dyn SecretBackend>> {
    #[cfg(target_os = "android")]
    {
        zalo_client::seal::SealedSecrets::installed()
            .ok()
            .flatten()
            .map(|s| Arc::new(s) as _)
    }
    #[cfg(not(target_os = "android"))]
    {
        Some(Arc::new(zalo_client::session::KeyringBackend::default()))
    }
}
