//! Which sign-in of an account a job belongs to: how often each account was signed out in this
//! run, and the jobs to stop when it is.
//!
//! The lock here is a leaf (docs/locks.md), so these may be asked with the model locked, from the
//! UI thread. Writing takes [`super::unless_signed_out`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

#[derive(Default)]
struct Account {
    sign_outs: u64,
    /// Set at the next sign-out.
    stop: Vec<Weak<AtomicBool>>,
}

/// By the account's folder, which tells the data directories of tests apart.
static ACCOUNTS: Mutex<BTreeMap<PathBuf, Account>> = Mutex::new(BTreeMap::new());

fn accounts() -> MutexGuard<'static, BTreeMap<PathBuf, Account>> {
    ACCOUNTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The account of `folder` signs out: what was watching it stops now.
pub(super) fn signed_out(folder: &Path) {
    let mut accounts = accounts();
    let account = accounts.entry(folder.to_owned()).or_default();
    account.sign_outs += 1;
    for stop in account.stop.drain(..).filter_map(|w| w.upgrade()) {
        stop.store(true, Ordering::SeqCst);
    }
}

pub(super) fn count(folder: &Path) -> u64 {
    accounts().get(folder).map_or(0, |a| a.sign_outs)
}

/// Sets `stop` as soon as the sign-in `session` of the account of `folder` ends: at once if it
/// has already.
pub(super) fn watch(folder: &Path, session: u64, stop: &Arc<AtomicBool>) {
    let mut accounts = accounts();
    let account = accounts.entry(folder.to_owned()).or_default();
    if account.sign_outs != session {
        stop.store(true, Ordering::SeqCst);
        return;
    }
    account.stop.retain(|w| w.strong_count() > 0);
    account.stop.push(Arc::downgrade(stop));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::cache::{
        mark_signed_out, sign_outs, signed_in, stop_at_sign_out, unless_signed_out,
    };

    #[test]
    fn a_sign_out_stops_the_jobs_of_that_sign_in_at_once_and_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let before = sign_outs(data, "7");
        let (stop, other) = (Arc::default(), Arc::<AtomicBool>::default());
        stop_at_sign_out(data, "7", before, &stop);
        stop_at_sign_out(data, "8", 0, &other);
        assert_eq!(unless_signed_out(data, "7", before, || ()), Some(()));
        mark_signed_out(data, "7");
        assert!(stop.load(Ordering::SeqCst) && !other.load(Ordering::SeqCst));
        assert_eq!(unless_signed_out(data, "7", before, || ()), None);
        // Signed in again: still not for the job of the earlier sign-in.
        signed_in(data, "7");
        assert_eq!(unless_signed_out(data, "7", before, || ()), None);
        let late = Arc::<AtomicBool>::default();
        stop_at_sign_out(data, "7", before, &late);
        assert!(late.load(Ordering::SeqCst));
        assert_eq!(
            unless_signed_out(data, "7", sign_outs(data, "7"), || ()),
            Some(())
        );
    }

    /// `zalor logout`, while the app runs, leaves only its note.
    #[test]
    fn a_sign_out_by_another_process_refuses_writes_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let session = sign_outs(data, "7");
        zalo_client::session::note_signed_out(data, "7").unwrap();
        assert_eq!(unless_signed_out(data, "7", session, || ()), None);
        assert_eq!(unless_signed_out(data, "8", 0, || ()), Some(()));
    }
}
