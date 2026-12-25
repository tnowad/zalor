//! The local cache that makes startup instant: the chat list, names, avatar urls and the latest
//! messages of every conversation that was opened, as a folder of files (0600) in the data dir
//! (docs/chat-cache.md).
//!
//! [`restore`] runs before the window opens and before any network call, so the first frame
//! already shows the chat list. [`CacheSaver`] keeps the files current in the background: it
//! sleeps until [`zalor_model::State::changes`] moves ([`zalor_model::State::on_change`]),
//! writes the files whose content changed after at most one interval, and sleeps again. When the user signs out, the account's files are removed. A session
//! that cannot be used (a locked keyring, an expired login) removes nothing, and the files are
//! read back when the account signs in again. A file that cannot be understood is kept aside,
//! never written over.
//!
//! The cache also holds the ids of the hidden chats ([`zalor_model::Snapshot::hidden`]), so
//! they stay out from the first frame: private like the rest of it, never logged, removed with
//! it. A chat hidden on another device since it was written is shown until the server's
//! `hiddenconvers/get-all` answers, which is the first call of the chat list.
//!
//! One folder per account, `<data dir>/chat-cache/<uid>/`, like the original's per-uid stores
//! (`Database/_production/<uid>/`; docs/re/cache-system.md): signing in as another account does
//! not discard this one's chats. The cache of the account of the stored session (else the most
//! recently written one) is restored at start-up. The files of earlier versions,
//! `chat-cache/<uid>.json` and `chat-cache.json`, are moved into the folder.

pub mod history;
mod join;
mod marks;
mod photo_text;
#[cfg(test)]
mod scale_tests;
mod sealed;
pub(crate) use sealed::system_store;
#[cfg(test)]
mod sealed_tests;
mod sign_ins;
mod store;
#[cfg(test)]
mod tests;
mod writer;

use crate::lock_order;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use zalo_client::seal::ASIDE_SUFFIXES;
use zalor_model::{
    CachedMessages, ClientEvent, ConversationKind, Leaving, MessageBody, MsgId, Snapshot, vanish,
};
use zalor_ui::SharedModel;

use store::{Single, beside};
use writer::Writer;

/// Messages kept per conversation: `new_msgcache.msgs_per_conv` of the original (68), the depth
/// it rolls an inactive conversation down to. Conversations are bounded by
/// [`zalor_model::MAX_CACHED_CONVERSATIONS`] (`new_msgcache.max_conv`, 1000). The original's
/// `preload` (15 conversations read into memory at start) has no counterpart: the cache holds
/// only conversations that were opened, all restored at once.
pub const MESSAGES_PER_CONVERSATION: usize = zalor_model::CACHED_MESSAGES;
/// The file of the earliest versions, one for every account.
const LEGACY_FILE: &str = "chat-cache.json";
const DIR_NAME: &str = "chat-cache";
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// `<data dir>`, where the session is. `None` without a home directory.
pub fn data_dir() -> Option<PathBuf> {
    zalo_client::session::data_dir().ok()
}

pub(crate) fn plain(uid: &str) -> bool {
    !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `<data_dir>/chat-cache/<uid>`, the account's folder; `None` for a uid that is not a plain id
/// (never a path).
pub fn path_for(data_dir: &Path, uid: &str) -> Option<PathBuf> {
    plain(uid).then(|| data_dir.join(DIR_NAME).join(uid))
}

/// `<folder>.json`: the whole cache of earlier versions, then the stub left in its place.
fn single_path(folder: &Path) -> PathBuf {
    beside(folder, ".json")
}

/// Where the writer keeps the messages it could not apply.
pub(crate) fn set_aside_dir(data_dir: &Path, uid: &str) -> Option<PathBuf> {
    path_for(data_dir, uid).map(|folder| folder.join(store::ASIDE))
}

/// Whether a sealed cache of `uid` waits for its key, so that what is read now is not all.
pub(crate) fn waiting(data_dir: &Path, uid: &str) -> bool {
    path_for(data_dir, uid).is_some_and(|folder| !waiting_folders(&folder).is_empty())
}

/// The sealed folders that wait to be joined with `folder`: those moved out of the way, and
/// those an older zalor set aside as unreadable (it cannot open sealed files). One that was
/// damaged while plain is kept for whoever wants to look.
fn waiting_folders(folder: &Path) -> Vec<PathBuf> {
    sealed::waiting_names(folder)
        .chain(ASIDE_SUFFIXES.map(|suffix| beside(folder, suffix)))
        .filter(|w| {
            store::read_raw(&w.join(store::INDEX))
                .is_ok_and(|b| zalo_client::at_rest::is_sealed(&b))
        })
        .collect()
}

/// Everything that can hold chats of `uid`: the folder, the file beside it, and what an
/// interrupted write or a damaged file left of either.
pub fn account_paths(data_dir: &Path, uid: &str) -> Vec<PathBuf> {
    let Some(folder) = path_for(data_dir, uid) else {
        return Vec::new();
    };
    let single = single_path(&folder);
    let mut paths = vec![beside(&single, ".tmp")];
    paths.extend(ASIDE_SUFFIXES.map(|suffix| beside(&single, suffix)));
    paths.extend(ASIDE_SUFFIXES.map(|suffix| beside(&folder, suffix)));
    paths.push(beside(&folder, ".new"));
    paths.push(beside(&folder, ".old"));
    paths.extend(sealed::waiting_names(&folder));
    paths.push(beside(&folder, ".joined"));
    paths.extend(history::path_for(data_dir, uid));
    // The folder before the stub: a folder without its stub is removed at the next start.
    paths.push(folder);
    paths.push(single);
    paths
}

/// What [`FILES`] guards.
struct Held {
    /// The folders of the accounts this run has signed out: a look taken before the model
    /// heard of the sign-out must not bring their files back, since the app may end before the
    /// writer looks again.
    signed_out: BTreeSet<PathBuf>,
    /// How many removals there have been.
    removals: u64,
    /// By account folder: a note in `signed-out/` that was there at a later sign-in and could
    /// not be removed. It says nothing of that sign-in.
    older_notes: BTreeMap<PathBuf, Note>,
}

struct Lock {
    held: Mutex<Held>,
    /// How many are waiting for it, so that the writer knows to let them in.
    waiting: AtomicUsize,
}

impl Lock {
    const fn new() -> Self {
        Self {
            held: Mutex::new(Held {
                signed_out: BTreeSet::new(),
                removals: 0,
                older_notes: BTreeMap::new(),
            }),
            waiting: AtomicUsize::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Excludes the writer from whoever else removes account files.
#[cfg(not(test))]
static FILES: Lock = Lock::new();

/// The app has one data folder and so one lock. Tests run many at once, each with a folder of
/// its own: one lock for them all would make each wait for the others' disk.
fn lock_of(data_dir: &Path) -> &'static Lock {
    #[cfg(not(test))]
    {
        let _ = data_dir;
        &FILES
    }
    #[cfg(test)]
    {
        static OF_DIR: Mutex<BTreeMap<PathBuf, &'static Lock>> = Mutex::new(BTreeMap::new());
        let mut locks = OF_DIR.lock().unwrap_or_else(PoisonError::into_inner);
        locks
            .entry(data_dir.to_owned())
            .or_insert_with(|| Box::leak(Box::new(Lock::new())))
    }
}

/// Called between two steps of long work on account files: fails when the work has to stop.
pub(crate) type Pause<'a> = &'a mut dyn FnMut() -> io::Result<()>;

/// Held while account files are written or removed.
pub(crate) struct Files {
    lock: &'static Lock,
    held: MutexGuard<'static, Held>,
    /// After `held`: let go after it.
    order: lock_order::Held,
}

impl Files {
    /// Whether a note says `uid` was signed out (by this app or by `zalor logout`) since its
    /// latest sign-in.
    pub(crate) fn noted(&self, data_dir: &Path, uid: &str) -> bool {
        path_for(data_dir, uid).is_some_and(|folder| {
            note(data_dir, uid)
                .is_some_and(|there| self.held.older_notes.get(&folder) != Some(&there))
        })
    }

    /// `uid` signs in: a note that is still there is of an earlier sign-out. Returns whether
    /// there is none.
    pub(crate) fn outlive_note(&mut self, data_dir: &Path, uid: &str) -> bool {
        let Some(folder) = path_for(data_dir, uid) else {
            return true;
        };
        let there = note(data_dir, uid);
        let none = there.is_none();
        match there {
            Some(there) => self.held.older_notes.insert(folder, there),
            None => self.held.older_notes.remove(&folder),
        };
        none
    }

    pub(crate) fn signed_out(&self, folder: &Path) -> bool {
        self.held.signed_out.contains(folder)
    }

    fn sign_out(&mut self, data_dir: &Path, uid: &str) {
        if let Some(folder) = path_for(data_dir, uid) {
            self.held.signed_out.insert(folder.clone());
            sign_ins::signed_out(&folder);
        }
    }

    /// Whether the sign-in `session` ([`sign_outs`]) of `uid` still stands: not signed out
    /// since, not being signed out now, and not signed out by another process (`zalor logout`),
    /// which leaves the note in `signed-out/`.
    pub(crate) fn stands(&self, data_dir: &Path, uid: &str, session: u64) -> bool {
        path_for(data_dir, uid).is_some_and(|folder| {
            !self.signed_out(&folder)
                && sign_ins::count(&folder) == session
                && !self.noted(data_dir, uid)
        })
    }

    /// Says that files are about to be removed: a write that lets go of the lock on its way
    /// stops instead of going on into what is left.
    pub(crate) fn removing(&mut self) {
        self.held.removals += 1;
    }

    /// Runs long work that lets others have the files wherever it calls its [`Pause`], which
    /// fails once something was removed meanwhile. Returns also whether that happened.
    pub(crate) fn with_pauses<R>(self, work: impl FnOnce(Pause) -> R) -> (R, bool) {
        let mut files = Some(self);
        let mut removed = false;
        let done = work(&mut || {
            let (held, same) = files.take().expect("held").yield_to_others();
            files = Some(held);
            removed |= !same;
            (!removed)
                .then_some(())
                .ok_or_else(|| io::Error::other("account files were removed"))
        });
        (done, removed)
    }

    /// Lets whoever is waiting go first, between two steps of a long write. Returns the lock
    /// again, and whether nothing was removed meanwhile.
    fn yield_to_others(self) -> (Self, bool) {
        let Self { lock, held, order } = self;
        if lock.waiting.load(Ordering::SeqCst) == 0 {
            return (Self { lock, held, order }, true);
        }
        let removals = held.removals;
        drop(held);
        // A released std mutex can be taken straight back, ahead of those waiting.
        while lock.waiting.load(Ordering::SeqCst) > 0 {
            thread::sleep(Duration::from_millis(1));
        }
        let held = lock.lock();
        let same = held.removals == removals;
        (Self { lock, held, order }, same)
    }
}

/// Never taken with the model locked.
pub(crate) fn files(data_dir: &Path) -> Files {
    let lock = lock_of(data_dir);
    let order = lock_order::enter(lock_order::Rank::Files);
    lock.waiting.fetch_add(1, Ordering::SeqCst);
    let held = lock.lock();
    lock.waiting.fetch_sub(1, Ordering::SeqCst);
    Files { lock, held, order }
}

/// [`files`] for the removal of a signed-out account: nothing of it is written from now on,
/// until [`signed_in`].
pub(crate) fn signing_out(data_dir: &Path, uid: &str) -> Files {
    let mut files = files(data_dir);
    files.removing();
    files.sign_out(data_dir, uid);
    files
}

/// How often this run has signed `uid` out. Long work of an account takes this as it starts
/// and writes what is the account's only through [`unless_signed_out`] with it. Takes no lock
/// that the model's lock must not be held for.
pub fn sign_outs(data_dir: &Path, uid: &str) -> u64 {
    path_for(data_dir, uid).map_or(0, |folder| sign_ins::count(&folder))
}

/// Sets `stop` at the sign-out that ends the sign-in `session` of `uid`, at once: for a job
/// that would else notice only at its next step.
pub fn stop_at_sign_out(data_dir: &Path, uid: &str, session: u64, stop: &Arc<AtomicBool>) {
    if let Some(folder) = path_for(data_dir, uid) {
        sign_ins::watch(&folder, session, stop);
    }
}

/// `<data dir>/signed-out/<uid>`: there while an account's files are still to be removed.
pub(crate) fn signed_out_note(data_dir: &Path, uid: &str) -> PathBuf {
    data_dir
        .join(zalo_client::session::SIGNED_OUT_DIR)
        .join(uid)
}

/// What tells one note from the next: when it was written and what it says.
type Note = (Option<SystemTime>, Vec<u8>);

fn note(data_dir: &Path, uid: &str) -> Option<Note> {
    let path = signed_out_note(data_dir, uid);
    let at = fs::metadata(&path).ok()?.modified().ok();
    Some((at, fs::read(path).unwrap_or_default()))
}

/// Runs `write` (which blocks, and takes no lock of the account files) if the sign-in
/// `session` ([`sign_outs`]) of `uid` still stands. A sign-out removes the files before it or
/// after it. Never called with the model locked.
pub fn unless_signed_out<R>(
    data_dir: &Path,
    uid: &str,
    session: u64,
    write: impl FnOnce() -> R,
) -> Option<R> {
    let files = files(data_dir);
    files.stands(data_dir, uid, session).then(write)
}

/// Marks `uid` as signing out, as the removal of its files does, and removes nothing. For
/// tests of what must then write nothing.
#[doc(hidden)]
pub fn mark_signed_out(data_dir: &Path, uid: &str) {
    files(data_dir).sign_out(data_dir, uid);
}

/// `uid` has signed in again: its cache is wanted.
pub(crate) fn signed_in(data_dir: &Path, uid: &str) {
    if let Some(folder) = path_for(data_dir, uid) {
        files(data_dir).held.signed_out.remove(&folder);
    }
}

fn remove_account(data_dir: &Path, uid: &str) {
    let mut files = files(data_dir);
    files.removing();
    for path in account_paths(data_dir, uid) {
        store::remove_path(&path);
    }
}

/// Whether the folder is still wanted: its stub is where an earlier version would have left it.
/// That version removes it when the account signs out or its data is removed.
fn has_stub(folder: &Path) -> bool {
    let single = single_path(folder);
    fs::symlink_metadata(&single).is_ok()
        || ASIDE_SUFFIXES
            .iter()
            .any(|suffix| fs::symlink_metadata(beside(&single, suffix)).is_ok())
}

/// Reads the cache at `folder` ([`path_for`]) and changes nothing. A missing or unreadable one
/// gives `None`; a damaged conversation is left out.
pub fn load(folder: &Path) -> Option<Snapshot> {
    match store::read_single(&single_path(folder)) {
        Single::Cache(snapshot) => Some(*snapshot),
        _ if has_stub(folder) => store::read_folder(folder).ok().map(|f| f.snapshot),
        _ => None,
    }
}

/// The account's cache as one document, for an export: what `<uid>.json` holds when it is a
/// whole cache (or nothing this version knows), else the folder put together.
pub fn export(data_dir: &Path, uid: &str) -> Option<Vec<u8>> {
    let folder = path_for(data_dir, uid)?;
    let single = single_path(&folder);
    match store::read_single(&single) {
        Single::Cache(_) | Single::Unreadable => store::read_file(&single).ok(),
        Single::Stub(_) | Single::Missing => serde_json::to_vec(&load(&folder)?).ok(),
    }
}

/// Something that cannot be understood could not be moved out of the way: nothing may be
/// written for this account.
struct InTheWay;

/// Before the cache of an account that is about to take over is read: its key, when it is sealed.
/// Without it the read would take the folder for one it cannot use.
/// It blocks for as long as the secret store does.
pub(crate) fn fetch_key(
    data_dir: &Path,
    uid: &str,
    keyring: Option<Arc<dyn zalo_client::session::SecretBackend>>,
) {
    sealed::fetch_key_now(data_dir, uid, keyring);
}

/// [`load`] for the account that is going to write: what cannot be understood is set aside.
fn open_account(data_dir: &Path, uid: &str) -> Result<Option<Snapshot>, InTheWay> {
    let Some(folder) = path_for(data_dir, uid) else {
        return Ok(None);
    };
    let aside = |path: &Path| {
        if store::set_aside(path) {
            Ok(())
        } else {
            Err(InTheWay)
        }
    };
    let single = single_path(&folder);
    if !sealed::step_aside(&folder) {
        return Err(InTheWay);
    }
    match store::read_single(&single) {
        Single::Cache(mut snapshot) => {
            keep_older(&folder, &mut snapshot);
            return Ok(Some(*snapshot));
        }
        Single::Unreadable => aside(&single)?,
        Single::Stub(_) | Single::Missing => {}
    }
    if !has_stub(&folder) {
        return Ok(None);
    }
    match store::read_folder(&folder) {
        Ok(read) => {
            for damaged in &read.damaged {
                aside(damaged)?;
            }
            Ok(Some(read.snapshot))
        }
        Err(store::Unusable::Damaged) => aside(&folder).map(|()| None),
        Err(store::Unusable::Empty) => Ok(None),
    }
}

/// Takes over from the folder what is nowhere else, when an earlier version has run since it
/// was written: that one started empty, and its cache is taken as the newest. Stars exist only
/// on this computer, and 1-1 messages have no history on the server, so the queue that
/// delivered them does not send them again. Group history is fetched again. A disappearing
/// message whose time has passed, and what has been recalled since, stay gone.
fn keep_older(folder: &Path, newer: &mut Snapshot) {
    let Ok(older) = store::read_folder(folder) else {
        return;
    };
    merge_older(&older.snapshot, newer);
}

/// Adds to `newer` what only `older` holds (see [`keep_older`]).
fn merge_older(older: &Snapshot, newer: &mut Snapshot) {
    let now = now_ms();
    let ttls: HashMap<&MsgId, i64> = [&older.vanish, &newer.vanish]
        .into_iter()
        .flat_map(|v| v.messages.iter().map(|(id, ttl)| (id, *ttl)))
        .collect();
    let recalled: HashSet<&MsgId> = newer
        .messages
        .iter()
        .flat_map(|chat| &chat.messages)
        .filter(|m| m.body == MessageBody::Recalled)
        .map(|m| &m.server_id)
        .collect();
    // A star of a disappearing message is not taken over at all: its copy would outlive it.
    let stars: Vec<_> = older
        .starred
        .iter()
        .filter(|s| !ttls.contains_key(&s.server_id) && !recalled.contains(&s.server_id))
        .cloned()
        .collect();
    let mut kept_ttls = Vec::new();
    let mut kept_marks = Vec::new();
    let mut kept = Vec::new();
    for chat in &older.messages {
        let Some(conversation) = older.conversations.iter().find(|c| c.id == chat.conv) else {
            continue;
        };
        if !matches!(conversation.kind, ConversationKind::Direct { .. }) {
            continue;
        }
        let have: HashSet<&MsgId> = newer
            .messages
            .iter()
            .filter(|c| c.conv == chat.conv)
            .flat_map(|c| &c.messages)
            .map(|m| &m.server_id)
            .collect();
        let messages: Vec<_> = chat
            .messages
            .iter()
            .filter(|m| !have.contains(&m.server_id))
            .filter(|m| {
                let ttl = ttls.get(&m.server_id).copied().unwrap_or(0);
                !vanish::expired(ttl, m.ts, now)
            })
            .cloned()
            .collect();
        if messages.is_empty() {
            continue;
        }
        for message in &messages {
            if let Some(ttl) = ttls.get(&message.server_id) {
                kept_ttls.push((message.server_id.clone(), *ttl));
            }
            if older.unencrypted.contains(&message.server_id) {
                kept_marks.push(message.server_id.clone());
            }
        }
        kept.push((conversation.clone(), messages));
    }
    // Kept on this computer only: taken over when the newer cache says nothing.
    if newer.organizer.is_empty() {
        let mut organizer = older.organizer.clone();
        for chat in &newer.messages {
            for message in chat
                .messages
                .iter()
                .filter(|m| m.body == MessageBody::Recalled)
            {
                organizer
                    .collections
                    .drop_message(&chat.conv, Some(&message.server_id));
            }
        }
        newer.organizer = organizer;
    }
    if newer.arrangement.is_empty() {
        newer.arrangement = older.arrangement.clone();
    }
    // A star that is there already is not added twice.
    newer.starred.extend(stars);
    newer.vanish.messages.extend(kept_ttls);
    newer.unencrypted.extend(kept_marks);
    for (conversation, messages) in kept {
        let conv = conversation.id.clone();
        if newer.conversations.iter().all(|c| c.id != conv) {
            newer.conversations.push(conversation);
        }
        match newer.messages.iter_mut().find(|c| c.conv == conv) {
            Some(chat) => chat.messages.extend(messages),
            None => newer.messages.push(CachedMessages { conv, messages }),
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Replaces the account's cache with `snapshot`.
pub fn save(folder: &Path, snapshot: &Snapshot) -> io::Result<()> {
    let [new, old] = [".new", ".old"].map(|suffix| beside(folder, suffix));
    store::remove_path(&new);
    store::remove_path(&old);
    store::write_folder(&new, snapshot)?;
    // The stub first: the folder is never there without it.
    store::write_file(&single_path(folder), &store::stub(snapshot.hidden.clone())?)?;
    if fs::symlink_metadata(folder).is_ok() {
        fs::rename(folder, &old)?;
    }
    fs::rename(&new, folder)?;
    // Whoever calls removes the file this replaces: the folder has to be on the disk first.
    if let Some(caches) = folder.parent() {
        store::sync_dir(caches)?;
        if let Some(data) = caches.parent() {
            store::sync_dir(data)?;
        }
    }
    store::remove_path(&old);
    Ok(())
}

/// The accounts that have a cache, and when each was last written.
fn accounts(data_dir: &Path) -> BTreeSet<(Option<SystemTime>, String)> {
    let Ok(entries) = fs::read_dir(data_dir.join(DIR_NAME)) else {
        return BTreeSet::new();
    };
    let names: BTreeSet<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|name| {
            let uid = name.strip_suffix(".json").unwrap_or(&name);
            plain(uid).then(|| uid.to_owned())
        })
        .collect();
    let modified = |path: &Path| fs::symlink_metadata(path).ok()?.modified().ok();
    names
        .into_iter()
        .filter_map(|uid| {
            let folder = path_for(data_dir, &uid)?;
            let at = modified(&folder).max(modified(&single_path(&folder)));
            Some((at, uid))
        })
        .collect()
}

/// Removes what interrupted writes left. A folder whose stub an earlier version removed (at
/// its sign-out, or when it could not use the session) is set aside: nothing of it is shown,
/// and it is deleted with the account's other files.
fn tidy(data_dir: &Path) {
    // Beside the folders, and of the earliest file: text that nothing else would remove.
    let caches = data_dir.join(DIR_NAME);
    for name in store::temporary_files(&caches) {
        store::remove_path(&caches.join(name));
    }
    store::remove_path(&beside(&data_dir.join(LEGACY_FILE), ".tmp"));
    for (_, uid) in accounts(data_dir) {
        let Some(folder) = path_for(data_dir, &uid) else {
            continue;
        };
        let [new, old] = [".new", ".old"].map(|suffix| beside(&folder, suffix));
        store::remove_path(&new);
        store::remove_path(&beside(&folder, ".joined"));
        if fs::symlink_metadata(&folder).is_ok() {
            store::remove_path(&old);
        } else if store::is_real_dir(&old)
            && let Err(e) = fs::rename(&old, &folder)
        {
            log::warn!("cannot put the chat cache back: {}", e.kind());
        }
        if store::is_real_dir(&folder) && !has_stub(&folder) {
            store::set_aside(&folder);
        }
    }
}

/// The account to restore at start-up: the stored session's, else the one whose cache was
/// written last (the account that was signed in when the session was lost). Never one that was
/// signed out from outside the app (`zalor logout`): its files are about to be removed.
fn startup_account(data_dir: &Path) -> Option<String> {
    let session = zalo_client::session::FileSessionStore::new(
        data_dir.join(zalo_client::session::SESSION_FILE),
    );
    let signed_out = |uid: &str| signed_out_note(data_dir, uid).exists();
    session
        .stored_uid()
        .filter(|uid| !signed_out(uid))
        .or_else(|| {
            accounts(data_dir)
                .into_iter()
                .rev()
                .map(|(_, uid)| uid)
                .find(|uid| !signed_out(uid))
        })
}

/// Moves the single cache file of the earliest versions to its account, unless that account
/// already has a cache. An unreadable one is set aside.
fn adopt_legacy(data_dir: &Path) {
    let legacy = data_dir.join(LEGACY_FILE);
    let snapshot = match store::read_single(&legacy) {
        Single::Cache(snapshot) => snapshot,
        Single::Missing => return,
        Single::Stub(_) | Single::Unreadable => {
            store::set_aside(&legacy);
            return;
        }
    };
    if let Some(folder) = path_for(data_dir, snapshot.account.user_id.as_str())
        && load(&folder).is_none()
        // A folder that gives nothing is damaged or lost its stub: `save` would delete it.
        && let Err(e) = keep_folder(&folder).and_then(|()| save(&folder, &snapshot)).and_then(|()| {
            load(&folder)
                .map(drop)
                .ok_or_else(|| io::Error::other("it does not read back"))
        })
    {
        log::warn!("cannot move the chat cache: {}", e.kind());
        return;
    }
    store::remove_path(&legacy);
}

/// Moves the folder, if there is one, out of the way of a new one.
fn keep_folder(folder: &Path) -> io::Result<()> {
    if fs::symlink_metadata(folder).is_ok() && !store::set_aside(folder) {
        return Err(io::Error::other("the old folder is in the way"));
    }
    Ok(())
}

/// Puts the cached chat list of the account that starts into the model. Sends no command, so
/// nothing touches the network. Returns the account's id when there was a cache.
pub fn restore(model: &SharedModel, data_dir: &Path) -> Option<String> {
    restore_with(model, data_dir, sealed::system_store())
}

/// [`restore`] with the store the key of a sealed cache comes from.
fn restore_with(
    model: &SharedModel,
    data_dir: &Path,
    keyring: Option<Arc<dyn zalo_client::session::SecretBackend>>,
) -> Option<String> {
    tidy(data_dir);
    adopt_legacy(data_dir);
    let uid = startup_account(data_dir)?;
    sealed::fetch_key(data_dir, &uid, keyring);
    let Ok(Some(snapshot)) = open_account(data_dir, &uid) else {
        return None;
    };
    log::info!(
        "chat cache: {} conversation(s), {} with messages",
        snapshot.conversations.len(),
        snapshot.messages.len()
    );
    let uid = snapshot.account.user_id.as_str().to_owned();
    // `apply` of a `Restored` event never returns follow-up commands.
    model
        .lock()
        .state_mut()
        .apply(ClientEvent::Restored(Box::new(snapshot)));
    Some(uid)
}

/// What wakes the writer.
enum Ask {
    Changed,
    /// Another account takes over: this is what the one before had, written at once.
    Leaving(Box<Leaving>),
    /// Write now, then answer.
    Flush(Sender<()>),
    Stop,
}

/// Asks the writer to save without waiting for its interval: the app is being paused.
#[derive(Clone)]
pub struct CacheFlush(Sender<Ask>);

impl CacheFlush {
    /// Writes what changed, waiting for it at most `wait`.
    pub fn flush(&self, wait: Duration) {
        let (done, written) = mpsc::channel();
        if self.0.send(Ask::Flush(done)).is_ok() {
            let _ = written.recv_timeout(wait);
        }
    }
}

/// The background writer.
pub struct CacheSaver {
    ask: Sender<Ask>,
    handle: Option<JoinHandle<()>>,
    /// Writes looked at.
    #[cfg(test)]
    ticks: Arc<std::sync::atomic::AtomicUsize>,
}

impl CacheSaver {
    /// Saves into `data_dir`, one folder per account; `restored` is the account [`restore`]
    /// found.
    pub fn spawn(
        model: SharedModel,
        data_dir: PathBuf,
        restored: Option<String>,
    ) -> io::Result<Self> {
        Self::spawn_every(SAVE_INTERVAL, model, data_dir, restored)
    }

    fn spawn_every(
        interval: Duration,
        model: SharedModel,
        data_dir: PathBuf,
        restored: Option<String>,
    ) -> io::Result<Self> {
        let (ask, rx) = mpsc::channel();
        // Set while a wake-up is under way, so that many changes send one. The first is for
        // what is there already.
        let pending = Arc::new(AtomicBool::new(true));
        ask.send(Ask::Changed).ok();
        let (signal, raised) = (ask.clone(), Arc::clone(&pending));
        model.lock().state_mut().on_change(Arc::new(move || {
            if !raised.swap(true, Ordering::SeqCst) {
                signal.send(Ask::Changed).ok();
            }
        }));
        // The account whose sealed cache may have to be taken in before anybody signs in.
        let at_start = startup_account(&data_dir);
        let late = restored.is_none()
            && at_start.as_deref().is_some_and(|uid| {
                path_for(&data_dir, uid).is_some_and(|folder| {
                    store::read_raw(&folder.join(store::INDEX))
                        .is_ok_and(|b| zalo_client::at_rest::is_sealed(&b))
                })
            });
        // What `restore` put into the model is as current as the model is now.
        let account = restored.map(|uid| (uid, model.lock().state().data_epoch()));
        #[cfg(test)]
        let ticks = Arc::<std::sync::atomic::AtomicUsize>::default();
        #[cfg(test)]
        let counted = Arc::clone(&ticks);
        // Before any event is applied: nothing is acknowledged that was not handed here.
        model.lock().state_mut().keep_save_marks();
        model.lock().state_mut().keep_history();
        let leaving = ask.clone();
        model.lock().state_mut().on_leave(Arc::new(move |parted| {
            leaving.send(Ask::Leaving(Box::new(parted))).ok();
        }));
        let handle = thread::Builder::new()
            .name("zalor-cache".into())
            .spawn(move || {
                let mut writer = Writer::new(account);
                writer.at_start = at_start;
                writer.late = late;
                let mut retry = false;
                let started = std::time::Instant::now();
                loop {
                    // The chats follow the key closely; a key that takes longer than the wait
                    // for it, or never comes, is looked for at the usual pace.
                    let pause = if writer.late && started.elapsed() < sealed::KEY_WAIT {
                        interval.min(Duration::from_millis(100))
                    } else {
                        interval
                    };
                    let next = wait(&rx, pause, retry || writer.late);
                    // Before reading the model: a change from here on wakes it again.
                    pending.store(false, Ordering::SeqCst);
                    // Before the look: were it the same account again, the model is newer.
                    let next = match next {
                        Next::Leaving(parted) => {
                            writer.leave(&data_dir, *parted);
                            Next::Write
                        }
                        next => next,
                    };
                    // Looked at again after a while for as long as something waits for a key.
                    retry = !writer.tick(&model, &data_dir) || writer.awaits(&model, &data_dir);
                    #[cfg(test)]
                    counted.fetch_add(1, Ordering::SeqCst);
                    match next {
                        Next::Write | Next::Leaving(_) => {}
                        Next::Answer(done) => drop(done.send(())),
                        Next::Stop => break,
                    }
                }
            })?;
        Ok(Self {
            ask,
            handle: Some(handle),
            #[cfg(test)]
            ticks,
        })
    }

    pub fn flusher(&self) -> CacheFlush {
        CacheFlush(self.ask.clone())
    }

    /// Writes any last changes and stops.
    pub fn finish(mut self) {
        self.ask.send(Ask::Stop).ok();
        if self.handle.take().is_some_and(|h| h.join().is_err()) {
            log::warn!("the cache thread panicked");
        }
    }
}

/// Dropped without [`CacheSaver::finish`], it still writes once more and stops.
impl Drop for CacheSaver {
    fn drop(&mut self) {
        self.ask.send(Ask::Stop).ok();
    }
}

/// What the writer does once it has looked.
enum Next {
    Write,
    Leaving(Box<Leaving>),
    Answer(Sender<()>),
    Stop,
}

/// Sleeps until there is something to write and `interval` has passed since, or until somebody
/// does not want to wait.
fn wait(rx: &Receiver<Ask>, interval: Duration, retry: bool) -> Next {
    if !retry {
        match rx.recv() {
            Ok(Ask::Changed) => {}
            Ok(Ask::Leaving(snapshot)) => return Next::Leaving(snapshot),
            Ok(Ask::Flush(done)) => return Next::Answer(done),
            Ok(Ask::Stop) | Err(_) => return Next::Stop,
        }
    }
    match rx.recv_timeout(interval) {
        Ok(Ask::Changed) | Err(RecvTimeoutError::Timeout) => Next::Write,
        Ok(Ask::Leaving(snapshot)) => Next::Leaving(snapshot),
        Ok(Ask::Flush(done)) => Next::Answer(done),
        Ok(Ask::Stop) | Err(RecvTimeoutError::Disconnected) => Next::Stop,
    }
}
