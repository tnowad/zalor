//! One key store, several processes (a second window, another program, an old instance that
//! is still closing). Every read-change-write holds the lock of `<uid>.lock`, beside the
//! store, and nothing keeps it longer than that; the system drops it when a process dies. The
//! lock file holds a random stamp, new with every write: a copy in memory whose stamp differs
//! is read again before it is used, so an older copy is never written over a newer one.
//!
//! What this process changed and could not write is dropped when it takes the newer file. So
//! nothing encrypted may leave the computer before [`E2ee::save`] said it is written, and
//! after such a drop nothing received is acknowledged until the next start.

use crate::lock_order;
use std::cell::Cell;
use std::fs::{File, TryLockError};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

use super::{E2ee, E2eeStore, OsRng, PoisonError, REPLACED, RngCore, SetupStep, Vault};

/// How long a use of the store waits for another process: far above one write. One that holds
/// the lock longer is stuck; this process then goes on with its copy and writes nothing.
pub(super) const WAIT: Duration = Duration::from_secs(1);
/// The wait once a wait was in vain, so that receiving does not stop for every message.
const WAIT_AGAIN: Duration = Duration::from_millis(5);
/// What a process that has just written leaves free before it takes the lock again, so that
/// one writing without pause cannot keep another out; a waiting one looks more often.
const GAP: Duration = Duration::from_millis(3);
const LOOK: Duration = Duration::from_millis(1);
/// Reads of the file without the lock before it counts as unreadable, and between two.
const READS: u32 = 5;
const READ_AGAIN: Duration = Duration::from_millis(10);
/// The wait when the store is opened: the other process may be asking the keyring.
pub(in crate::real) const WAIT_OPEN: Duration = Duration::from_secs(10);

/// A test's other process that is to write however slow the machine is: it waits as long as it
/// takes, where the app gives up after [`WAIT`].
#[cfg(test)]
static PATIENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The lock file of one store.
#[derive(Default)]
pub(super) struct Gate {
    file: Option<File>,
    stuck: bool,
    /// A write was made under the lock that is held.
    wrote: Cell<bool>,
    /// When the lock was let go after a write.
    released: Option<Instant>,
}

impl Gate {
    /// Takes the lock of the store at `path`, waiting at most `wait`. `false`: not taken.
    pub(super) fn lock(&mut self, path: &Path, wait: Duration) -> bool {
        // Opened each time: a lock file that was removed must not leave two processes holding
        // the locks of two different files.
        self.file = None;
        let file = match open_lock(&path.with_extension("lock")) {
            Ok(file) => self.file.insert(file),
            Err(e) => {
                log::warn!("e2ee: cannot open the key store's lock: {}", e.kind());
                return false;
            }
        };
        let wait = if self.stuck { WAIT_AGAIN } else { wait };
        #[cfg(test)]
        let wait = if PATIENT.load(Ordering::SeqCst) {
            Duration::MAX
        } else {
            wait
        };
        if let Some(since) = self.released.take() {
            std::thread::sleep(GAP.saturating_sub(since.elapsed()));
        }
        let from = Instant::now();
        let mut pause = Duration::from_micros(200);
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if from.elapsed() < wait => {
                    std::thread::sleep(pause);
                    pause = (pause * 2).min(LOOK);
                }
                Err(TryLockError::WouldBlock) => {
                    if !self.stuck {
                        log::warn!("e2ee: another process holds the key store");
                    }
                    self.stuck = true;
                    return false;
                }
                // A system without file locks: the stamp still shows a newer file.
                Err(TryLockError::Error(e)) => {
                    log::debug!("e2ee: no lock for the key store: {}", e.kind());
                    break;
                }
            }
        }
        self.stuck = false;
        // A new lock file gets a stamp nobody has seen, so that the store is read again.
        if file.metadata().is_ok_and(|m| m.len() < 8) {
            let mut file: &File = file;
            let new = OsRng.next_u64().to_le_bytes();
            if let Err(e) = file
                .seek(SeekFrom::Start(0))
                .and_then(|_| file.write_all(&new))
            {
                log::warn!("e2ee: cannot write the key store's lock: {}", e.kind());
            }
        }
        true
    }

    pub(super) fn unlock(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
        }
        if self.wrote.take() {
            self.released = Some(Instant::now());
        }
    }

    /// The stamp of the last write; 0 before the first one.
    pub(super) fn stamp(&self) -> io::Result<u64> {
        let Some(mut file) = self.file.as_ref() else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let mut bytes = [0; 8];
        file.seek(SeekFrom::Start(0))?;
        match file.read_exact(&mut bytes) {
            Ok(()) => Ok(u64::from_le_bytes(bytes)),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
            Err(e) => Err(e),
        }
    }

    fn set_stamp(&self, stamp: u64) -> io::Result<()> {
        let Some(mut file) = self.file.as_ref() else {
            return Err(io::ErrorKind::NotFound.into());
        };
        self.wrote.set(true);
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&stamp.to_le_bytes())
    }
}

/// Tells when another process lets go of a store's lock, so that what waits for it goes at
/// once. A thread of its own sleeps in the lock call: nothing polls, and a runtime that shuts
/// down does not wait for it (it ends when the lock is free, or with the process).
#[derive(Default)]
pub(super) struct Release {
    pub(super) freed: Arc<Notify>,
    waiting: Arc<AtomicBool>,
}

impl Release {
    /// Waits for the lock of the store at `path` to be free: at once if it is already. One
    /// wait at a time.
    pub(super) fn wait_for(&self, path: &Path) {
        if self.waiting.swap(true, Ordering::SeqCst) {
            return;
        }
        let path = path.with_extension("lock");
        let (freed, waiting) = (self.freed.clone(), self.waiting.clone());
        let spawned = std::thread::Builder::new()
            .name("e2ee-release".into())
            .spawn(move || {
                // Let go of at once: it was taken only to know that it is free.
                let free = open_lock(&path).and_then(|file| file.lock().and(file.unlock()));
                waiting.store(false, Ordering::SeqCst);
                match free {
                    Ok(()) => freed.notify_one(),
                    Err(e) => log::debug!("e2ee: cannot wait for the key store: {}", e.kind()),
                }
            });
        if let Err(e) = spawned {
            self.waiting.store(false, Ordering::SeqCst);
            log::debug!("e2ee: no thread to wait for the key store: {}", e.kind());
        }
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Removes what a process killed while writing left: it holds keys. Only under the lock, or
/// it could be the file another process is writing.
pub(super) fn remove_partial(path: &Path) {
    for partial in ["tmp", "sealing"] {
        if let Err(e) = std::fs::remove_file(path.with_extension(partial))
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("e2ee: cannot remove a partial key store: {}", e.kind());
        }
    }
}

/// The store as this process has it.
pub(super) struct Kept {
    pub(super) store: E2eeStore,
    pub(super) gate: Gate,
    /// The stamp of the file `store` is a copy of.
    pub(super) seen: Cell<u64>,
}

/// The store, to read or change. The file lock is held as long as this is: never across
/// anything that waits.
pub(in crate::real) struct StoreGuard<'a> {
    kept: MutexGuard<'a, Kept>,
    /// After `kept`: let go after it.
    _order: lock_order::Held,
    locked: bool,
    /// The copy is the newest one and the lock is held: it may be written.
    current: bool,
}

impl StoreGuard<'_> {
    /// Whether this is what the file holds (always so for a store without one).
    pub(super) fn is_current(&self) -> bool {
        self.current
    }
}

impl Deref for StoreGuard<'_> {
    type Target = E2eeStore;

    fn deref(&self) -> &E2eeStore {
        &self.kept.store
    }
}

impl DerefMut for StoreGuard<'_> {
    fn deref_mut(&mut self) -> &mut E2eeStore {
        &mut self.kept.store
    }
}

impl Drop for StoreGuard<'_> {
    fn drop(&mut self) {
        if self.locked {
            self.kept.gate.unlock();
        }
    }
}

impl E2ee {
    /// The file another process may write too: none for a memory-only or unopened store.
    fn shared_path(&self) -> Option<&PathBuf> {
        self.path
            .as_ref()
            .filter(|_| !matches!(self.vault(), Vault::Locked))
    }

    /// The store, read again first when another process wrote it.
    pub(super) fn store(&self) -> StoreGuard<'_> {
        // Before the wait: a wrong order says so instead of hanging.
        let order = lock_order::enter(lock_order::Rank::KeyStore);
        let mut guard = StoreGuard {
            _order: order,
            kept: self.store.lock().unwrap_or_else(PoisonError::into_inner),
            locked: false,
            current: false,
        };
        let Some(path) = self.shared_path() else {
            // Never opened for another process's lock: what is here is not the file.
            guard.current = !self.busy();
            return guard;
        };
        guard.locked = guard.kept.gate.lock(path, WAIT);
        if guard.locked {
            guard.current = self.catch_up(&mut guard.kept, path);
        }
        guard
    }

    /// Whether the file itself says what `forbids` looks for, or cannot be read: for a copy
    /// that may be behind it. Without the lock: the file is replaced by a rename, so a read
    /// finds one whole write. A read refused while it is replaced (Windows) is tried again.
    pub(super) fn file_forbids(&self, forbids: impl Fn(&E2eeStore) -> bool) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        let key = match self.vault() {
            Vault::Sealed(k) => Some(&k.0),
            _ => self.peek.as_ref().map(|k| &k.0),
        };
        for tries in 1.. {
            match E2eeStore::load_with(path, key) {
                Ok(store) => return forbids(&store),
                Err(_) if tries < READS => std::thread::sleep(READ_AGAIN),
                Err(e) => {
                    log::warn!("e2ee: cannot look into the key store: {e}");
                    break;
                }
            }
        }
        true
    }

    /// Takes the file's content when it is newer than the copy. `false`: it is newer and
    /// cannot be read, so nothing may be written over it.
    fn catch_up(&self, kept: &mut Kept, path: &Path) -> bool {
        let stamp = match kept.gate.stamp() {
            Ok(stamp) => stamp,
            Err(e) => {
                log::warn!("e2ee: cannot read the key store's lock: {}", e.kind());
                return false;
            }
        };
        if stamp == kept.seen.get() {
            return true;
        }
        // Killed between the stamp and the file of a first write: nothing to take.
        if path.exists() {
            let key = match self.vault() {
                Vault::Sealed(k) => Some(&k.0),
                _ => None,
            };
            match E2eeStore::load_with(path, key) {
                Ok(newer) => kept.store = newer,
                Err(e) => {
                    log::warn!("e2ee: cannot read the key store another process wrote: {e}");
                    return false;
                }
            }
            self.unwritten.store(false, Ordering::SeqCst);
            if self.unsaved.swap(false, Ordering::SeqCst) {
                log::warn!(
                    "e2ee: another process wrote the key store; its copy is taken, and nothing \
                     more is acknowledged until the next start"
                );
                self.lost.store(true, Ordering::SeqCst);
            }
            self.reread(&kept.store);
        }
        kept.seen.set(stamp);
        true
    }

    /// What was derived from the store when it was opened.
    fn reread(&self, store: &E2eeStore) {
        if store.setup.replaced {
            self.set_blocked(Some(REPLACED));
        } else if self.blocked() == Some(REPLACED) {
            self.set_blocked(None);
        }
        if !store.setup.awaiting_phone && self.step() == SetupStep::WaitingForPhone {
            self.set_step(SetupStep::Done);
        }
    }

    /// Writes the store. `true`: it is on disk (or the store has no file). After `false`
    /// nothing made from this change may be sent: the change can still be dropped, and the
    /// same keys would then be used a second time.
    pub(super) fn save(&self, guard: &StoreGuard<'_>) -> bool {
        let Some(path) = self.shared_path() else {
            return !matches!(self.vault(), Vault::Locked);
        };
        let written = guard.current && self.write(guard, path);
        self.unwritten.store(!written, Ordering::SeqCst);
        self.unsaved.store(!written, Ordering::SeqCst);
        written
    }

    fn write(&self, guard: &StoreGuard<'_>, path: &Path) -> bool {
        // The stamp first: a process killed between the two leaves the others reading the
        // old file again, never keeping an old copy over a new one.
        let stamp = OsRng.next_u64();
        let gate = &guard.kept.gate;
        let result = match gate.set_stamp(stamp) {
            Ok(()) => {
                guard.kept.seen.set(stamp);
                match self.vault() {
                    Vault::Sealed(k) => guard.kept.store.save_sealed(&mut OsRng, path, &k.0),
                    Vault::Plain => guard.kept.store.save(path),
                    Vault::Locked => Ok(()),
                }
                .map_err(|e| e.to_string())
            }
            Err(e) => {
                // Half a stamp is this process's own: its copy stays the newer one.
                if let Ok(left) = gate.stamp() {
                    guard.kept.seen.set(left);
                }
                Err(e.to_string())
            }
        };
        if let Err(e) = &result {
            log::warn!("e2ee: cannot save the key store: {e}");
        }
        result.is_ok()
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
pub(in crate::real) mod tests;
