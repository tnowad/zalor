//! Contacts intents on [`State`] (`crate::contacts`) and opening a chat with anyone.

use super::State;
use crate::contacts::{
    ALREADY_FRIENDS, Contacts, ContactsCommand, ContactsEvent, NOW_FRIENDS, Notice, Resolution,
};
use crate::domain::{Conversation, ConversationKind};
use crate::event::Command;
use crate::ids::{ConvId, UserId};

/// The conversation id of a 1-1 chat with `peer`, as the real backend names it
/// (`crates/zalor-backend/src/real/map/mod.rs`: `u:<uid>`).
pub fn direct_conv_id(peer: &UserId) -> ConvId {
    ConvId::new(format!("u:{peer}"))
}

impl State {
    pub fn contacts(&self) -> &Contacts {
        &self.contacts
    }

    pub fn contacts_mut(&mut self) -> &mut Contacts {
        &mut self.contacts
    }

    pub(super) fn apply_contacts(&mut self, event: ContactsEvent) {
        // A new friend is no stranger any more: their chat leaves the "Strangers" row.
        match &event {
            ContactsEvent::RequestResolved {
                user,
                resolution: Resolution::Accepted,
                ..
            }
            | ContactsEvent::FriendshipChanged {
                user,
                friends: true,
            }
            | ContactsEvent::RequestFailed {
                user,
                code: NOW_FRIENDS | ALREADY_FRIENDS,
            } => self.clear_stranger(user),
            _ => {}
        }
        // Blocked here or on another device: nothing planned for them goes by itself.
        match &event {
            ContactsEvent::BlockChanged {
                user,
                blocked: true,
                ..
            } => self.planned_stop_person(user),
            ContactsEvent::BlockedLoaded(list) => {
                for blocked in list {
                    self.planned_stop_person(&blocked.user);
                }
            }
            _ => {}
        }
        match self.contacts.apply(event) {
            Notice::None => {}
            Notice::Info(text) => self.info = Some(text),
            Notice::Error(message) => self.last_error = Some(message),
        }
    }

    fn clear_stranger(&mut self, user: &UserId) {
        let id = self
            .direct_conversation(user)
            .cloned()
            .unwrap_or_else(|| direct_conv_id(user));
        if let Some(c) = self.conversations.get_mut(&id)
            && c.stranger
        {
            c.stranger = false;
            c.rev += 1;
        }
    }

    /// Asks for the request lists, the block list and the friends' birthdays.
    pub fn request_contacts(&mut self) -> Option<Command> {
        self.account()?;
        Some(Command::Contacts(ContactsCommand::Load))
    }

    /// Asks for the block list; `None` when signed out, loaded, on its way or failed.
    pub fn request_blocked(&mut self) -> Option<Command> {
        self.account()?;
        self.contacts.request_blocked().map(Command::Contacts)
    }

    /// Reads the block list again after a failure.
    pub fn retry_blocked(&mut self) -> Option<Command> {
        self.contacts.retry_blocked();
        self.request_blocked()
    }

    /// Looks `phone` up; text with letters and no spaces is a username. `None` when the text
    /// is neither (the lookup then says so).
    pub fn find_by_phone(&mut self, phone: &str) -> Option<Command> {
        self.account()?;
        let phone = phone.trim();
        // Usernames are often written with a leading `@`.
        let phone = phone.strip_prefix('@').unwrap_or(phone);
        let username =
            phone.chars().any(char::is_alphabetic) && !phone.contains(char::is_whitespace);
        self.contacts.set_lookup_by_username(username);
        if username {
            self.contacts.begin_lookup(phone);
            return Some(Command::Contacts(ContactsCommand::FindByUsername {
                username: phone.to_owned(),
            }));
        }
        if phone.chars().filter(char::is_ascii_digit).count() < 8 {
            self.contacts.set_invalid_phone(phone);
            return None;
        }
        self.contacts.begin_lookup(phone);
        Some(Command::Contacts(ContactsCommand::FindByPhone {
            phone: phone.to_owned(),
        }))
    }

    /// Asks for the account's own QR code, unless it is known.
    pub fn request_my_qr(&mut self) -> Option<Command> {
        self.account()?;
        self.contacts
            .my_qr()
            .is_none()
            .then_some(Command::Contacts(ContactsCommand::LoadMyQr))
    }

    pub fn set_oa_blocked(&mut self, user: &UserId, blocked: bool) -> Option<Command> {
        self.contacts.begin(user).then(|| {
            Command::Contacts(ContactsCommand::SetOaBlocked {
                user: user.clone(),
                blocked,
            })
        })
    }

    /// Dismisses the suggestion of `user`.
    pub fn dismiss_suggestion(&mut self, user: &UserId) -> Option<Command> {
        let (src, kind) = self
            .contacts
            .suggestions()
            .iter()
            .find(|s| &s.user == user)
            .map(|s| (s.src, s.kind))?;
        self.contacts.begin(user).then(|| {
            Command::Contacts(ContactsCommand::DismissSuggestion {
                user: user.clone(),
                src,
                kind,
            })
        })
    }

    /// Sends a friend request. `None` when one is running, or the person is the account.
    pub fn send_friend_request(&mut self, user: &UserId, message: &str) -> Option<Command> {
        if self.my_id() == Some(user) || !self.contacts.begin(user) {
            return None;
        }
        Some(Command::Contacts(ContactsCommand::SendRequest {
            user: user.clone(),
            message: message.trim().to_owned(),
            source: self.contacts.source_of(user),
            hide_activities: self.contacts.hides_activities_from(user),
        }))
    }

    /// The "Allow them to view my activities" box of the requests with `user`.
    pub fn set_hide_activities_from(&mut self, user: &UserId, hide: bool) {
        self.contacts.set_hide_activities_from(user, hide);
    }

    pub fn accept_friend_request(&mut self, user: &UserId) -> Option<Command> {
        self.contacts.begin(user).then(|| {
            Command::Contacts(ContactsCommand::Accept {
                user: user.clone(),
                hide_activities: self.contacts.hides_activities_from(user),
            })
        })
    }

    pub fn decline_friend_request(&mut self, user: &UserId) -> Option<Command> {
        self.contacts
            .begin(user)
            .then(|| Command::Contacts(ContactsCommand::Decline { user: user.clone() }))
    }

    pub fn undo_friend_request(&mut self, user: &UserId) -> Option<Command> {
        self.contacts
            .begin(user)
            .then(|| Command::Contacts(ContactsCommand::Undo { user: user.clone() }))
    }

    pub fn block_user(&mut self, user: &UserId) -> Option<Command> {
        if self.my_id() == Some(user) {
            return None;
        }
        // What was planned for the person does not go by itself any more.
        self.planned_stop_person(user);
        self.contacts
            .begin(user)
            .then(|| Command::Contacts(ContactsCommand::Block { user: user.clone() }))
    }

    pub fn unblock_user(&mut self, user: &UserId) -> Option<Command> {
        self.contacts
            .begin(user)
            .then(|| Command::Contacts(ContactsCommand::Unblock { user: user.clone() }))
    }

    pub fn set_feed_blocked(&mut self, user: &UserId, blocked: bool) -> Option<Command> {
        self.contacts.begin(user).then(|| {
            Command::Contacts(ContactsCommand::SetFeedBlocked {
                user: user.clone(),
                blocked,
            })
        })
    }

    /// Removes `user` from the friends. `None` when an action on them is running.
    pub fn unfriend(&mut self, user: &UserId) -> Option<Command> {
        if self.my_id() == Some(user) {
            return None;
        }
        self.contacts
            .begin(user)
            .then(|| Command::Contacts(ContactsCommand::Unfriend { user: user.clone() }))
    }

    /// The "Friend requests" page was shown: its requests count as seen. The badge clears at
    /// once; the server learns of it. `None` when nothing was unseen.
    pub fn mark_requests_seen(&mut self) -> Option<Command> {
        let users = self.contacts.unseen_users();
        self.contacts.mark_seen();
        (!users.is_empty()).then_some(Command::Contacts(ContactsCommand::MarkRequestsSeen {
            users,
        }))
    }

    /// Asks for the group invitations received.
    pub fn request_invites(&mut self) -> Option<Command> {
        self.account()?;
        Some(Command::Contacts(ContactsCommand::LoadInvites))
    }

    pub fn accept_invite(&mut self, group: &str) -> Option<Command> {
        self.contacts.begin_invite(group).then(|| {
            Command::Contacts(ContactsCommand::AcceptInvite {
                group: group.to_owned(),
            })
        })
    }

    pub fn decline_invite(&mut self, group: &str, block: bool) -> Option<Command> {
        self.contacts.begin_invite(group).then(|| {
            Command::Contacts(ContactsCommand::DeclineInvite {
                group: group.to_owned(),
                block,
            })
        })
    }

    /// Asks once for what the profile dialog of `user` shows.
    pub fn request_details(&mut self, user: &UserId) -> Option<Command> {
        self.account()?;
        if self.contacts.details(user).is_some() {
            return None;
        }
        self.contacts.mark_details_requested(user);
        Some(Command::Contacts(ContactsCommand::LoadDetails {
            user: user.clone(),
        }))
    }

    /// Opens the 1-1 chat with `peer`. With no chat yet (a friend or a search result nobody
    /// wrote to) an empty local conversation is made: it is not in the chat list until its
    /// first message, and nothing is asked of the server for its history. `name` and `avatar`
    /// are used when the profile is unknown. Returns the id to show and the commands to send.
    pub fn open_direct(
        &mut self,
        peer: &UserId,
        name: Option<&str>,
        avatar: Option<&str>,
    ) -> Option<(ConvId, Vec<Command>)> {
        self.account()?;
        if self.my_id() == Some(peer) {
            return None;
        }
        let existing = self
            .direct_conversation(peer)
            .cloned()
            .or_else(|| self.direct_draft(peer));
        let id = if let Some(id) = existing {
            id
        } else {
            self.make_draft(peer, name, avatar)
        };
        let commands = self.open_conversation(&id);
        Some((id, commands))
    }

    /// An empty local conversation with `peer`, kept out of the chat list until it has a message.
    pub(super) fn make_draft(
        &mut self,
        peer: &UserId,
        name: Option<&str>,
        avatar: Option<&str>,
    ) -> ConvId {
        let profile = self.profiles.get(peer);
        let name = profile
            .map(|p| p.display_name.clone())
            .or_else(|| name.filter(|n| !n.is_empty()).map(str::to_owned))
            .unwrap_or_else(|| peer.to_string());
        let avatar_url = profile
            .and_then(|p| p.avatar_url.clone())
            .or_else(|| avatar.map(str::to_owned));
        let id = direct_conv_id(peer);
        let mut c = Conversation::new(
            id.clone(),
            ConversationKind::Direct { peer: peer.clone() },
            name,
        );
        c.avatar_url = avatar_url;
        self.conversations.insert(id.clone(), c);
        self.contacts.drafts.insert(id.clone());
        self.windows.entry(id.clone()).or_default().requested = true;
        self.reposition(&id);
        id
    }

    pub(super) fn direct_draft(&self, peer: &UserId) -> Option<ConvId> {
        self.contacts
            .drafts
            .iter()
            .find_map(|id| match &self.conversations.get(id)?.kind {
                ConversationKind::Direct { peer: p } if p == peer => Some(id.clone()),
                _ => None,
            })
    }
}

#[cfg(test)]
mod tests {
    use crate::{Account, ClientEvent, ContactsEvent, State, UserId};

    #[test]
    fn the_block_list_is_asked_for_once_and_again_only_when_told() {
        let mut state = State::new();
        assert!(state.request_blocked().is_none());
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(state.request_blocked().is_some());
        assert!(state.request_blocked().is_none());
        state.apply(ClientEvent::Contacts(ContactsEvent::BlockedFailed));
        assert!(state.request_blocked().is_none());
        assert!(state.retry_blocked().is_some());
    }
}
