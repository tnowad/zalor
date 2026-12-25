//! Whether anything more may go to a chat, from what was last heard: a person blocked (here or
//! on another device), a group left. Asked right before each upload and each message, so that
//! what was on its way through zalor when it happened (a forward to several chats, a file
//! still being shrunk) stops too.

use std::collections::{HashMap, HashSet};
use std::sync::{MutexGuard, PoisonError};
use std::time::Instant;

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
    /// Groups left or taken out of, and when that was heard.
    left: HashMap<String, Instant>,
    /// The groups behind the invitation links looked at.
    links: HashMap<String, ConvId>,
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
        if reach.left.contains_key(conv.as_str()) {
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

    /// The groups the server lists the account in, asked for at `asked`: what was heard of
    /// leaving one of them before that is over. What was stopped then stays stopped.
    pub(in crate::real) fn member_of<'a>(
        &self,
        groups: impl IntoIterator<Item = &'a str>,
        asked: Instant,
    ) {
        let mut reach = self.reach();
        for id in groups {
            let conv = map::conv_id(ThreadKind::Group, id);
            if reach.left.get(conv.as_str()).is_some_and(|&at| at < asked) {
                reach.left.remove(conv.as_str());
            }
        }
    }

    /// Whether some group is taken as left.
    pub(in crate::real) fn has_left(&self) -> bool {
        !self.reach().left.is_empty()
    }

    /// The group an invitation link leads to.
    pub(in crate::real) fn knows_link(&self, link: &str, group: &str) {
        let conv = map::conv_id(ThreadKind::Group, group);
        self.reach().links.insert(link.to_owned(), conv);
    }

    /// The server let the account in by `link`. Returns whether some group may still be taken
    /// as left and only a fresh list can say.
    pub(in crate::real) fn joined(&self, link: &str) -> bool {
        let mut reach = self.reach();
        match reach.links.get(link).cloned() {
            Some(conv) => {
                reach.left.remove(conv.as_str());
                false
            }
            None => !reach.left.is_empty(),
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
                reach.left.insert(conv.to_string(), Instant::now());
                return vec![(conv.clone(), LEFT)];
            }
            ClientEvent::GroupAdmin(AdminEvent::MembersRemoved { conv, users, .. })
                if users.iter().any(|u| u.as_str() == self.uid) =>
            {
                reach.left.insert(conv.to_string(), Instant::now());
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
