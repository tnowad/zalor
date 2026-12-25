//! The outbox on disk: what was sent and has not reached the server yet, per account.
//!
//! `outbox/<uid>.json` (0600) lists the queue in sending order; the pictures and files of queued
//! messages are copied to `outbox/<uid>/<local id>/<name>`, so that they can still go after the
//! original was moved, or was only a pasted picture or an Android share's temporary copy.
//! Sign-out removes both ([`crate::real::files::sign_out`]); another account never reads them.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use zalo_client::at_rest::kept::{self, Sealed};

use serde::{Deserialize, Serialize};
use zalor_model::{
    BankCard, ConvId, GifItem, OutLink, Quote, RichText, StickerInfo, StickerSource, Urgency,
};

/// The directory of the files, in the data directory.
pub(crate) const DIR: &str = "outbox";

/// Files larger than this are not copied: the queue keeps their path.
pub(in crate::real) const MAX_COPY_BYTES: u64 = 100 * 1024 * 1024;
/// The copies of one account take no more than this; past it, further files keep their path.
pub(in crate::real) const MAX_COPIES_BYTES: u64 = 500 * 1024 * 1024;

/// `<root>/outbox/<uid>.lock`: held by the one process that sends this account's queue.
pub(in crate::real) fn lock_path(root: &Path, uid: &str) -> Option<PathBuf> {
    path(root, uid).map(|p| p.with_extension("lock"))
}

/// Takes the queue of `uid` for this process: `None` when another process has it, which then
/// is the only one to send and write it. Sign-ins of one process share the lock.
pub(in crate::real) fn lock(root: &Path, uid: &str) -> Option<Arc<File>> {
    static HELD: LazyLock<Mutex<HashMap<PathBuf, Weak<File>>>> = LazyLock::new(Mutex::default);
    let path = lock_path(root, uid)?;
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(file) = held.get(&path).and_then(Weak::upgrade)
        && path.exists()
    {
        return Some(file);
    }
    let open = || -> io::Result<File> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
    };
    let file = match open() {
        Ok(file) => file,
        Err(e) => {
            log::warn!("cannot lock the outbox: {}", e.kind());
            return None;
        }
    };
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return None,
        // A system without file locks (some Android versions) runs one process.
        Err(TryLockError::Error(e)) => log::warn!("no lock for the outbox: {}", e.kind()),
    }
    let file = Arc::new(file);
    held.insert(path, Arc::downgrade(&file));
    Some(file)
}

fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `<root>/outbox/<uid>.json`; `None` for a uid that is not a plain id (never a path).
pub(in crate::real) fn path(root: &Path, uid: &str) -> Option<PathBuf> {
    plain(uid).then(|| root.join(DIR).join(format!("{uid}.json")))
}

/// The disappearing time the user chose for a chat whose own could not be told, and when.
pub(in crate::real) type Choices = HashMap<ConvId, (i64, i64)>;

/// `<root>/outbox/<uid>.times.json`, where those are kept.
pub(in crate::real) fn choices_path(root: &Path, uid: &str) -> Option<PathBuf> {
    path(root, uid).map(|p| p.with_extension("times.json"))
}

/// The files whose sealed form was not to be opened when this process read them. What it
/// writes of them since does not have their content, so it goes beside them, plain, also when
/// the key has arrived meanwhile: until it is taken in ([`behind`]).
static BLIND: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

fn blind(path: &Path) -> bool {
    BLIND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(path)
}

fn set_blind(path: &Path, on: bool) {
    let mut set = BLIND.lock().unwrap_or_else(PoisonError::into_inner);
    if on {
        set.insert(path.to_owned());
    } else {
        set.remove(path);
    }
}

/// Writes `bytes` of a file this process has not seen all of (`None`: nothing is left).
fn write_blind(path: &Path, bytes: Option<&[u8]>) -> Result<(), String> {
    match bytes {
        Some(bytes) => {
            zalo_client::session::write_private_with(path, bytes, true).map_err(|e| e.to_string())
        }
        None => match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
    }
}

/// What the sealed form of `path` holds, for one that was not to be opened when it was read
/// and is now: the caller takes it in and then says so with [`seen`].
fn late(root: &Path, uid: &str, context: &str, path: &Path) -> Option<Vec<u8>> {
    if !blind(path) {
        return None;
    }
    match kept::load(root, uid, context, path).ok()?.sealed {
        Sealed::Content(bytes) => Some(bytes),
        Sealed::Nothing => Some(b"[]".to_vec()),
        Sealed::Unreadable => None,
    }
}

/// The sealed queue that was behind a lock until now; `None` when there is none such.
pub(in crate::real) fn behind(root: &Path, uid: &str) -> Option<Vec<Item>> {
    let bytes = late(root, uid, CONTEXT, &path(root, uid)?)?;
    serde_json::from_slice(&bytes).ok()
}

/// The same for the chosen disappearing times.
pub(in crate::real) fn choices_behind(root: &Path, uid: &str) -> Option<Choices> {
    let bytes = late(root, uid, TIMES_CONTEXT, &choices_path(root, uid)?)?;
    serde_json::from_slice::<Vec<(String, i64, i64)>>(&bytes)
        .ok()
        .map(choices_of)
}

/// The caller has taken in what [`behind`] gave: the next write has all of it.
pub(in crate::real) fn seen(root: &Path, uid: &str) {
    if let Some(path) = path(root, uid) {
        set_blind(&path, false);
    }
}

pub(in crate::real) fn choices_seen(root: &Path, uid: &str) {
    if let Some(path) = choices_path(root, uid) {
        set_blind(&path, false);
    }
}

fn choices_of(kept: Vec<(String, i64, i64)>) -> Choices {
    kept.into_iter()
        .map(|(conv, ttl, at)| (ConvId::new(conv), (ttl, at)))
        .collect()
}

/// The kept choices; none when the file is missing or cannot be read (the user is asked again).
pub(in crate::real) fn read_choices(root: &Path, uid: &str) -> Choices {
    let kept: Option<Vec<(String, i64, i64)>> = choices_path(root, uid)
        .and_then(|p| {
            let kept = kept::load(root, uid, TIMES_CONTEXT, &p).ok()?;
            set_blind(&p, kept.sealed == Sealed::Unreadable);
            Some(kept)
        })
        .and_then(|kept| match (kept.plain, kept.sealed) {
            (Some(bytes), _) | (None, Sealed::Content(bytes)) => Some(bytes),
            (None, _) => None,
        })
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    choices_of(kept.unwrap_or_default())
}

pub(in crate::real) fn save_choices(root: &Path, uid: &str, choices: &Choices) {
    let Some(path) = choices_path(root, uid) else {
        return;
    };
    let kept: Vec<(&str, i64, i64)> = choices
        .iter()
        .map(|(conv, (ttl, at))| (conv.as_str(), *ttl, *at))
        .collect();
    let written = if blind(&path) {
        match serde_json::to_vec(&kept) {
            Ok(bytes) => write_blind(&path, (!kept.is_empty()).then_some(&bytes[..])),
            Err(e) => Err(e.to_string()),
        }
    } else if kept.is_empty() {
        kept::remove(root, uid, TIMES_CONTEXT, &path).map_err(|e| e.to_string())
    } else {
        serde_json::to_vec(&kept)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                kept::save(root, uid, TIMES_CONTEXT, &path, &bytes, true).map_err(|e| e.to_string())
            })
    };
    if let Err(e) = written {
        log::warn!("cannot keep the chosen disappearing times: {e}");
    }
}

/// `<root>/outbox/<uid>/`, where the account's queued files are copied.
pub(in crate::real) fn files_dir(root: &Path, uid: &str) -> Option<PathBuf> {
    plain(uid).then(|| root.join(DIR).join(uid))
}

/// Where a queued message stands, as kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::real) enum Saved {
    Waiting,
    /// Being sent. Found on disk at a start, the answer was lost.
    Sending,
    Unconfirmed,
    Held,
    /// The user says whether it goes with this disappearing time or with none.
    AskTime(i64),
    Failed(String),
}

/// A picture or file of a queued message.
#[derive(Clone, Serialize, Deserialize)]
pub(in crate::real) struct QueuedFile {
    pub local_id: u64,
    pub name: String,
    pub size: u64,
    /// The copy, or the original when it is too large to copy.
    pub path: PathBuf,
    /// It was bytes in memory (pasted, a screenshot, a recording), not a file the user picked.
    pub pasted: bool,
    /// For an original that is not copied: when it was last changed, in milliseconds.
    #[serde(default)]
    pub modified: Option<u64>,
    /// Pixel size of a picture or video (0 when unknown).
    pub width: u32,
    pub height: u32,
}

/// What to send.
#[derive(Clone, Serialize, Deserialize)]
pub(in crate::real) enum Payload {
    Text(String),
    Rich {
        text: RichText,
        quote: Option<Quote>,
        urgency: Option<Urgency>,
    },
    Sticker {
        sticker: StickerInfo,
        source: StickerSource,
    },
    Photos {
        files: Vec<QueuedFile>,
        hd: bool,
    },
    Files(Vec<QueuedFile>),
    Videos {
        files: Vec<QueuedFile>,
        /// Where each video's poster is taken, in milliseconds.
        cover_ms: u32,
    },
    Voice {
        file: QueuedFile,
        duration_ms: u32,
    },
    ContactCard {
        contact: String,
    },
    BankCard(BankCard),
    Link {
        text: RichText,
        link: OutLink,
    },
    Gif(GifItem),
}

impl Payload {
    pub(in crate::real) fn files(&self) -> &[QueuedFile] {
        match self {
            Self::Photos { files, .. } | Self::Files(files) | Self::Videos { files, .. } => files,
            Self::Voice { file, .. } => std::slice::from_ref(file),
            _ => &[],
        }
    }

    pub(in crate::real) fn files_mut(&mut self) -> &mut [QueuedFile] {
        match self {
            Self::Photos { files, .. } | Self::Files(files) | Self::Videos { files, .. } => files,
            Self::Voice { file, .. } => std::slice::from_mut(file),
            _ => &mut [],
        }
    }
}

/// One queued send.
#[derive(Clone, Serialize, Deserialize)]
pub(in crate::real) struct Item {
    pub conv: String,
    /// The `clientId`s it is sent with: one, or one per file of a batch.
    pub ids: Vec<u64>,
    pub queued_at: i64,
    /// Since when it counts as waiting (moved on when the user says "send").
    pub waiting_since: i64,
    /// The chat was known as encrypted when it was written: it never goes in the clear.
    pub encrypted: bool,
    /// It had to wait, so it goes in turn and at a measured pace.
    pub backlog: bool,
    pub state: Saved,
    /// The user stopped it while it was being sent: where it goes if it turns out not to
    /// have left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub or_else: Option<Saved>,
    /// The files the user cancelled while they were on their way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cancelled: Vec<u64>,
    /// The disappearing time the user chose for it, when asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<i64>,
    pub payload: Payload,
}

/// The stored queue; empty when there is none. A file that cannot be read is an error: what
/// it holds must then be neither overwritten nor cleaned up after. One that is not valid is set
/// aside as `<uid>.json.bad`.
///
/// A sealed queue whose key is not at hand stays where it is ([`unread`]) and what is queued
/// meanwhile is kept plain beside it, so that it survives a restart. Once both can be read they
/// are one queue, in which what waited sealed is held for the user to send.
pub(in crate::real) fn read(root: &Path, uid: &str) -> Result<Vec<Item>, ()> {
    let Some(path) = path(root, uid) else {
        return Ok(Vec::new());
    };
    let mut behind = None;
    let stored = kept::load(root, uid, CONTEXT, &path).map(|kept| {
        set_blind(&path, kept.sealed == Sealed::Unreadable);
        match (kept.plain, kept.sealed) {
            (Some(bytes), Sealed::Content(sealed)) => {
                behind = (sealed != bytes).then_some(sealed);
                Some(bytes)
            }
            (Some(bytes), _) | (None, Sealed::Content(bytes)) => Some(bytes),
            (None, _) => None,
        }
    });
    match stored {
        Ok(None) => Ok(Vec::new()),
        Ok(Some(bytes)) => serde_json::from_slice(&bytes)
            .map(|items| join(items, behind.as_deref()))
            .map_err(|e| {
                log::warn!(
                    "the outbox {} is not valid: {}",
                    zalo_redact::file_label(&path),
                    zalo_redact::scrub(&e.to_string())
                );
                if path.exists() {
                    if let Err(e) = fs::rename(&path, path.with_extension("json.bad")) {
                        log::warn!("cannot set the outbox aside: {}", e.kind());
                    }
                } else {
                    set_aside(&kept::sealed_path(&path));
                }
            }),
        Err(e) => {
            log::warn!("cannot read the outbox: {}", e.kind());
            Err(())
        }
    }
}

/// `items` and what only the sealed queue `behind` them holds: nothing of that is sent
/// without the user, since it has waited since before the key went.
fn join(mut items: Vec<Item>, behind: Option<&[u8]>) -> Vec<Item> {
    let behind: Vec<Item> = behind
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
        .unwrap_or_default();
    for mut item in behind {
        if items.iter().all(|i| i.ids != item.ids) {
            if item.state == Saved::Waiting {
                item.state = Saved::Held;
            }
            items.push(item);
        }
    }
    items
}

/// Whether a sealed queue is there that cannot be opened now: its copies are not swept.
pub(in crate::real) fn unread(root: &Path, uid: &str) -> bool {
    path(root, uid).is_some_and(|path| {
        kept::load(root, uid, CONTEXT, &path)
            .map_or(true, |kept| matches!(kept.sealed, Sealed::Unreadable))
    })
}

/// [`read`], with nothing for a queue that cannot be read.
#[cfg(test)]
pub(in crate::real) fn load(root: &Path, uid: &str) -> Vec<Item> {
    read(root, uid).unwrap_or_default()
}

const TIMES_CONTEXT: &str = "outbox-times";

/// What the sealed queue is bound to.
const CONTEXT: &str = "outbox";

fn set_aside(path: &Path) {
    let mut aside = path.as_os_str().to_owned();
    aside.push(".old");
    if let Err(e) = fs::rename(path, aside) {
        log::warn!("cannot set the outbox aside: {}", e.kind());
    }
}

/// Writes the queue (synced: it is what stops a second send after a power cut), removing the
/// file when the queue is empty. Returns whether the disk now says so.
pub(in crate::real) fn save(root: &Path, uid: &str, items: &[Item]) -> bool {
    let Some(path) = path(root, uid) else {
        return true;
    };
    // A test's slow disk and full disk.
    #[cfg(test)]
    {
        if path.with_extension("slow").exists() {
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        if path.with_extension("full").exists() {
            return false;
        }
    }
    if blind(&path) {
        let written = serde_json::to_vec(items)
            .map_err(|e| e.to_string())
            .and_then(|bytes| write_blind(&path, (!items.is_empty()).then_some(&bytes[..])));
        if let Err(e) = &written {
            log::warn!("cannot write the outbox: {e}");
        }
        return written.is_ok();
    }
    if items.is_empty() {
        if let Err(e) = kept::remove(root, uid, CONTEXT, &path) {
            log::warn!("cannot remove the outbox: {}", e.kind());
            return false;
        }
        return true;
    }
    let result = serde_json::to_vec(items)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            kept::save(root, uid, CONTEXT, &path, &bytes, true).map_err(|e| e.to_string())
        });
    if let Err(e) = &result {
        log::warn!("cannot write the outbox: {e}");
    }
    // The rename itself has to outlive a power cut.
    #[cfg(unix)]
    if result.is_ok()
        && let Some(dir) = path.parent()
        && let Err(e) = File::open(dir).and_then(|d| d.sync_all())
    {
        log::warn!("cannot sync the outbox's folder: {}", e.kind());
        return false;
    }
    result.is_ok()
}

/// [`save`], for tests.
#[cfg(test)]
pub(in crate::real) fn save_ok(root: &Path, uid: &str, items: &[Item]) {
    assert!(save(root, uid, items));
}

// `<uid>.ok` stands beside a queue that says what was last asked of it. It is renamed to
// `<uid>.dirty` before something is taken back (a rename needs no room on a full disk), and
// back once the queue is written. A start that finds it dirty asks before anything goes.

/// The queue on disk may not say what the user last did with it.
pub(in crate::real) fn mark_dirty(root: &Path, uid: &str) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let (ok, dirty) = (path.with_extension("ok"), path.with_extension("dirty"));
    if dirty.exists() {
        return;
    }
    if let Err(e) = fs::rename(&ok, &dirty).or_else(|_| File::create(&dirty).map(drop)) {
        log::warn!("cannot mark the outbox: {}", e.kind());
    }
    sync_dir(&path);
}

/// The queue on disk is written as it should be.
pub(in crate::real) fn mark_clean(root: &Path, uid: &str) {
    let Some(path) = path(root, uid) else {
        return;
    };
    let (ok, dirty) = (path.with_extension("ok"), path.with_extension("dirty"));
    if dirty.exists() {
        if let Err(e) = fs::rename(&dirty, &ok) {
            log::warn!("cannot unmark the outbox: {}", e.kind());
        }
    } else if !ok.exists() {
        // Made while there is room, for the rename above.
        let _ = File::create(&ok);
    }
}

pub(in crate::real) fn is_dirty(root: &Path, uid: &str) -> bool {
    path(root, uid).is_some_and(|p| p.with_extension("dirty").exists())
}

fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Err(e) = File::open(dir).and_then(|d| d.sync_all())
    {
        log::warn!("cannot sync the outbox's folder: {}", e.kind());
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Removes the copies of the message `local_id`.
pub(in crate::real) fn remove_copies(root: &Path, uid: &str, local_id: u64) {
    let (Some(plain), Some(sealed)) = (files_dir(root, uid), sealed_files_dir(root, uid)) else {
        return;
    };
    for folder in [
        plain.join(local_id.to_string()),
        sealed.join(local_id.to_string()),
        opened_dir(&sealed, local_id),
    ] {
        if let Err(e) = fs::remove_dir_all(folder)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("cannot remove a queued file: {}", e.kind());
        }
    }
}

/// Removes the copies of messages that are no longer queued, of queued ones what the queue
/// does not name (a kill in the middle of copying leaves both), and every copy opened for a
/// send that did not finish.
pub(in crate::real) fn sweep(root: &Path, uid: &str, items: &[Item]) {
    let dirs = [files_dir(root, uid), sealed_files_dir(root, uid)];
    for dir in dirs.into_iter().flatten() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            sweep_entry(&entry, items);
        }
    }
}

fn sweep_entry(entry: &fs::DirEntry, items: &[Item]) {
    let folder = entry.file_name();
    let kept = folder
        .to_str()
        .and_then(|n| n.parse::<u64>().ok())
        .is_some_and(|id| items.iter().any(|i| i.ids.contains(&id)));
    if !kept {
        if let Err(e) = fs::remove_dir_all(entry.path()) {
            log::warn!("cannot remove a queued file: {}", e.kind());
        }
        return;
    }
    // A link is not followed: what it points at is not zalor's.
    if !entry.file_type().is_ok_and(|t| t.is_dir()) {
        return;
    }
    let named: Vec<&Path> = items
        .iter()
        .flat_map(|i| i.payload.files())
        .map(|f| f.path.as_path())
        .filter(|path| path.starts_with(&folder))
        .collect();
    for file in fs::read_dir(entry.path()).into_iter().flatten().flatten() {
        let path = Path::new(&folder).join(file.file_name());
        if !named.contains(&path.as_path())
            && let Err(e) = fs::remove_file(file.path())
        {
            log::warn!("cannot remove a queued file: {}", e.kind());
        }
    }
}

/// `<root>/outbox/<uid>.files/`: the sealed copies, away from the folder an older zalor cleans
/// of what its queue does not name.
pub(in crate::real) fn sealed_files_dir(root: &Path, uid: &str) -> Option<PathBuf> {
    files_dir(root, uid).map(|dir| dir.with_extension("files"))
}

/// Where a sealed copy is opened for its send.
pub(in crate::real) fn opened_dir(sealed: &Path, local_id: u64) -> PathBuf {
    sealed.join(format!("{local_id}.open"))
}

fn copy_context(local_id: u64) -> String {
    format!("outbox-file/{local_id}")
}

/// Keeps `bytes` sealed as the copy `relative` of the queue whose plain folder is `dir`. `None`
/// when the account has no key.
pub(in crate::real) fn seal_copy(
    dir: &Path,
    local_id: u64,
    relative: &Path,
    bytes: &[u8],
) -> Option<io::Result<()>> {
    let uid = dir.file_name()?.to_str()?;
    let root = dir.parent()?.parent()?;
    zalo_client::at_rest::key(root, uid)?;
    let written = zalo_client::at_rest::seal_blob(root, uid, &copy_context(local_id), bytes)
        .and_then(|sealed| {
            let to = dir.with_extension("files").join(relative);
            zalo_client::session::write_private_with(&to, &sealed, true)
                .map_err(|e| io::Error::other(e.to_string()))
        });
    Some(written)
}

/// The words of the sealed copy `relative`: `Ok(None)` when the copy is not sealed.
pub(in crate::real) fn open_copy(
    dir: &Path,
    local_id: u64,
    relative: &Path,
) -> io::Result<Option<Vec<u8>>> {
    let sealed = dir.with_extension("files").join(relative);
    let bytes = match fs::read(sealed) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let (Some(uid), Some(root)) = (
        dir.file_name().and_then(|n| n.to_str()),
        dir.parent().and_then(Path::parent),
    ) else {
        return Ok(None);
    };
    match zalo_client::at_rest::open_blob(root, uid, &copy_context(local_id), bytes) {
        zalo_client::at_rest::Blob::Bytes { bytes, .. } => Ok(Some(bytes)),
        _ => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

/// Copies made before there was a key are sealed, each removed once its sealed copy reads back.
pub(in crate::real) fn seal_copies(root: &Path, uid: &str, items: &[Item]) {
    if zalo_client::at_rest::key(root, uid).is_some()
        && choices_path(root, uid).is_some_and(|p| p.exists())
    {
        save_choices(root, uid, &read_choices(root, uid));
    }
    let Some(dir) = files_dir(root, uid) else {
        return;
    };
    for file in items.iter().flat_map(|i| i.payload.files()) {
        let plain = dir.join(&file.path);
        if !file.path.is_relative() || !plain.is_file() {
            continue;
        }
        let Ok(bytes) = fs::read(&plain) else {
            continue;
        };
        if matches!(
            seal_copy(&dir, file.local_id, &file.path, &bytes),
            Some(Ok(()))
        ) && open_copy(&dir, file.local_id, &file.path).is_ok_and(|b| b == Some(bytes))
            && let Err(e) = fs::remove_file(&plain)
        {
            log::warn!("cannot remove a plain queued file: {}", e.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64) -> Item {
        Item {
            conv: "u:7".into(),
            ids: vec![id],
            queued_at: 5,
            waiting_since: 5,
            encrypted: false,
            backlog: false,
            chosen: None,
            state: Saved::Waiting,
            or_else: None,
            cancelled: Vec::new(),
            payload: Payload::Text("xin chào".into()),
        }
    }

    #[test]
    fn a_queue_that_is_not_valid_is_set_aside_not_overwritten() {
        let dir = zalo_client::testing::TempDir::new("outbox-bad");
        let root = dir.path();
        let file = path(root, "1").unwrap();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"[{\"conv\":").unwrap();
        assert!(read(root, "1").is_err());
        assert!(file.with_extension("json.bad").exists() && !file.exists());
        assert!(read(root, "1").unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_sweep_does_not_follow_a_link() {
        let dir = zalo_client::testing::TempDir::new("outbox-link");
        let root = dir.path();
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("mine.txt"), b"x").unwrap();
        fs::create_dir_all(files_dir(root, "1").unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, files_dir(root, "1").unwrap().join("1")).unwrap();
        sweep(root, "1", &[item(1)]);
        assert!(outside.join("mine.txt").exists());
    }

    #[test]
    fn per_account_private_and_removed_when_empty() {
        let dir = zalo_client::testing::TempDir::new("outbox-store");
        let root = dir.path();
        assert!(load(root, "1").is_empty());
        save(root, "1", &[item(1), item(2)]);
        assert_eq!(load(root, "1").len(), 2);
        assert!(load(root, "2").is_empty(), "per account");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(root, "1").unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "private");
        }
        for id in [1, 9] {
            fs::create_dir_all(files_dir(root, "1").unwrap().join(id.to_string())).unwrap();
        }
        // Of a queued message, what the queue does not name goes: a copy cut short.
        let half = files_dir(root, "1").unwrap().join("1/half.bin");
        fs::write(&half, b"x").unwrap();
        sweep(root, "1", &load(root, "1"));
        assert!(!half.exists());
        assert!(files_dir(root, "1").unwrap().join("1").exists());
        assert!(!files_dir(root, "1").unwrap().join("9").exists());
        save(root, "1", &[]);
        assert!(!path(root, "1").unwrap().exists());
        assert!(path(root, "../x").is_none() && files_dir(root, "a/b").is_none());
    }
}
