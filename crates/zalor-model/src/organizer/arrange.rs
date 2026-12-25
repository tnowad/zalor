//! How the account arranges its chat list on this device: own folders, the order of the list's
//! tabs, archived chats and snoozes. **Local only**: nothing here is sent to Zalo. Stored in a
//! cache file of its own, so it goes at sign-out and an older version does not drop it.

use std::collections::{BTreeMap, BTreeSet};

use serde::de::{DeserializeOwned, Deserializer, IgnoredAny};
use serde::{Deserialize, Serialize};

use crate::ids::{ConvId, MsgId, Timestamp};

/// An entry as this version knows it, or one it does not (a newer version's).
#[derive(Deserialize)]
#[serde(untagged)]
enum Entry<T> {
    Known(T),
    Unknown(IgnoredAny),
}

impl<T> Entry<T> {
    fn known(self) -> Option<T> {
        match self {
            Self::Known(entry) => Some(entry),
            Self::Unknown(_) => None,
        }
    }
}

/// Reads a list and leaves out what cannot be understood, so that the rest is not lost with it.
fn known<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    let all = Vec::<Entry<T>>::deserialize(d)?;
    Ok(all.into_iter().filter_map(Entry::known).collect())
}

/// [`known`] for what is kept by chat.
fn known_by_chat<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    d: D,
) -> Result<BTreeMap<ConvId, T>, D::Error> {
    let all = BTreeMap::<ConvId, Entry<T>>::deserialize(d)?;
    Ok(all
        .into_iter()
        .filter_map(|(conv, entry)| Some((conv, entry.known()?)))
        .collect())
}

/// A kind a newer version added reads as any.
fn known_kind<'de, D: Deserializer<'de>>(d: D) -> Result<ChatKind, D::Error> {
    Ok(Entry::deserialize(d)?.known().unwrap_or_default())
}

/// The longest folder name kept, in characters.
pub const MAX_FOLDER_NAME: usize = 40;
/// The most folders of one account.
pub const MAX_FOLDERS: usize = 30;

/// Which kind of chat a folder takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    #[default]
    Any,
    People,
    Groups,
}

/// What puts a chat in a folder: it is among `chats`, or it matches every rule that is set
/// (one of `labels`, the kind). With no rule set only the chosen chats are in.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderRules {
    pub labels: BTreeSet<i64>,
    #[serde(deserialize_with = "known_kind")]
    pub kind: ChatKind,
    pub chats: BTreeSet<ConvId>,
}

zalo_redact::redacted_debug!(struct FolderRules { kind });

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub id: u32,
    pub name: String,
    /// An index into the UI's folder icons.
    pub icon: u8,
    pub rules: FolderRules,
}

zalo_redact::redacted_debug!(struct Folder { id, icon });

/// One tab (or side-list entry) of the chat list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Slot {
    /// "Focused", or every chat while the two priority tabs are off.
    #[default]
    Focused,
    Other,
    MediaBox,
    Folder(u32),
}

/// A chat taken out of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Archived {
    /// The chat's last activity when it was archived.
    pub at: Timestamp,
    /// Anything newer than `at` brings it back.
    pub returns: bool,
}

/// A message to be reminded of.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSnooze {
    pub conv: ConvId,
    pub msg: MsgId,
    pub until: Timestamp,
}

zalo_redact::redacted_debug!(struct MessageSnooze { until });

/// A chat that came back from a snooze: it sorts as if active at `at`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Woken {
    pub at: Timestamp,
    /// The message the snooze was about.
    #[serde(default)]
    pub msg: Option<MsgId>,
    /// Opened since.
    #[serde(default)]
    pub seen: bool,
}

zalo_redact::redacted_debug!(struct Woken { at, seen });

/// Everything of [`crate::State::arrangement`].
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrangement {
    #[serde(deserialize_with = "known")]
    pub folders: Vec<Folder>,
    /// The user's order of the tabs; what is missing follows in the default order.
    #[serde(deserialize_with = "known")]
    pub order: Vec<Slot>,
    /// The Media Box is a tab instead of a line of the list.
    pub media_box_tab: bool,
    /// Archived chats stay archived when a message arrives.
    pub archive_stays: bool,
    #[serde(deserialize_with = "known_by_chat")]
    pub archived: BTreeMap<ConvId, Archived>,
    /// Snoozed chats and when they come back.
    #[serde(deserialize_with = "known_by_chat")]
    pub snoozed: BTreeMap<ConvId, Timestamp>,
    #[serde(deserialize_with = "known")]
    pub messages: Vec<MessageSnooze>,
    #[serde(deserialize_with = "known_by_chat")]
    pub woken: BTreeMap<ConvId, Woken>,
}

zalo_redact::redacted_debug!(struct Arrangement { media_box_tab, archive_stays });

/// A folder name as kept; `None` when empty.
pub fn clean_folder_name(name: &str) -> Option<String> {
    let cut: String = super::collections::clean_name(name)?
        .chars()
        .take(MAX_FOLDER_NAME)
        .collect();
    Some(cut.trim_end().to_owned())
}

impl Arrangement {
    /// Forgets the snoozes that are over at `now`: those of an old backup are not to ring
    /// when it is restored.
    pub fn drop_overdue(&mut self, now: Timestamp) {
        self.snoozed.retain(|_, until| *until > now);
        self.messages.retain(|m| m.until > now);
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn folder(&self, id: u32) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// Saves `folder`: an id of 0 makes a new one. The id, or `None` for an empty name or too
    /// many folders.
    pub fn put_folder(&mut self, mut folder: Folder) -> Option<u32> {
        folder.name = clean_folder_name(&folder.name)?;
        if let Some(old) = self.folders.iter_mut().find(|f| f.id == folder.id) {
            let id = folder.id;
            *old = folder;
            return Some(id);
        }
        if self.folders.len() >= MAX_FOLDERS {
            return None;
        }
        folder.id = self.folders.iter().map(|f| f.id).max().unwrap_or(0) + 1;
        let id = folder.id;
        self.folders.push(folder);
        Some(id)
    }

    pub fn delete_folder(&mut self, id: u32) {
        self.folders.retain(|f| f.id != id);
        self.order.retain(|s| *s != Slot::Folder(id));
    }

    /// Every tab there is, in the user's order.
    pub fn slots(&self) -> Vec<Slot> {
        // One allocation: the list asks on every frame.
        let fixed = [Slot::Focused, Slot::Other, Slot::MediaBox];
        let folders = self.folders.iter().map(|f| Slot::Folder(f.id));
        let mut out: Vec<Slot> = Vec::with_capacity(fixed.len() + self.folders.len());
        let ordered = self.order.iter().copied().filter(|s| match s {
            Slot::Folder(id) => self.folder(*id).is_some(),
            _ => true,
        });
        for slot in ordered.chain(fixed).chain(folders) {
            if !out.contains(&slot) {
                out.push(slot);
            }
        }
        out
    }

    /// Moves `slot` one place up or down among [`Self::slots`].
    pub fn move_slot(&mut self, slot: Slot, down: bool) {
        let mut order = self.slots();
        let Some(at) = order.iter().position(|s| *s == slot) else {
            return;
        };
        let to = if down {
            (at + 1).min(order.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        order.swap(at, to);
        self.order = order;
    }

    /// Forgets what was kept for a chat that is gone.
    pub fn forget(&mut self, conv: &ConvId) {
        self.archived.remove(conv);
        self.snoozed.remove(conv);
        self.woken.remove(conv);
        self.messages.retain(|m| &m.conv != conv);
    }

    /// Takes what is kept for `conv` out, to be given back by [`Self::put_back`].
    pub(crate) fn take(&mut self, conv: &ConvId) -> Self {
        let mut out = Self::default();
        out.archived
            .extend(self.archived.remove(conv).map(|a| (conv.clone(), a)));
        out.snoozed
            .extend(self.snoozed.remove(conv).map(|t| (conv.clone(), t)));
        out.woken
            .extend(self.woken.remove(conv).map(|w| (conv.clone(), w)));
        let (mine, rest) = std::mem::take(&mut self.messages)
            .into_iter()
            .partition(|m| &m.conv == conv);
        out.messages = mine;
        self.messages = rest;
        out
    }

    /// Gives back what [`Self::take`] took.
    pub(crate) fn put_back(&mut self, taken: Self) {
        self.archived.extend(taken.archived);
        self.snoozed.extend(taken.snoozed);
        self.woken.extend(taken.woken);
        self.messages.extend(taken.messages);
    }

    /// Takes back what changed from `before` to `after` in the archive, the snoozes and the
    /// folders' chosen chats ("Undo"). What has changed again since, and everything the action
    /// did not touch, stays as it is now.
    pub fn revert(&mut self, before: &Self, after: &Self) {
        revert_map(&mut self.archived, &before.archived, &after.archived);
        revert_map(&mut self.snoozed, &before.snoozed, &after.snoozed);
        revert_map(&mut self.woken, &before.woken, &after.woken);
        let find = |all: &[MessageSnooze], like: &MessageSnooze| {
            all.iter()
                .find(|m| m.conv == like.conv && m.msg == like.msg)
                .cloned()
        };
        for touched in before.messages.iter().chain(&after.messages) {
            let (was, made) = (
                find(&before.messages, touched),
                find(&after.messages, touched),
            );
            if was == made || find(&self.messages, touched) != made {
                continue;
            }
            self.messages
                .retain(|m| !(m.conv == touched.conv && m.msg == touched.msg));
            self.messages.extend(was);
        }
        for folder in &mut self.folders {
            let (Some(was), Some(made)) = (before.folder(folder.id), after.folder(folder.id))
            else {
                continue;
            };
            for conv in was.rules.chats.symmetric_difference(&made.rules.chats) {
                if folder.rules.chats.contains(conv) != made.rules.chats.contains(conv) {
                    continue;
                }
                if was.rules.chats.contains(conv) {
                    folder.rules.chats.insert(conv.clone());
                } else {
                    folder.rules.chats.remove(conv);
                }
            }
        }
    }

    /// Takes in what a cache or a backup holds, keeping what there is here: what a backup
    /// restored into a running app says of a chat or a setting that has its own here is older.
    pub(crate) fn merge_cached(&mut self, cached: Self) {
        if self.is_empty() {
            *self = cached;
            return;
        }
        if self.folders.is_empty() {
            self.folders = cached.folders;
            self.order = cached.order;
        }
        let here: BTreeSet<ConvId> = self
            .archived
            .keys()
            .chain(self.snoozed.keys())
            .chain(self.woken.keys())
            .cloned()
            .collect();
        for (conv, a) in cached.archived {
            if !here.contains(&conv) {
                self.archived.insert(conv, a);
            }
        }
        for (conv, until) in cached.snoozed {
            if !here.contains(&conv) {
                self.snoozed.insert(conv, until);
            }
        }
        for m in cached.messages {
            if !self
                .messages
                .iter()
                .any(|n| n.conv == m.conv && n.msg == m.msg)
            {
                self.messages.push(m);
            }
        }
        for (conv, w) in cached.woken {
            if !here.contains(&conv) {
                self.woken.insert(conv, w);
            }
        }
    }
}

fn revert_map<T: Clone + PartialEq>(
    now: &mut BTreeMap<ConvId, T>,
    before: &BTreeMap<ConvId, T>,
    after: &BTreeMap<ConvId, T>,
) {
    for conv in before.keys().chain(after.keys()) {
        let (was, made) = (before.get(conv), after.get(conv));
        if was != made && now.get(conv) == made {
            match was {
                Some(value) => now.insert(conv.clone(), value.clone()),
                None => now.remove(conv),
            };
        }
    }
}

#[cfg(test)]
mod lenient_tests {
    use super::*;

    #[test]
    fn what_a_newer_version_added_does_not_take_the_rest_with_it() {
        let text = r#"{
            "folders": [{"id": 1, "name": "Work", "rules": {"kind": "Channels"}}, 7],
            "order": ["Focused", "Stories", {"Folder": 1}],
            "archived": {"u:a": {"at": 5, "returns": true}, "u:b": "later"},
            "snoozed": {"u:c": 9, "u:d": {"every": "day"}},
            "messages": [{"conv": "u:a"}],
            "new_thing": 1
        }"#;
        let read: Arrangement = serde_json::from_str(text).unwrap();
        assert_eq!(read.folders.len(), 1);
        assert_eq!(read.folders[0].rules.kind, ChatKind::Any);
        assert_eq!(read.order, [Slot::Focused, Slot::Folder(1)]);
        assert_eq!(read.archived.len(), 1);
        assert_eq!(read.snoozed.len(), 1);
        assert!(read.messages.is_empty());
    }

    #[test]
    fn overdue_snoozes_are_forgotten() {
        let mut a = Arrangement::default();
        a.snoozed.insert(ConvId::new("old"), Timestamp(10));
        a.snoozed.insert(ConvId::new("new"), Timestamp(30));
        a.messages.push(MessageSnooze {
            conv: ConvId::new("old"),
            msg: MsgId::new("1"),
            until: Timestamp(20),
        });
        a.drop_overdue(Timestamp(20));
        assert_eq!(a.snoozed.keys().collect::<Vec<_>>(), [&ConvId::new("new")]);
        assert!(a.messages.is_empty());
    }
}
