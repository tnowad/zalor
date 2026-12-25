//! The order the backend's locks are taken in (`docs/locks.md`): a thread
//! that holds one may only take one of a later [`Rank`]. Debug and test builds check it before
//! they would wait, so a wrong order shows on any run that reaches it, not only on the run
//! where two threads meet. Release builds compile none of it.

use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

/// The locks under which other code runs, first to last. A lock that is not here is a leaf:
/// nothing is locked while it is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    /// The disappearing times, while one is changed and told.
    VanishOrder,
    /// The send queue.
    Queue,
    /// The disappearing times themselves.
    VanishTimes,
    /// `Fence::write`, and waiting for its writes to end.
    Writing,
    /// The end-to-end key store, with its file lock.
    KeyStore,
    /// The name table.
    Names,
    ListCache,
    /// The messages known for reactions, pins and recalls.
    Known,
    Social,
    Versions,
    Drafts,
    /// One snapshot writer, while its file is written.
    Writer,
    /// The history deletions taken up again since the start, while one is finished.
    Deletions,
    /// The histories cleaned up since the start.
    Started,
    /// The synced history, while a file of it is read and written again.
    Synced,
    /// The files of the account's data folder.
    Files,
    /// One history's lock file.
    HistoryFile,
    /// The index of downloaded files.
    Downloads,
    /// `Fence::send`: held while an event is sent.
    SignedOut,
}

/// The lock of `held` that forbids taking `next` now.
#[cfg(debug_assertions)]
fn against(held: &[Rank], next: Rank) -> Option<Rank> {
    held.iter().copied().find(|h| *h >= next)
}

#[cfg(debug_assertions)]
thread_local! {
    static HELD: std::cell::RefCell<Vec<Rank>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What every thread holds, for a test that hangs to say.
#[cfg(all(test, debug_assertions))]
static ALL: std::sync::Mutex<Vec<(std::thread::ThreadId, String, Rank)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn report() -> String {
    #[cfg(debug_assertions)]
    return {
        use std::fmt::Write as _;
        let all = ALL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut said = String::new();
        for (id, name, rank) in all.iter() {
            let _ = writeln!(said, "{name} {id:?} holds or waits for {rank:?}");
        }
        said
    };
    #[cfg(not(debug_assertions))]
    String::new()
}

/// That this thread holds (or is about to wait for) a lock of one rank. Not [`Send`]: it
/// belongs to the thread, so no lock with one is held over an `await`.
pub(crate) struct Held {
    #[cfg(debug_assertions)]
    rank: Rank,
    _here: PhantomData<*const ()>,
}

/// Call before the lock is taken, and keep the result as long as the lock.
#[cfg_attr(not(debug_assertions), allow(unused_variables))]
pub(crate) fn enter(rank: Rank) -> Held {
    #[cfg(debug_assertions)]
    HELD.with_borrow_mut(|held| {
        if let Some(already) = against(held, rank) {
            broken(already, rank);
        }
        held.push(rank);
        #[cfg(test)]
        {
            let thread = std::thread::current();
            ALL.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((thread.id(), thread.name().unwrap_or("?").to_owned(), rank));
        }
    });
    Held {
        #[cfg(debug_assertions)]
        rank,
        _here: PhantomData,
    }
}

#[cfg(debug_assertions)]
fn broken(already: Rank, next: Rank) {
    let what = format!("lock order: {next:?} taken while {already:?} is held");
    // A panic in a task is caught and turned into a failed send or job, and a test would pass
    // over it: end the whole test run. Written past the harness's capture.
    #[cfg(test)]
    {
        use std::io::Write as _;
        let trace = std::backtrace::Backtrace::force_capture();
        let _ = writeln!(std::io::stderr(), "{what}\n{trace}");
        std::process::abort();
    }
    #[cfg(not(test))]
    panic!("{what}");
}

#[cfg(debug_assertions)]
impl Drop for Held {
    fn drop(&mut self) {
        // The thread's list is gone while the thread itself ends.
        let _ = HELD.try_with(|held| {
            let mut held = held.borrow_mut();
            if let Some(at) = held.iter().rposition(|r| *r == self.rank) {
                held.remove(at);
            }
        });
        #[cfg(test)]
        {
            let id = std::thread::current().id();
            let mut all = ALL
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(at) = all
                .iter()
                .rposition(|(t, _, r)| *t == id && *r == self.rank)
            {
                all.remove(at);
            }
        }
    }
}

/// A guard with its place in the order.
pub(crate) struct Ranked<G> {
    // In this order: the lock is let go first.
    guard: G,
    _held: Held,
}

/// Takes the lock of `rank` with `take`, after its place in the order is checked.
pub(crate) fn ranked<G>(rank: Rank, take: impl FnOnce() -> G) -> Ranked<G> {
    let held = enter(rank);
    Ranked {
        guard: take(),
        _held: held,
    }
}

impl<G: Deref> Deref for Ranked<G> {
    type Target = G::Target;

    fn deref(&self) -> &G::Target {
        &self.guard
    }
}

impl<G: DerefMut> DerefMut for Ranked<G> {
    fn deref_mut(&mut self) -> &mut G::Target {
        &mut self.guard
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn only_a_later_lock_may_be_taken() {
        assert_eq!(against(&[], Rank::Queue), None);
        assert_eq!(against(&[Rank::Queue], Rank::KeyStore), None);
        assert_eq!(
            against(&[Rank::KeyStore], Rank::Queue),
            Some(Rank::KeyStore)
        );
        assert_eq!(against(&[Rank::Queue], Rank::Queue), Some(Rank::Queue));
        let _queue = enter(Rank::Queue);
        drop(enter(Rank::KeyStore));
        let _names = enter(Rank::Names);
    }
}
