//! What a surface cannot do, handed to the main window: it has no chat list, no pages and no
//! call screen. The surface leaves the wish here and asks its host to open the app.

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

type Held = Option<(String, Want, Instant)>;

#[cfg(not(test))]
fn held<T>(f: impl FnOnce(&mut Held) -> T) -> T {
    static HELD: std::sync::Mutex<Held> = std::sync::Mutex::new(None);
    f(&mut HELD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner))
}

// Of one test's thread: every signed-in window takes the wish, and tests run side by side.
#[cfg(test)]
fn held<T>(f: impl FnOnce(&mut Held) -> T) -> T {
    thread_local! {
        static HELD: std::cell::RefCell<Held> = const { std::cell::RefCell::new(None) };
    }
    HELD.with_borrow_mut(f)
}

/// Leaves `want` for the main window of `account`. A newer wish takes the place of an older one.
pub(crate) fn put(account: &str, want: Want) {
    held(|held| *held = Some((account.to_owned(), want, Instant::now())));
}

/// A chat the app is to open, of `account` only: signed in to another one by then, it does not.
pub fn open_in_app(account: &str, conv: &str) {
    put(account, Want::Chat(ConvId::new(conv)));
}

/// What `account` was asked for, once. Another account's wish is dropped.
pub(crate) fn take(account: &str) -> Option<Want> {
    fresh(held(Option::take)?, account, Instant::now())
}

fn fresh(held: (String, Want, Instant), account: &str, now: Instant) -> Option<Want> {
    let (of, want, at) = held;
    (of == account && now.saturating_duration_since(at) < STALE).then_some(want)
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
