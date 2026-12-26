//! What a surface cannot do, handed to the main window: it has no chat list, no pages and no
//! call screen. The surface leaves the wish here and asks its host to open the app.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use zalor_model::{ConvId, UserId};

use crate::contacts::ContactsAction;
use crate::model::SharedModel;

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

/// What one app core was asked for. It is the core's: only a window of that core takes it, not
/// one of another that happens to be signed in to the same account.
#[derive(Default)]
pub(crate) struct Wishes(Option<(String, Want, Instant)>);

impl Wishes {
    /// Leaves `want` for the main window of `account`. A newer wish takes the place of an
    /// older one.
    pub(crate) fn put(&mut self, account: &str, want: Want) {
        self.0 = Some((account.to_owned(), want, Instant::now()));
    }

    /// What `account` was asked for, once. Another account's wish is dropped.
    pub(crate) fn take(&mut self, account: &str) -> Option<Want> {
        fresh(self.0.take()?, account, Instant::now())
    }
}

/// The core of the app's own window, once there is one, and what was wished before that.
#[derive(Default)]
struct App {
    core: Option<SharedModel>,
    early: Wishes,
}

static APP: Mutex<Option<App>> = Mutex::new(None);

fn app<T>(f: impl FnOnce(&mut App) -> T) -> T {
    let mut app = APP.lock().unwrap_or_else(PoisonError::into_inner);
    f(app.get_or_insert_default())
}

/// `model` is the app's window's from now on: it gets what was wished while there was none.
#[cfg(any(target_os = "android", test))]
pub(crate) fn attach(model: &SharedModel) {
    let early = app(|app| {
        app.core = Some(model.clone());
        app.early.0.take()
    });
    if early.is_some() {
        model.lock().wishes.0 = early;
    }
}

/// A chat the app is to open, of `account` only: signed in to another one by then, it does not.
/// For a caller that holds no core, as a bubble left from a process that is gone.
pub fn open_in_app(account: &str, conv: &str) {
    let want = Want::Chat(ConvId::new(conv));
    // The core is locked after this lock is let go.
    let core = app(|app| {
        if app.core.is_none() {
            app.early.put(account, want.clone());
        }
        app.core.clone()
    });
    if let Some(core) = core {
        core.lock().wishes.put(account, want);
    }
}

fn fresh(held: (String, Want, Instant), account: &str, now: Instant) -> Option<Want> {
    let (of, want, at) = held;
    (of == account && now.saturating_duration_since(at) < STALE).then_some(want)
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
