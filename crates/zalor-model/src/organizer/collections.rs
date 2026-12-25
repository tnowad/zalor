//! Collections: named sets of messages the user picked.
//!
//! **Local only.** The Android client syncs its collections as binary frames on a socket of its
//! own and the PC bundle has no collection endpoint, so zalor keeps them on this device; they do
//! not match the phone's. Each entry is a self-contained copy, as for starred messages.

use serde::{Deserialize, Serialize};

use crate::ids::{ConvId, MsgId};
use crate::starred::StarredMessage;

/// The longest name kept, in characters.
pub const MAX_NAME: usize = 100;

/// One collection. `items` are newest added first; an item's `starred_at` is when it was added.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub items: Vec<StarredMessage>,
}

zalo_redact::redacted_debug!(struct Collection { id });

impl Collection {
    pub fn contains(&self, conv: &ConvId, msg: &MsgId) -> bool {
        self.items
            .iter()
            .any(|s| &s.conv == conv && &s.server_id == msg)
    }
}

/// The account's collections, in the order they were made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Collections(Vec<Collection>);

/// A name as kept: one line, trimmed, at most [`MAX_NAME`] characters; `None` when empty.
pub fn clean_name(name: &str) -> Option<String> {
    let one_line: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cut: String = one_line.trim().chars().take(MAX_NAME).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_owned())
}

impl Collections {
    pub fn all(&self) -> &[Collection] {
        &self.0
    }

    pub fn get(&self, id: u64) -> Option<&Collection> {
        self.0.iter().find(|c| c.id == id)
    }

    /// A new empty collection; `None` for an empty name.
    pub fn create(&mut self, name: &str) -> Option<u64> {
        let name = clean_name(name)?;
        // An id from a damaged file may be the highest there is: then the next free one.
        let id = match self
            .0
            .iter()
            .map(|c| c.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
        {
            Some(id) => id,
            None => (1..=u64::MAX).find(|id| self.get(*id).is_none())?,
        };
        self.0.push(Collection {
            id,
            name,
            items: Vec::new(),
        });
        Some(id)
    }

    pub fn rename(&mut self, id: u64, name: &str) -> bool {
        let Some(name) = clean_name(name) else {
            return false;
        };
        match self.0.iter_mut().find(|c| c.id == id) {
            Some(c) if c.name != name => {
                c.name = name;
                true
            }
            _ => false,
        }
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let before = self.0.len();
        self.0.retain(|c| c.id != id);
        self.0.len() != before
    }

    /// Adds `item` to the collection `id`, unless it is there already.
    pub fn add(&mut self, id: u64, item: StarredMessage) -> bool {
        match self.0.iter_mut().find(|c| c.id == id) {
            Some(c) if !c.contains(&item.conv, &item.server_id) => {
                c.items.insert(0, item);
                true
            }
            _ => false,
        }
    }

    pub fn remove(&mut self, id: u64, conv: &ConvId, msg: &MsgId) -> bool {
        let Some(c) = self.0.iter_mut().find(|c| c.id == id) else {
            return false;
        };
        let before = c.items.len();
        c.items
            .retain(|s| !(&s.conv == conv && &s.server_id == msg));
        c.items.len() != before
    }

    /// Drops the copies of a message that was recalled, deleted or has disappeared, or of every
    /// message of a conversation (`msg` `None`).
    pub fn drop_message(&mut self, conv: &ConvId, msg: Option<&MsgId>) -> bool {
        let mut changed = false;
        for c in &mut self.0 {
            let before = c.items.len();
            c.items
                .retain(|s| !(&s.conv == conv && msg.is_none_or(|m| &s.server_id == m)));
            changed |= c.items.len() != before;
        }
        changed
    }
}

#[cfg(test)]
mod damaged_tests {
    use super::*;

    #[test]
    fn a_stored_id_at_the_top_does_not_overflow() {
        let mut all: Collections =
            serde_json::from_str(r#"[{"id":18446744073709551615,"name":"a"}]"#).unwrap();
        assert_eq!(all.create("b"), Some(1));
        assert_eq!(all.create("c"), Some(2));
    }
}
