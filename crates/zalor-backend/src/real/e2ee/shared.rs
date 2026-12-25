//! One key store, several processes (a second window, another program, an old instance that
//! is still closing). Every read-change-write holds the lock of `<uid>.lock`, beside the
//! store, and nothing keeps it longer than that; the system drops it when a process dies. The
//! lock file holds a random stamp, new with every write: a copy in memory whose stamp differs
//! is read again before it is used, so an older copy is never written over a newer one.

use std::cell::Cell;
use std::fs::{File, TryLockError};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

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
/// The wait when the store is opened: the other process may be asking the keyring.
pub(super) const WAIT_OPEN: Duration = Duration::from_secs(10);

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
        if self.file.is_none() {
            match open_lock(&path.with_extension("lock")) {
                Ok(file) => self.file = Some(file),
                Err(e) => {
                    log::warn!("e2ee: cannot open the key store's lock: {}", e.kind());
                    return false;
                }
            }
        }
        let Some(file) = &self.file else {
            return false;
        };
        let wait = if self.stuck { WAIT_AGAIN } else { wait };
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
        true
    }

    pub(super) fn unlock(&mut self) {
        if let Some(file) = &self.file {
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
    locked: bool,
    /// The copy is the newest one and the lock is held: it may be written.
    current: bool,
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
            .filter(|_| !matches!(self.vault, Vault::Locked))
    }

    /// The store, read again first when another process wrote it.
    pub(super) fn store(&self) -> StoreGuard<'_> {
        let mut guard = StoreGuard {
            kept: self.store.lock().unwrap_or_else(PoisonError::into_inner),
            locked: false,
            current: false,
        };
        let Some(path) = self.shared_path() else {
            return guard;
        };
        guard.locked = guard.kept.gate.lock(path, WAIT);
        if guard.locked {
            guard.current = self.catch_up(&mut guard.kept, path);
        }
        guard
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
            let key = match &self.vault {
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
            if self.unwritten.swap(false, Ordering::SeqCst) {
                log::warn!("e2ee: another process wrote the key store; its copy is taken");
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

    pub(super) fn save(&self, guard: &StoreGuard<'_>) {
        let Some(path) = self.shared_path() else {
            return;
        };
        if !guard.current {
            self.unwritten.store(true, Ordering::SeqCst);
            return;
        }
        // The stamp first: a process killed between the two leaves the others reading the
        // old file again, never keeping an old copy over a new one.
        let stamp = OsRng.next_u64();
        let result = guard
            .kept
            .gate
            .set_stamp(stamp)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                guard.kept.seen.set(stamp);
                match &self.vault {
                    Vault::Sealed(k) => guard.kept.store.save_sealed(&mut OsRng, path, &k.0),
                    Vault::Plain => guard.kept.store.save(path),
                    Vault::Locked => Ok(()),
                }
                .map_err(|e| e.to_string())
            });
        self.unwritten.store(result.is_err(), Ordering::SeqCst);
        if let Err(e) = result {
            log::warn!("e2ee: cannot save the key store: {e}");
        }
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
