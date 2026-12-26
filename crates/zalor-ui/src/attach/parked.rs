//! Picked files whose chat view closed before they were dealt with: a chat head or bubble was
//! collapsed, or the screen went off, while the picker was open, still copying, or its question
//! unanswered. They wait for the next view of the same chat and account. Where that is not safe
//! (app lock, hidden chat, another account) the copies are dropped and the user is told, naming
//! no chat.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Mutex, MutexGuard, PoisonError};

use zalor_model::{ConvId, State, UserId};

use super::Asked;
use super::pick::PickKind;
use crate::platform::{Incoming, Notice};

pub(super) enum Held {
    /// The picker has not answered yet.
    Picker(ConvId, PickKind, Receiver<Vec<PathBuf>>),
    /// The files are here and wait for the go-ahead.
    Question(Asked),
}

impl Held {
    fn conv(&self) -> &ConvId {
        match self {
            Self::Picker(conv, ..) => conv,
            Self::Question(asked) => &asked.conv,
        }
    }
}

struct Parked {
    account: UserId,
    held: Held,
}

static PARKED: Mutex<Vec<Parked>> = Mutex::new(Vec::new());

fn parked() -> MutexGuard<'static, Vec<Parked>> {
    PARKED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn park(account: &UserId, held: Vec<Held>) {
    parked().extend(held.into_iter().map(|held| Parked {
        account: account.clone(),
        held,
    }));
}

/// Whether what was picked for `conv` of `account` may still wait for it.
fn safe(state: &State, account: &UserId, conv: &ConvId) -> bool {
    state.account().is_some_and(|a| a.user_id == *account)
        && !state.switching_accounts()
        && state.hidden_known()
        && !state.is_hidden(conv)
}

/// What waits for `conv`, which is being drawn. What may no longer wait at all is dropped.
pub(super) fn claim(state: &State, conv: &ConvId) -> Vec<Held> {
    let mut all = parked();
    if all.is_empty() {
        return Vec::new();
    }
    let mut mine = Vec::new();
    let mut unsafe_now = Vec::new();
    for entry in std::mem::take(&mut *all) {
        if !safe(state, &entry.account, entry.held.conv()) {
            unsafe_now.push(entry.held);
        } else if entry.held.conv() == conv {
            mine.push(entry.held);
        } else {
            all.push(entry);
        }
    }
    drop(all);
    refuse(unsafe_now);
    mine
}

/// The app locked or the account left: nothing waits any more.
pub(crate) fn drop_all() {
    let all = std::mem::take(&mut *parked());
    refuse(all.into_iter().map(|p| p.held).collect());
}

/// Drops `held`, deletes the copies that are here and says so. A picker still copying finds
/// nobody waiting, and the platform then says it.
pub(super) fn refuse(held: Vec<Held>) {
    let mut files = Vec::new();
    for held in held {
        match held {
            Held::Picker(.., rx) => files.extend(rx.try_recv().unwrap_or_default()),
            Held::Question(asked) => files.extend(asked.files),
        }
    }
    if files.is_empty() {
        return;
    }
    if let Some(platform) = crate::platform::get() {
        platform.discard(&files);
    }
    crate::platform::deliver(Incoming::Notice(Notice::NotAttached));
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use zalor_model::{Account, ClientEvent, ListEvent};

    use super::*;

    fn state(user: &str, hidden: &[&str]) -> State {
        let mut state = State::default();
        let _ = state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new(user),
            display_name: user.into(),
            phone: None,
            avatar_url: None,
        }));
        let hidden = hidden.iter().map(|id| ConvId::new(*id)).collect();
        let _ = state.apply(ClientEvent::List(ListEvent::HiddenSet(hidden)));
        state
    }

    fn picker(conv: &str) -> (mpsc::Sender<Vec<PathBuf>>, Held) {
        let (tx, rx) = mpsc::channel();
        (tx, Held::Picker(ConvId::new(conv), PickKind::Files, rx))
    }

    // One test: the store is the process's.
    #[test]
    fn a_pick_waits_for_its_own_chat_and_account_and_is_else_dropped() {
        let me = UserId::new("me");
        let (first, a) = picker("a");
        let (second, b) = picker("b");
        park(&me, vec![a, b]);
        // The closed view's picker can still answer.
        assert!(first.send(vec![PathBuf::from("x")]).is_ok());
        let claimed = claim(&state("me", &[]), &ConvId::new("a"));
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].conv(), &ConvId::new("a"));

        // Its chat was hidden meanwhile: the receiver goes, and with it the answer.
        assert!(claim(&state("me", &["b"]), &ConvId::new("b")).is_empty());
        assert!(second.send(vec![PathBuf::from("y")]).is_err());

        let (third, c) = picker("c");
        park(&me, vec![c]);
        assert!(claim(&state("other", &[]), &ConvId::new("c")).is_empty());
        assert!(third.send(Vec::new()).is_err());

        let (fourth, d) = picker("d");
        park(&me, vec![d]);
        drop_all();
        assert!(fourth.send(Vec::new()).is_err());
    }
}
