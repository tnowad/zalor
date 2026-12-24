//! Several accounts on one computer, one of them active (docs/accounts.md).

use crate::ids::UserId;
use super::{CACHED_MESSAGES, Snapshot, State};
use crate::{Account, ClientEvent, Session};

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
}

zalo_redact::redacted_debug!(
    enum AccountsCommand {
        Switch,
        Add,
        Remove,
    }
);

impl State {
    /// The accounts other than the signed-in one, as last reported by
    /// [`ClientEvent::Accounts`]. Kept across sign-ins.
    pub fn other_accounts(&self) -> &[RememberedAccount] {
        &self.other_accounts
    }

    /// `listener` gets what the leaving account had when another takes over
    /// ([`ClientEvent::AccountSwitched`]), so that it can be saved.
    pub fn on_leave(&mut self, listener: std::sync::Arc<dyn Fn(Snapshot) + Send + Sync>) {
        self.leave_listener = Some(listener);
    }

    /// Ends the current account's sign-in without removing anything of it, and puts `next` in,
    /// with what was cached of it.
    pub(crate) fn switch_accounts(&mut self, next: Option<Account>, cache: Option<Box<Snapshot>>) {
        if let Some(listener) = self.leave_listener.clone()
            && let Some(snapshot) = self.snapshot(CACHED_MESSAGES)
        {
            listener(snapshot);
        }
        self.end_sign_in(None);
        self.info = None;
        if let Some(account) = next {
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
        let parted: Arc<Mutex<Vec<Snapshot>>> = Arc::default();
        let into = parted.clone();
        s.on_leave(Arc::new(move |snapshot| {
            into.lock().unwrap().push(snapshot);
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
        assert!(follow_ups.is_empty());
        assert_eq!(s.account().map(|a| a.user_id.as_str()), Some("2"));
        assert_eq!(s.conversations().len(), 0);
        assert_eq!(s.signed_out_by_user(), None);
        assert_eq!(s.other_accounts().len(), 1);
        let parted = parted.lock().unwrap().clone();
        assert_eq!(parted.len(), 1);
        assert_eq!(parted[0].account.user_id.as_str(), "1");
        assert_eq!(parted[0].conversations.len(), 1);

        // Back again, from what was handed over.
        s.apply(ClientEvent::AccountSwitched {
            next: Some(account("1")),
            cache: Some(Box::new(parted[0].clone())),
        });
        assert_eq!(s.conversations().len(), 1);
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
}
