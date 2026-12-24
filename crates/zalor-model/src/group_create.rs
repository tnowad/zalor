//! Creating a group (docs/re/group-create.md): the "New group" dialog's request, its checks
//! (as the official client's), and the model's side of [`crate::Command::CreateGroup`] and
//! [`crate::ClientEvent::GroupCreated`].

use crate::ids::UserId;

/// Longest group name (`group_config.max_group_name_length`).
pub const MAX_NAME_CHARS: usize = 50;
/// Fewest members to pick besides the account (a group has 3 people or more).
pub const MIN_MEMBERS: usize = 2;
/// Characters a group name may not have.
pub const INVALID_NAME_CHARS: &[char] = &['`', '~', '!', '@', '#', '%', '*', '^', '$'];

/// A group to create.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct NewGroup {
    /// May be empty: the group is then named after its members.
    pub name: String,
    /// The members besides the account, in the order picked.
    pub members: Vec<UserId>,
    /// Their names, for the default group name.
    pub member_names: Vec<String>,
    /// A photo for the group (encoded: JPEG, PNG, ...).
    pub avatar: Option<Vec<u8>>,
}

zalo_redact::redacted_debug!(
    struct NewGroup {}
);

impl NewGroup {
    /// Why the group cannot be created yet, as the dialog says it; `None` when it can.
    pub fn problem(&self) -> Option<&'static str> {
        if self.name.contains(INVALID_NAME_CHARS) {
            Some("The group name has characters that are not allowed.")
        } else if self.name.trim().chars().count() > MAX_NAME_CHARS {
            Some("The group name is too long (50 characters at most).")
        } else if self.members.len() < MIN_MEMBERS {
            Some("Pick at least 2 people: a group has 3 or more members.")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, n: usize) -> NewGroup {
        NewGroup {
            name: name.into(),
            members: (0..n).map(|i| UserId::new(i.to_string())).collect(),
            ..NewGroup::default()
        }
    }

    #[test]
    fn checks_like_the_official_dialog() {
        assert_eq!(group("", 2).problem(), None);
        assert_eq!(group("Gia đình", 5).problem(), None);
        assert!(group("Gia đình", 1).problem().is_some());
        assert!(group("a#b", 3).problem().is_some());
        assert!(group(&"x".repeat(51), 3).problem().is_some());
    }
}
