//! Whether anything more may go to a chat, from what was last heard: a person blocked (here or
//! on another device), a group left. Asked right before each upload and each message, so that
//! what was on its way through zalor when it happened (a forward to several chats, a file
//! still being shrunk) stops too.

use std::collections::HashSet;
use std::sync::{MutexGuard, PoisonError};

use zalo_realtime::ThreadKind;
use zalor_model::{AdminEvent, ClientEvent, ContactsEvent, ConvId};

use super::{BLOCKED, LEFT, Outbox};
use crate::real::map;

/// Why nothing goes while the block list is not known after it changed elsewhere.
pub(in crate::real) const ASK: &str = "outbox.reason_ask_blocked";

/// How well the block list is known.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum List {
    /// As last read, with what was done here since.
    #[default]
    Known,
    /// Changed on another device and being read.
    Loading,
    /// Changed, and it could not be read.
    Unread,
}

#[derive(Default)]
pub(super) struct Reach {
    blocked: HashSet<String>,
    left: HashSet<String>,
    list: List,
}

fn person(conv: &ConvId) -> Option<&str> {
    match map::parse_conv(conv) {
        Some((ThreadKind::User, id)) => Some(id),
        _ => None,
    }
}

impl Outbox {
    fn reach(&self) -> MutexGuard<'_, Reach> {
        self.reach.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Why nothing may go to `conv` now.
    pub(in crate::real) fn may_send(&self, conv: &ConvId) -> Result<(), &'static str> {
        let reach = self.reach();
        if reach.left.contains(conv.as_str()) {
            return Err(LEFT);
        }
        match person(conv) {
            Some(id) if reach.blocked.contains(id) => Err(BLOCKED),
            Some(_) if reach.list != List::Known => Err(ASK),
            _ => Ok(()),
        }
    }

    /// Whether what waits for `conv` should wait a moment: the block list is being read.
    pub(super) fn is_reading_blocks(&self, conv: &ConvId) -> bool {
        person(conv).is_some() && self.reach().list == List::Loading
    }

    /// The block list changed on another device and is about to be read.
    pub(in crate::real) fn blocks_changed(&self) {
        self.reach().list = List::Loading;
    }

    /// The user says to send to `conv` all the same: the server decides about a group they were
    /// taken out of, and about a block list that could not be read.
    pub(super) fn user_asks(&self, conv: &str) {
        let mut reach = self.reach();
        reach.left.remove(conv);
        if reach.list == List::Unread {
            reach.list = List::Known;
        }
    }

    /// Takes note of what `event` says about who may be written to. Returns the chats it has
    /// just closed, and why.
    pub(super) fn heard(&self, event: &ClientEvent) -> Vec<(ConvId, &'static str)> {
        let user = |id: &str| (map::conv_id(ThreadKind::User, id), BLOCKED);
        let mut reach = self.reach();
        match event {
            ClientEvent::Contacts(ContactsEvent::BlockChanged {
                user: who, blocked, ..
            }) => {
                if *blocked {
                    reach.blocked.insert(who.to_string());
                    return vec![user(who.as_str())];
                }
                reach.blocked.remove(who.as_str());
            }
            ClientEvent::Contacts(ContactsEvent::BlockedLoaded(list)) => {
                let now: HashSet<String> = list.iter().map(|b| b.user.to_string()).collect();
                let new = now.difference(&reach.blocked).map(|id| user(id)).collect();
                reach.blocked = now;
                reach.list = List::Known;
                return new;
            }
            ClientEvent::Contacts(ContactsEvent::BlockedFailed) => {
                if reach.list == List::Loading {
                    reach.list = List::Unread;
                }
            }
            ClientEvent::GroupAdmin(AdminEvent::Left { conv } | AdminEvent::Disbanded { conv }) => {
                reach.left.insert(conv.to_string());
                return vec![(conv.clone(), LEFT)];
            }
            ClientEvent::GroupAdmin(AdminEvent::MembersRemoved { conv, users, .. })
                if users.iter().any(|u| u.as_str() == self.uid) =>
            {
                reach.left.insert(conv.to_string());
                return vec![(conv.clone(), LEFT)];
            }
            ClientEvent::GroupAdmin(AdminEvent::MembersJoined { conv, users, .. })
                if users.iter().any(|u| u.as_str() == self.uid) =>
            {
                reach.left.remove(conv.as_str());
            }
            _ => {}
        }
        Vec::new()
    }
}
