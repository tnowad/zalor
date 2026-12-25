//! What the account keeps on this device only, beside its chats: the Media Box settings, the
//! user's collections of messages, notes about people and reminder switches. Stored in the
//! per-account chat cache (so it goes at sign-out) and never sent to Zalo.

pub mod arrange;
pub mod catchup;
pub mod collections;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::ids::UserId;

use collections::Collections;

/// Everything of [`crate::State::organizer`].
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // independent switches
pub struct Organizer {
    /// Official accounts are listed as ordinary chats instead of in the Media Box folder.
    pub media_box_off: bool,
    /// The Media Box line stays at the top of the chat list.
    pub media_box_pinned: bool,
    pub collections: Collections,
    /// Notes the user wrote about people.
    pub notes: BTreeMap<UserId, String>,
    /// How many days before a friend's birthday to remind as well; 0 = only on the day.
    pub birthday_days_before: u8,
    /// No local notification when a to-do task falls due.
    pub task_reminders_off: bool,
    /// Tasks already reminded of, as `id:due`.
    pub tasks_reminded: BTreeSet<String>,
    /// The account's own dated reminders and what is known of the chats'.
    pub planner: crate::planner::Planner,
    /// What "Catch up" keeps ([`catchup`]).
    pub catchup: catchup::CatchUpData,
}

/// Most characters of a note about a person.
pub const MAX_NOTE: usize = 1000;

impl Organizer {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Takes in what a cache holds: as it is while nothing was changed since start-up, else
    /// what the cache has and this one says nothing about.
    pub(crate) fn merge_cached(&mut self, cached: Self) {
        if self.is_empty() {
            *self = cached;
            return;
        }
        self.media_box_off |= cached.media_box_off;
        self.media_box_pinned |= cached.media_box_pinned;
        self.task_reminders_off |= cached.task_reminders_off;
        if self.birthday_days_before == 0 {
            self.birthday_days_before = cached.birthday_days_before;
        }
        if self.collections.all().is_empty() {
            self.collections = cached.collections;
        }
        for (user, note) in cached.notes {
            self.notes.entry(user).or_insert(note);
        }
        self.tasks_reminded.extend(cached.tasks_reminded);
        self.planner.merge(cached.planner);
        self.catchup.merge_cached(cached.catchup);
    }

    /// The note about `user`, if any.
    pub fn note(&self, user: &UserId) -> Option<&str> {
        self.notes.get(user).map(String::as_str)
    }

    /// Keeps `text` (trimmed, at most [`MAX_NOTE`] characters) about `user`; empty text removes
    /// the note. Whether anything changed.
    pub fn set_note(&mut self, user: &UserId, text: &str) -> bool {
        let text: String = text.trim().chars().take(MAX_NOTE).collect();
        if text.is_empty() {
            return self.notes.remove(user).is_some();
        }
        if self.note(user) == Some(text.as_str()) {
            return false;
        }
        self.notes.insert(user.clone(), text);
        true
    }
}

zalo_redact::redacted_debug!(struct Organizer { media_box_off, media_box_pinned });
