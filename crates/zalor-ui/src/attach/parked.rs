//! Picked files whose chat view closed before they were dealt with: a chat head or bubble was
//! collapsed, or the screen went off, while the picker was open or still copying, or a question
//! about the files was unanswered. They wait for the next view of the same chat and account, for
//! [`MAX_AGE`] and [`MAX_BYTES`] at most. Where that is not safe (app lock, hidden, deleted or
//! left chat, another account) they are dropped and the user is told, naming no chat or file.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
#[cfg(not(test))]
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use zalor_model::{ConvId, State, UserId};

use super::Asked;
use super::pick::PickKind;
use crate::platform::Notice;

/// How long a pick waits for its chat to be opened again.
const MAX_AGE: Duration = Duration::from_mins(30);
/// The most that all the waiting files together may hold.
const MAX_BYTES: u64 = 512 * 1024 * 1024;

pub(super) enum Held {
    /// A picker. The last field is its answer, once it is here.
    Picker(
        ConvId,
        PickKind,
        Receiver<Vec<PathBuf>>,
        Option<Vec<PathBuf>>,
    ),
    /// The files are here and wait for the go-ahead.
    Question(Asked),
    /// The question whether files that may say where they were taken still go.
    #[cfg(not(target_arch = "wasm32"))]
    Details(super::videos::Asking),
    /// Something that cannot wait, such as a send that was still being prepared.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "the web picks no files")
    )]
    Lost(ConvId, Vec<PathBuf>),
}

impl Held {
    pub(super) fn conv(&self) -> &ConvId {
        match self {
            Self::Picker(conv, ..) | Self::Lost(conv, _) => conv,
            Self::Question(asked) => &asked.conv,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Details(asking) => asking.conv(),
        }
    }

    /// The files that are here.
    fn files(&mut self) -> &[PathBuf] {
        match self {
            Self::Picker(_, _, rx, answer) => {
                if answer.is_none() {
                    *answer = rx.try_recv().ok();
                }
                answer.as_deref().unwrap_or_default()
            }
            Self::Question(asked) => &asked.files,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Details(asking) => asking.paths(),
            Self::Lost(_, files) => files,
        }
    }
}

struct Parked {
    account: UserId,
    held: Held,
    since: Instant,
    bytes: u64,
}

/// The process's, as a view's picks outlive it. Tests run side by side: each thread has its own.
fn with_parked<R>(f: impl FnOnce(&mut Vec<Parked>) -> R) -> R {
    #[cfg(not(test))]
    {
        static PARKED: Mutex<Vec<Parked>> = Mutex::new(Vec::new());
        f(&mut PARKED.lock().unwrap_or_else(PoisonError::into_inner))
    }
    #[cfg(test)]
    {
        thread_local! {
            static PARKED: std::cell::RefCell<Vec<Parked>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        PARKED.with_borrow_mut(f)
    }
}

pub(super) fn park(account: &UserId, held: Vec<Held>) {
    let since = Instant::now();
    with_parked(|all| {
        all.extend(held.into_iter().map(|held| Parked {
            account: account.clone(),
            held,
            since,
            bytes: 0,
        }));
    });
}

/// Whether what was picked for `conv` of `account` may still wait for it.
fn safe(state: &State, account: &UserId, conv: &ConvId) -> bool {
    state.account().is_some_and(|a| a.user_id == *account)
        && !state.switching_accounts()
        && state.hidden_known()
        && !state.is_hidden(conv)
        && state.conversation(conv).is_some()
}

/// Takes what may no longer wait out of `all`: what is unsafe, then what is too old, then the
/// oldest until the rest fits `room`. Returns the unsafe and the ones over a limit.
fn over_limits(
    all: &mut Vec<Parked>,
    state: &State,
    now: Instant,
    room: u64,
) -> (Vec<Held>, Vec<Held>) {
    let mut unsafe_now = Vec::new();
    let mut over = Vec::new();
    // Newest first, so that the oldest are the ones that do not fit.
    let mut total = 0_u64;
    for mut entry in std::mem::take(all).into_iter().rev() {
        if !safe(state, &entry.account, entry.held.conv()) {
            unsafe_now.push(entry.held);
            continue;
        }
        if entry.bytes == 0 {
            entry.bytes = entry
                .held
                .files()
                .iter()
                .filter_map(|f| std::fs::metadata(f).ok())
                .map(|m| m.len())
                .sum();
        }
        total = total.saturating_add(entry.bytes);
        if now.saturating_duration_since(entry.since) > MAX_AGE || total > room {
            over.push(entry.held);
        } else {
            all.push(entry);
        }
    }
    all.reverse();
    (unsafe_now, over)
}

/// Drops what may no longer wait: a deleted or left chat's picks among it. Call every frame.
pub(crate) fn sweep(state: &State) {
    let (unsafe_now, over) = with_parked(|all| {
        if all.is_empty() {
            return (Vec::new(), Vec::new());
        }
        over_limits(all, state, Instant::now(), MAX_BYTES)
    });
    // A chat that may not be seen is not told of where it could be.
    refuse(unsafe_now, Notice::NotAttached, false);
    refuse(over, Notice::NotKept, true);
}

/// What waits for `conv`, which is being drawn.
pub(super) fn claim(state: &State, conv: &ConvId) -> Vec<Held> {
    sweep(state);
    with_parked(|all| {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(all)
            .into_iter()
            .partition(|entry| entry.held.conv() == conv);
        *all = rest;
        mine.into_iter().map(|entry| entry.held).collect()
    })
}

/// The app locked or the account left: nothing waits any more.
pub(crate) fn drop_all() {
    let all = with_parked(std::mem::take);
    refuse(
        all.into_iter().map(|p| p.held).collect(),
        Notice::NotAttached,
        false,
    );
}

/// Drops `held`, deletes the copies that are here and says so: with `in_chat`, also in the
/// chat's own window. A picker still copying finds nobody waiting, and the platform says it.
pub(super) fn refuse(held: Vec<Held>, notice: Notice, in_chat: bool) {
    let mut files = Vec::new();
    let mut told: Vec<ConvId> = Vec::new();
    for mut held in held {
        let here = held.files().to_vec();
        if here.is_empty() && !matches!(held, Held::Lost(..)) {
            continue;
        }
        files.extend(here);
        if !told.contains(held.conv()) {
            told.push(held.conv().clone());
        }
    }
    if let Some(platform) = crate::platform::get()
        && !files.is_empty()
    {
        platform.discard(&files);
    }
    for conv in told {
        crate::platform::deliver_notice(in_chat.then_some(conv), notice);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use zalor_model::{Account, ClientEvent, Conversation, ConversationKind, ListEvent};

    use super::*;

    fn state(user: &str, chats: &[&str], hidden: &[&str]) -> State {
        let mut state = State::default();
        let _ = state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new(user),
            display_name: user.into(),
            phone: None,
            avatar_url: None,
        }));
        let chats = chats.iter().map(|id| {
            let kind = ConversationKind::Direct {
                peer: UserId::new(*id),
            };
            Conversation::new(ConvId::new(*id), kind, (*id).to_owned())
        });
        let _ = state.apply(ClientEvent::ConversationsLoaded(chats.collect()));
        let hidden = hidden.iter().map(|id| ConvId::new(*id)).collect();
        let _ = state.apply(ClientEvent::List(ListEvent::HiddenSet(hidden)));
        state
    }

    fn picker(conv: &str) -> (mpsc::Sender<Vec<PathBuf>>, Held) {
        let (tx, rx) = mpsc::channel();
        let held = Held::Picker(ConvId::new(conv), PickKind::Files, rx, None);
        (tx, held)
    }

    #[test]
    fn a_pick_waits_for_its_own_chat_and_account_and_is_else_dropped() {
        let me = UserId::new("me");
        let chats = ["a", "b", "c", "d", "gone"];
        let (first, a) = picker("a");
        let (second, b) = picker("b");
        park(&me, vec![a, b]);
        // The closed view's picker can still answer.
        assert!(first.send(vec![PathBuf::from("x")]).is_ok());
        let claimed = claim(&state("me", &chats, &[]), &ConvId::new("a"));
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].conv(), &ConvId::new("a"));

        // Its chat was hidden meanwhile: the receiver goes, and with it the answer.
        assert!(claim(&state("me", &chats, &["b"]), &ConvId::new("b")).is_empty());
        assert!(second.send(vec![PathBuf::from("y")]).is_err());

        // Another account, or a chat deleted or left.
        let (third, c) = picker("c");
        park(&me, vec![c]);
        assert!(claim(&state("other", &chats, &[]), &ConvId::new("c")).is_empty());
        assert!(third.send(Vec::new()).is_err());
        let (left, gone) = picker("gone");
        park(&me, vec![gone]);
        assert!(claim(&state("me", &["a"], &[]), &ConvId::new("a")).is_empty());
        assert!(left.send(Vec::new()).is_err());

        let (fourth, d) = picker("d");
        park(&me, vec![d]);
        drop_all();
        assert!(fourth.send(Vec::new()).is_err());
    }

    #[test]
    fn what_waits_is_limited_in_age_and_size() {
        let state = state("me", &["a", "b", "c"], &[]);
        let now = Instant::now() + MAX_AGE + MAX_AGE;
        let entry = |conv: &str, age: Duration, bytes: u64| Parked {
            account: UserId::new("me"),
            held: Held::Lost(ConvId::new(conv), Vec::new()),
            since: now.checked_sub(age).unwrap(),
            bytes,
        };
        let second = Duration::from_secs(1);
        let mut all = vec![
            entry("a", MAX_AGE + second, 1),
            entry("b", second, 6),
            entry("c", second, 6),
        ];
        let (unsafe_now, over) = over_limits(&mut all, &state, now, 10);
        assert!(unsafe_now.is_empty());
        // The old one, and the older of the two that do not fit together.
        assert_eq!(over.len(), 2);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].held.conv(), &ConvId::new("c"));
    }
}
