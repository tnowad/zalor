//! What a surface cannot do, handed to the main window: it has no chat list, no pages and no
//! call screen. The surface leaves the wish here and asks its host to open the app.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use zalor_model::{ConvId, UserId};

use crate::contacts::ContactsAction;

/// Longer than opening the app takes: what was asked for earlier no longer happens.
const STALE: Duration = Duration::from_secs(120);

/// What the main window is asked to do.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Want {
    Chat(ConvId),
    /// Ask whether to call: a tap in a bubble does not ring anybody by itself.
    Call {
        conv: ConvId,
        video: bool,
    },
    Contacts(ContactsAction),
    NewGroup,
    CopyGroup(ConvId),
    GroupWith(UserId),
    /// Fetch the history from the phone, and show how it goes.
    Sync(ConvId),
}

impl std::fmt::Debug for Want {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Ids and numbers stay out of the log.
        f.write_str("Want(..)")
    }
}

type Slot = Mutex<Option<(String, Want, Instant)>>;

#[cfg(not(test))]
fn held() -> MutexGuard<'static, Option<(String, Want, Instant)>> {
    static HELD: Slot = Mutex::new(None);
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Each test's own: a window drawn by another test would take the wish away.
#[cfg(test)]
fn held() -> MutexGuard<'static, Option<(String, Want, Instant)>> {
    thread_local! {
        static HELD: &'static Slot = Box::leak(Box::default());
    }
    HELD.with(|held| *held)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Leaves `want` for the main window of `account`. A newer wish takes the place of an older one.
pub(crate) fn put(account: &str, want: Want) {
    *held() = Some((account.to_owned(), want, Instant::now()));
}

/// A chat the app is to open, of `account` only: signed in to another one by then, it does not.
pub fn open_in_app(account: &str, conv: &str) {
    put(account, Want::Chat(ConvId::new(conv)));
}

/// What `account` was asked for, once. Another account's wish is dropped.
pub(crate) fn take(account: &str) -> Option<Want> {
    let held = held().take()?;
    fresh(held, account, Instant::now())
}

fn fresh(held: (String, Want, Instant), account: &str, now: Instant) -> Option<Want> {
    let (of, want, at) = held;
    (of == account && now.saturating_duration_since(at) < STALE).then_some(want)
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
