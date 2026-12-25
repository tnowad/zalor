//! Several accounts on one computer, one of them active (docs/accounts.md).

use super::{CACHED_MESSAGES, Rejected, Snapshot, State};
use crate::ids::UserId;
use crate::{Account, ClientEvent, Session};

/// What the model had of an account that another one takes over, for the chat cache.
#[derive(Clone)]
pub struct Leaving {
    pub snapshot: Snapshot,
    /// The messages that could not be applied and are not put away yet. One of the cache is
    /// nowhere else once the files are written without it.
    pub rejected: Vec<Rejected>,
    /// The conversations in which messages disappeared.
    pub expired: Vec<crate::ConvId>,
    /// What the history has not been told yet: recalls and deletions among them.
    pub history: Vec<crate::HistoryOp>,
    /// The removals from the photo texts that are not stored yet.
    pub photo_gone: Option<Vec<crate::PhotoGone>>,
}

zalo_redact::redacted_debug!(
    struct Leaving {}
);

/// An account that can be switched to.
#[derive(Clone, PartialEq, Eq)]
pub struct RememberedAccount {
    pub user_id: UserId,
    /// Empty when it is not known.
    pub display_name: String,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct RememberedAccount { user_id });

/// What the user asks about the accounts.
#[derive(Clone, PartialEq, Eq)]
pub enum AccountsCommand {
    /// Make a remembered account the active one.
    Switch(UserId),
    /// Keep the active account and show the sign-in screen for another.
    Add,
    /// Remove a remembered account that is not the active one, with its data.
    Remove(UserId),
    /// The model has applied [`ClientEvent::AccountSwitched`] (its follow-up): what the client
    /// gets from here on is meant for the account that took over. What was queued before is
    /// the old account's and is not carried out.
    Switched,
}

zalo_redact::redacted_debug!(
    enum AccountsCommand {
        Switch,
        Add,
        Remove,
        Switched,
    }
);

impl State {
    /// The accounts other than the signed-in one, as last reported by
    /// [`ClientEvent::Accounts`]. Kept across sign-ins.
    pub fn other_accounts(&self) -> &[RememberedAccount] {
        &self.other_accounts
    }

    /// Notes that the account is being changed: until [`ClientEvent::AccountSwitched`] (or
    /// [`ClientEvent::AccountKept`]) nothing of the old one is to be shown or acted on.
    pub fn begin_account_switch(&mut self) {
        self.switching = true;
        self.mark_changed();
    }

    /// Between [`Self::begin_account_switch`] and the client's answer.
    pub fn switching_accounts(&self) -> bool {
        self.switching
    }

    /// `listener` gets what the leaving account had when another takes over
    /// ([`ClientEvent::AccountSwitched`]), so that it can be saved.
    pub fn on_leave(&mut self, listener: std::sync::Arc<dyn Fn(Leaving) + Send + Sync>) {
        self.leave_listener = Some(listener);
    }

    /// Ends the current account's sign-in without removing anything of it, and puts `next` in,
    /// with what was cached of it.
    pub(crate) fn switch_accounts(&mut self, next: Option<Account>, cache: Option<Box<Snapshot>>) {
        if let Some(listener) = self.leave_listener.clone()
            && let Some(snapshot) = self.snapshot(CACHED_MESSAGES)
        {
            listener(Leaving {
                snapshot,
                rejected: std::mem::take(&mut self.rejected),
                expired: self.expired_in.iter().cloned().collect(),
                history: self.take_history_ops(),
                photo_gone: self.take_photo_gone(),
            });
        }
        self.end_sign_in(None);
        self.info = None;
        self.switching = false;
        if let Some(account) = next {
            // Signed out earlier and back since: its files are wanted again.
            if self.signed_out.as_ref() == Some(&account.user_id) {
                self.signed_out = None;
            }
            let cache = cache.filter(|c| c.account.user_id == account.user_id);
            self.session = Session::SignedIn(account);
            if let Some(cache) = cache {
                let _ = self.apply(ClientEvent::Restored(cache));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{ConvId, ConversationKind};

    fn account(id: &str) -> Account {
        Account {
            user_id: UserId::new(id),
            display_name: format!("account {id}"),
            phone: None,
            avatar_url: None,
        }
    }

    fn chat(name: &str) -> crate::Conversation {
        crate::Conversation::new(
            ConvId::new("u:9"),
            ConversationKind::Direct {
                peer: UserId::new("9"),
            },
            name,
        )
    }

    #[test]
    fn switching_hands_the_old_state_over_and_leaves_none_of_it() {
        let mut s = State::new();
        let parted: Arc<Mutex<Vec<Leaving>>> = Arc::default();
        let into = parted.clone();
        s.on_leave(Arc::new(move |leaving| {
            into.lock().unwrap().push(leaving);
        }));
        s.apply(ClientEvent::LoggedIn(account("1")));
        s.apply(ClientEvent::ConversationsLoaded(vec![chat("of one")]));
        s.apply(ClientEvent::Accounts(vec![RememberedAccount {
            user_id: UserId::new("2"),
            display_name: "account 2".into(),
            avatar_url: None,
        }]));

        let follow_ups = s.apply(ClientEvent::AccountSwitched {
            next: Some(account("2")),
            cache: None,
        });
        // Only the word that the old account's commands are over.
        assert_eq!(
            follow_ups,
            [crate::Command::Accounts(AccountsCommand::Switched)]
        );
        assert_eq!(s.account().map(|a| a.user_id.as_str()), Some("2"));
        assert_eq!(s.conversations().len(), 0);
        assert_eq!(s.signed_out_by_user(), None);
        assert_eq!(s.other_accounts().len(), 1);
        let parted = parted.lock().unwrap().clone();
        assert_eq!(parted.len(), 1);
        assert_eq!(parted[0].snapshot.account.user_id.as_str(), "1");
        assert_eq!(parted[0].snapshot.conversations.len(), 1);

        // Back again, from what was handed over.
        s.apply(ClientEvent::AccountSwitched {
            next: Some(account("1")),
            cache: Some(Box::new(parted[0].snapshot.clone())),
        });
        assert_eq!(s.conversations().len(), 1);
    }

    #[test]
    fn a_message_on_its_way_is_told_apart() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(account("1")));
        s.apply(ClientEvent::ConversationsLoaded(vec![chat("of one")]));
        assert!(!s.sending());
        let conv = ConvId::new("u:9");
        let commands = s.send_text(&conv, "hi", crate::Timestamp(1));
        let Some(crate::Command::SendText { local_id, .. }) = commands else {
            panic!("no send");
        };
        assert!(s.sending());
        s.apply(ClientEvent::SendFailed {
            conv,
            local_id,
            reason: "no".into(),
        });
        assert!(!s.sending());
    }

    #[test]
    fn another_accounts_cache_is_not_taken() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(account("1")));
        s.apply(ClientEvent::ConversationsLoaded(vec![chat("of one")]));
        let cache = s.snapshot(CACHED_MESSAGES).map(Box::new);
        s.apply(ClientEvent::AccountSwitched {
            next: Some(account("2")),
            cache,
        });
        assert_eq!(s.conversations().len(), 0);
    }

    /// What of [`State`] is the device's or the window's, and so stays across accounts.
    const DEVICE_WIDE: &[&str] = &[
        "connection_reported",
        "away",
        // The id of the call it is about; a switch is refused during one.
        "microphone_off",
        // Counters, so that nothing is taken for something older.
        "voice_text_rev",
        "qr_generation",
        "next_uid",
        "last_local_id",
        "changes",
        "keeps_save_marks",
        "clock",
        // Said again at each sign-in, before anything of the account is shown.
        "at_rest",
        // The list of emoji of the app.
        "emoji_sheet",
        // About the accounts themselves.
        "signed_out",
        "other_accounts",
        "switching",
        "leave_listener",
        "listener",
    ];

    /// The body of the function `name` in `source`.
    fn body<'a>(source: &'a str, name: &str) -> &'a str {
        let from = &source[source.find(&format!("fn {name}(")).expect(name)..];
        &from[..from.find("\n    }\n").expect(name)]
    }

    /// Every store of the model is emptied when the account changes, or is named above. A new
    /// field has to be put in one of the two.
    #[test]
    fn every_store_is_either_emptied_at_a_switch_or_the_devices() {
        // A checkout on Windows has its lines end in "\r\n".
        let unix = |text: &str| text.replace('\r', "");
        let state = &unix(include_str!("../state.rs"));
        let fields = &state[state.find("pub struct State {").unwrap()..];
        let fields = &fields[..fields.find("\n}\n").unwrap()];
        let apply = &unix(include_str!("apply.rs"));
        let emptied = [
            body(apply, "clear_account_data"),
            body(apply, "end_sign_in"),
            body(state, "forget_e2ee"),
            body(
                &unix(include_str!("chat/list_actions.rs")),
                "clear_list_meta",
            ),
            body(&unix(include_str!("history_log.rs")), "clear_history_log"),
        ]
        .concat();
        let mut left = Vec::new();
        let mut seen = 0;
        for line in fields.lines() {
            let Some(line) = line.strip_prefix("    ") else {
                continue;
            };
            let line = line
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ");
            let Some((name, _)) = line.split_once(':') else {
                continue;
            };
            if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.is_empty() {
                continue;
            }
            seen += 1;
            let used = emptied
                .split(&format!("self.{name}"))
                .skip(1)
                .any(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
            if !used && !DEVICE_WIDE.contains(&name) {
                left.push(name);
            }
        }
        assert!(seen > 100, "{seen}");
        assert!(left.is_empty(), "kept across accounts: {left:?}");
    }

    /// The busy-mode statistics, the auto-reply rules, the group calls under way and the texts
    /// of voice messages of one account are not the next one's.
    #[test]
    fn nothing_of_the_stores_of_one_account_is_found_under_the_next() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(account("1")));
        s.apply(ClientEvent::ConversationsLoaded(vec![chat("of one")]));
        let conv = ConvId::new("u:9");
        s.busy.add(
            &conv,
            &UserId::new("9"),
            &UserId::new("1"),
            crate::Timestamp(1),
            &crate::MessageBody::Text("away".into()),
        );
        s.apply(ClientEvent::AutoReply(crate::AutoReplyEvent::Loaded(
            Vec::new(),
        )));
        s.ongoing_calls.push(crate::call::OngoingGroupCall {
            call_id: 7,
            conv: conv.clone(),
            title: "of one".into(),
            video: false,
            in_call: 2,
        });
        s.voice_texts.insert(
            "https://v.test/1".into(),
            crate::voice_text::VoiceText::Pending,
        );
        assert!(!s.busy_stats().is_empty());

        s.apply(ClientEvent::AccountSwitched {
            next: Some(account("2")),
            cache: None,
        });
        assert!(s.busy_stats().is_empty());
        assert!(s.auto_replies().rules().is_empty() && !s.auto_replies().is_loaded());
        assert!(s.ongoing_calls.is_empty());
        assert!(s.voice_texts.is_empty());
        assert!(s.conversation(&conv).is_none());
    }
}
