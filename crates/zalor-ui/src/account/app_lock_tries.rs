//! The wrong tries of the app lock, by account, kept in a file beside the settings so that
//! closing the app, killing it or setting the clock gives no new ones.
//!
//! A try is written down before the passcode is compared. A wait is kept as the time still to
//! run and runs on the monotonic clock ([`now_ms`]): time with the app closed does not count,
//! whatever the time of day says. It is bounded ([`zalor_model::app_lock::MAX_MULTIPLIER`]), and
//! a file that cannot be read costs one short wait.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use crate::time_fmt::Instant;
use serde_json::Value;
use zalor_model::app_lock::{Kept, LockEntry, Lockout, UNKNOWN_OWNER, Verdict, is_well_formed};

use crate::private_file::write;

pub(crate) const FILE: &str = "app_lock_tries.json";
/// How often a running wait is written down, so that a restart keeps most of what has run.
const KEEP_EVERY_MS: i64 = 5_000;

/// Milliseconds of the monotonic clock, from some moment of this process.
pub(crate) fn now_ms() -> i64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    i64::try_from(START.elapsed().as_millis()).unwrap_or(i64::MAX)
}

#[derive(Default)]
pub(crate) struct Tries {
    /// `None` keeps them in memory only.
    path: Option<PathBuf>,
    /// [`UNKNOWN_OWNER`] stands for every account after the file could not be read.
    accounts: BTreeMap<String, Lockout>,
    kept_at: i64,
}

pub(crate) type Shared = Arc<Mutex<Tries>>;

pub(crate) fn locked(tries: &Shared) -> MutexGuard<'_, Tries> {
    tries.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tries {
    pub(crate) fn open(path: PathBuf, now: i64) -> Self {
        let read = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<BTreeMap<String, Value>>(&bytes).ok(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Some(BTreeMap::new()),
            Err(_) => None,
        };
        let mut damaged = read.is_none();
        let accounts = read.map_or_else(
            || BTreeMap::from([(UNKNOWN_OWNER.to_owned(), Lockout::waiting(now))]),
            |file| {
                file.into_iter()
                    .map(|(user, value)| {
                        let lockout = match serde_json::from_value::<Kept>(value) {
                            Ok(kept) => Lockout::restore(kept, now),
                            Err(_) => {
                                damaged = true;
                                Lockout::waiting(now)
                            }
                        };
                        (user, lockout)
                    })
                    .collect()
            },
        );
        let mut tries = Self {
            path: Some(path),
            accounts,
            kept_at: now,
        };
        if damaged {
            log::warn!("the record of wrong passcodes is damaged: a wait applies");
            tries.keep(now);
        }
        tries
    }

    /// Writes the record. A failure is only said: refusing to check would lock the app for as
    /// long as the disk cannot be written.
    fn keep(&mut self, now: i64) {
        self.kept_at = now;
        let Some(path) = &self.path else {
            return;
        };
        let kept: BTreeMap<&String, Kept> = self
            .accounts
            .iter_mut()
            .map(|(user, lockout)| (user, lockout.kept(now)))
            .collect();
        let done = serde_json::to_vec(&kept)
            .map_err(io::Error::other)
            .and_then(|bytes| write(path, &bytes));
        if let Err(e) = done {
            log::warn!("cannot keep the count of wrong passcodes: {e}");
        }
    }

    fn of(&mut self, user: &str) -> &mut Lockout {
        let unknown = self.accounts.get(UNKNOWN_OWNER).copied();
        self.accounts
            .entry(user.to_owned())
            .or_insert_with(|| unknown.unwrap_or_default())
    }

    /// When the wait of `user` ends and which one it is, while there is one.
    pub(crate) fn locked_until(&mut self, user: &str, now: i64) -> Option<(i64, u32)> {
        if !self.accounts.contains_key(user) && !self.accounts.contains_key(UNKNOWN_OWNER) {
            return None;
        }
        let lockout = self.of(user);
        let until = lockout.locked_until(now)?;
        Some((until, lockout.multiplier()))
    }

    /// Writes a running wait down from time to time; true when that is due.
    pub(crate) fn due(&self, now: i64) -> bool {
        now - self.kept_at >= KEEP_EVERY_MS
    }

    pub(crate) fn keep_wait(&mut self, now: i64) {
        if self.due(now) {
            self.keep(now);
        }
    }

    /// Forgets the tries of `user`: unlocked, or the passcode or the account is gone.
    pub(crate) fn clear(&mut self, user: &str, now: i64) {
        let unknown = self.accounts.remove(UNKNOWN_OWNER).is_some();
        if self.accounts.remove(user).is_some() || unknown {
            self.keep(now);
        }
    }
}

/// Checks `passcode` for `user`: counted and written down first, then compared (which takes a
/// moment, without holding the record).
pub(crate) fn verify(tries: &Shared, user: &str, entry: &LockEntry, passcode: &str) -> Verdict {
    {
        let mut tries = locked(tries);
        let now = now_ms();
        if let Err(held) = tries.of(user).begin(now) {
            return held;
        }
        tries.keep(now);
    }
    let matched = is_well_formed(passcode) && entry.matches(passcode);
    let mut tries = locked(tries);
    let verdict = tries.of(user).settle(matched);
    if verdict == Verdict::Ok {
        tries.clear(user, now_ms());
    }
    verdict
}

#[cfg(test)]
mod tests {
    use zalor_model::app_lock::{LOCKOUT_BASE_MS, MAX_ATTEMPTS};

    use super::*;

    fn path(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("zalor-tries-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join(FILE)
    }

    fn shared(path: &std::path::Path, now: i64) -> Shared {
        Arc::new(Mutex::new(Tries::open(path.to_owned(), now)))
    }

    fn entry() -> LockEntry {
        LockEntry::with_iterations("1234", [3; 16], 2)
    }

    #[test]
    fn restarts_give_no_new_tries_and_the_wait_runs_on() {
        let path = path("restart");
        for n in 1..=MAX_ATTEMPTS {
            let verdict = verify(&shared(&path, now_ms()), "1", &entry(), "0000");
            assert_eq!(verdict == Verdict::Wrong, n < MAX_ATTEMPTS, "try {n}");
        }
        let verdict = verify(&shared(&path, now_ms()), "1", &entry(), "1234");
        assert!(matches!(verdict, Verdict::Locked { .. }));
        // Running time counts, and what has run is kept.
        let mut tries = Tries::open(path.clone(), 0);
        tries.keep_wait(LOCKOUT_BASE_MS / 2);
        let mut tries = Tries::open(path.clone(), 0);
        let (until, _) = tries.locked_until("1", 0).expect("still waiting");
        assert!(until <= LOCKOUT_BASE_MS / 2);
        assert_eq!(tries.locked_until("1", until), None);
        // Another account has its own count; clearing forgets.
        assert_eq!(tries.locked_until("2", 0), None);
        tries.clear("1", 0);
        assert_eq!(Tries::open(path.clone(), 0).locked_until("1", 0), None);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_try_is_on_disk_before_the_passcode_is_compared() {
        let path = path("before");
        let tries = shared(&path, 0);
        // As the check does: count, then die before the comparison.
        {
            let mut tries = locked(&tries);
            tries.of("1").begin(0).expect("free");
            tries.keep(0);
        }
        let file = fs::read_to_string(&path).unwrap();
        assert!(file.contains("\"attempts\":1"), "{file}");
        // A right passcode leaves nothing behind.
        assert_eq!(verify(&tries, "1", &entry(), "1234"), Verdict::Ok);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_damaged_record_costs_one_wait_and_never_locks_for_good() {
        for (name, damage) in [("junk", "{half"), ("entry", r#"{"1":{"attempts":-1}}"#)] {
            let path = path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, damage).unwrap();
            let mut tries = Tries::open(path.clone(), 0);
            assert!(tries.locked_until("1", 0).is_some(), "{name}");
            // It was rewritten, and reading it again does not start a longer wait.
            let mut again = Tries::open(path.clone(), 0);
            let (until, _) = again.locked_until("1", 0).expect("waiting");
            assert_eq!(until, LOCKOUT_BASE_MS);
            assert_eq!(again.locked_until("1", until), None);
            // Opened long ago, so that the wait is over: the right passcode opens.
            let tries = shared(&path, -LOCKOUT_BASE_MS * 2);
            assert_eq!(verify(&tries, "1", &entry(), "1234"), Verdict::Ok);
            assert_eq!(Tries::open(path.clone(), 0).locked_until("1", 0), None);
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }
}
