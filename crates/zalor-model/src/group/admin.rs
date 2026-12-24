//! Group administration: roles, what each role may do under each setting, the group's settings,
//! join link, join requests and blocked people, and the commands and events around them
//! (`docs/re/group-admin.md`).
//!
//! The roster itself (owner, deputies, members) is the composer's [`GroupMembers`]; this module
//! adds the rules ([`Role`], [`Action`], [`Role::may`], [`Role::may_manage`]) and the rest of
//! what the info panel and the dialogs show ([`GroupAdminInfo`], kept per group by
//! [`GroupAdmin`]). [`crate::State::admin_command`] checks the rules before a command leaves, and
//! [`crate::State::apply`] applies [`AdminEvent`]s, whether they are the answer to a command or
//! a realtime control from another admin.
//!
//! Creating a group (docs/re/group-create.md): the "New group" dialog's request, its checks
//! (as the official client's), and the model's side of [`crate::Command::CreateGroup`] and
//! [`crate::ClientEvent::GroupCreated`].

use std::collections::HashMap;

use crate::compose::GroupMembers;
use crate::ids::{ConvId, Timestamp, UserId};

/// The `reason` of a command the account's role does not allow (the UI says it in words).
pub const NOT_ALLOWED: &str = "not allowed";

/// What a person is in a group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// The group's key holder ("trưởng nhóm", `creatorId`): everything, and only they may
    /// disband it, name deputies or hand the group over.
    Owner,
    /// A deputy ("phó nhóm", `adminIds`).
    Deputy,
    #[default]
    Member,
}

impl Role {
    /// The role of `user` in a group with `roster`; a member when the roster is not loaded.
    pub fn of(roster: Option<&GroupMembers>, user: &UserId) -> Self {
        let Some(r) = roster else {
            return Self::Member;
        };
        if r.owner.as_ref() == Some(user) {
            Self::Owner
        } else if r.admins.contains(user) {
            Self::Deputy
        } else {
            Self::Member
        }
    }

    /// Owner or deputy.
    pub fn is_admin(self) -> bool {
        self != Self::Member
    }
}

/// Something a person does in a group that a setting can restrict or reserve to admins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Change the name, avatar and description (`blockName`).
    ChangeInfo,
    /// Pin messages (`setTopicOnly`).
    PinMessage,
    /// Create notes and reminders (`lockCreatePost`).
    CreateNote,
    /// Create polls (`lockCreatePoll`).
    CreatePoll,
    /// Send messages (`lockSendMsg`).
    SendMessage,
    /// See the whole member list (`lockViewMember`).
    ViewMembers,
    /// Change the group's settings, turn the join link on and off and review join requests.
    Manage,
    /// Disband the group.
    Disband,
}

/// What an admin does to another person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manage {
    /// Remove from the group, or block from rejoining.
    Remove,
    /// Name a deputy.
    MakeDeputy,
    /// Take the deputy role away.
    RemoveDeputy,
    /// Hand the group over.
    TransferOwner,
}

impl Role {
    /// Whether this role may do `action` under `settings`.
    pub fn may(self, action: Action, settings: &GroupSettings) -> bool {
        let locked = match action {
            Action::ChangeInfo => settings.block_name,
            Action::PinMessage => settings.set_topic_only,
            Action::CreateNote => settings.lock_create_post,
            Action::CreatePoll => settings.lock_create_poll,
            Action::SendMessage => settings.lock_send_msg,
            Action::ViewMembers => settings.lock_view_member,
            Action::Manage => true,
            Action::Disband => return self == Self::Owner,
        };
        self.is_admin() || !locked
    }

    /// Whether this role may do `what` to somebody who is `target`. Nobody manages the owner;
    /// deputies manage members only; the rest is the owner's.
    pub fn may_manage(self, what: Manage, target: Self) -> bool {
        if target == Self::Owner {
            return false;
        }
        match what {
            Manage::Remove => match self {
                Self::Owner => true,
                Self::Deputy => target == Self::Member,
                Self::Member => false,
            },
            Manage::MakeDeputy => self == Self::Owner && target == Self::Member,
            Manage::RemoveDeputy => self == Self::Owner && target == Self::Deputy,
            Manage::TransferOwner => self == Self::Owner,
        }
    }
}

/// The group's switches, as the official settings page shows them. `true` is the restrictive
/// side of the lock switches (`block_name`, `lock_*`, `set_topic_only`), the permissive one of
/// `sign_admin_msg`, `enable_msg_history` and `join_appr`.
#[allow(clippy::struct_excessive_bools)] // one switch each, as on the wire
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupSettings {
    /// Only admins change the name and avatar.
    pub block_name: bool,
    /// Admin messages are highlighted.
    pub sign_admin_msg: bool,
    /// Only admins pin messages.
    pub set_topic_only: bool,
    /// New members read the recent messages.
    pub enable_msg_history: bool,
    /// New members need an admin's approval.
    pub join_appr: bool,
    /// Only admins create notes and reminders.
    pub lock_create_post: bool,
    /// Only admins create polls.
    pub lock_create_poll: bool,
    /// Only admins send messages.
    pub lock_send_msg: bool,
    /// Only admins see the full member list.
    pub lock_view_member: bool,
}

/// The join link of a group.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GroupLink {
    pub enabled: bool,
    /// `https://zalo.me/g/...`, while the link is on.
    pub url: Option<String>,
    pub expires: Option<Timestamp>,
}

zalo_redact::redacted_debug!(struct GroupLink { enabled, expires });

/// Someone waiting for an admin's approval.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinRequest {
    pub user: UserId,
    /// Empty when unknown.
    pub name: String,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct JoinRequest { user });

/// Someone blocked from rejoining.
#[derive(Clone, PartialEq, Eq)]
pub struct BlockedMember {
    pub user: UserId,
    pub name: String,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct BlockedMember { user });

/// What the dialogs know about one group besides its roster.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // independent facts about the group
pub struct GroupAdminInfo {
    pub description: String,
    pub settings: GroupSettings,
    /// `None` until loaded.
    pub link: Option<GroupLink>,
    pub pending: Vec<JoinRequest>,
    pub blocked: Vec<BlockedMember>,
    /// The first load answered.
    pub loaded: bool,
    /// The account is no longer in the group (removed, or left on another device).
    pub removed: bool,
    /// The group was disbanded.
    pub disbanded: bool,
    /// A community: members' mentions are limited.
    pub community: bool,
    /// The analyzer's figures, once asked for.
    pub stats: Option<Vec<crate::group_stats::DayStats>>,
}

/// The per-group store of [`crate::State`].
#[derive(Clone, Default)]
pub struct GroupAdmin {
    groups: HashMap<ConvId, GroupAdminInfo>,
    /// Joining by link, until it answers.
    pub(crate) join_preview: Option<LinkPreview>,
    /// The last answer of [`AdminCommand::JoinLink`].
    pub(crate) join_outcome: Option<(String, JoinOutcome)>,
    /// The last failure, for the dialog on screen.
    pub(crate) last_failure: Option<AdminFailure>,
    pub(crate) revision: u64,
}

zalo_redact::redacted_debug!(struct GroupAdmin { revision });

impl GroupAdmin {
    pub fn info(&self, conv: &ConvId) -> Option<&GroupAdminInfo> {
        self.groups.get(conv)
    }

    pub(crate) fn entry(&mut self, conv: &ConvId) -> &mut GroupAdminInfo {
        self.revision += 1;
        self.groups.entry(conv.clone()).or_default()
    }

    pub(crate) fn forget(&mut self, conv: &ConvId) {
        self.revision += 1;
        self.groups.remove(conv);
    }

    /// Changes whenever anything of the store changes (for caches).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// What a link pasted by the user points at, once looked up.
    pub fn join_preview(&self) -> Option<&LinkPreview> {
        self.join_preview.as_ref()
    }

    /// The answer of the last join by link: the link and the outcome.
    pub fn join_outcome(&self) -> Option<&(String, JoinOutcome)> {
        self.join_outcome.as_ref()
    }

    /// The last failure not yet taken ([`Self::take_failure`]).
    pub fn failure(&self) -> Option<&AdminFailure> {
        self.last_failure.as_ref()
    }

    pub fn take_failure(&mut self) -> Option<AdminFailure> {
        self.last_failure.take()
    }
}

/// The group a link leads to.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LinkPreview {
    pub link: String,
    pub name: String,
    pub description: String,
    pub members: u32,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct LinkPreview { members });

/// What joining by link came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinOutcome {
    Joined,
    /// An admin has to approve first.
    Waiting,
    /// The account is blocked from the group.
    Blocked,
}

/// What a failed [`AdminCommand`] was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminWhat {
    Load,
    Rename,
    Description,
    Avatar,
    Role,
    Owner,
    Remove,
    Block,
    Unblock,
    Settings,
    Review,
    Link,
    Join,
    Leave,
    Disband,
}

/// A failed command: shown in the dialog that sent it.
#[derive(Clone, PartialEq, Eq)]
pub struct AdminFailure {
    pub conv: Option<ConvId>,
    pub what: AdminWhat,
    pub reason: String,
}

zalo_redact::redacted_debug!(struct AdminFailure { conv });

/// The group link out of whatever the user pasted: the bare `https://zalo.me/g/<id>` form, with
/// or without the scheme, `www.`, a trailing slash or query. `None` for anything else.
pub fn parse_group_link(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(t);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let id = rest.strip_prefix("zalo.me/g/")?;
    let id = id.split(['?', '#', '/']).next().unwrap_or_default();
    (!id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then(|| format!("https://zalo.me/g/{id}"))
}

/// What the UI asks of the client (wrapped in [`crate::Command::GroupAdmin`]).
#[derive(Clone, PartialEq, Eq)]
pub enum AdminCommand {
    /// Settings, description, link, join requests and blocked people of `conv`.
    Load {
        conv: ConvId,
    },
    Rename {
        conv: ConvId,
        name: String,
    },
    SetDescription {
        conv: ConvId,
        description: String,
    },
    /// A photo (encoded: JPEG, PNG, ...).
    SetAvatar {
        conv: ConvId,
        image: Vec<u8>,
    },
    SetDeputy {
        conv: ConvId,
        user: UserId,
        deputy: bool,
    },
    TransferOwner {
        conv: ConvId,
        user: UserId,
    },
    Remove {
        conv: ConvId,
        users: Vec<UserId>,
    },
    Block {
        conv: ConvId,
        users: Vec<UserId>,
    },
    Unblock {
        conv: ConvId,
        users: Vec<UserId>,
    },
    UpdateSettings {
        conv: ConvId,
        settings: GroupSettings,
    },
    Review {
        conv: ConvId,
        users: Vec<UserId>,
        approve: bool,
    },
    /// Turns the join link on, or makes a new one (the old one stops working).
    EnableLink {
        conv: ConvId,
    },
    DisableLink {
        conv: ConvId,
    },
    /// Looks up what `link` leads to.
    PreviewLink {
        link: String,
    },
    JoinLink {
        link: String,
    },
    /// `silent`: only the owner and deputies are told.
    Leave {
        conv: ConvId,
        silent: bool,
    },
    Disband {
        conv: ConvId,
    },
    /// The owner makes `user` the owner, then leaves; nothing is left if the handover fails.
    HandOverAndLeave {
        conv: ConvId,
        user: UserId,
        silent: bool,
    },
    /// The community analyzer's figures.
    Analyze {
        conv: ConvId,
    },
}

zalo_redact::redacted_debug!(
    enum AdminCommand {
        HandOverAndLeave,
        Load,
        Rename,
        SetDescription,
        SetAvatar,
        SetDeputy,
        TransferOwner,
        Remove,
        Block,
        Unblock,
        UpdateSettings,
        Review,
        EnableLink,
        DisableLink,
        PreviewLink,
        JoinLink,
        Leave,
        Disband,
        Analyze,
    }
);

impl AdminCommand {
    /// The group it concerns; `None` for the join-by-link ones.
    pub fn conv(&self) -> Option<&ConvId> {
        match self {
            Self::Load { conv }
            | Self::Rename { conv, .. }
            | Self::SetDescription { conv, .. }
            | Self::SetAvatar { conv, .. }
            | Self::SetDeputy { conv, .. }
            | Self::TransferOwner { conv, .. }
            | Self::Remove { conv, .. }
            | Self::Block { conv, .. }
            | Self::Unblock { conv, .. }
            | Self::UpdateSettings { conv, .. }
            | Self::Review { conv, .. }
            | Self::EnableLink { conv }
            | Self::DisableLink { conv }
            | Self::Leave { conv, .. }
            | Self::Disband { conv }
            | Self::HandOverAndLeave { conv, .. }
            | Self::Analyze { conv } => Some(conv),
            Self::PreviewLink { .. } | Self::JoinLink { .. } => None,
        }
    }

    /// The failure kind for this command.
    pub fn what(&self) -> AdminWhat {
        match self {
            Self::Load { .. } | Self::Analyze { .. } => AdminWhat::Load,
            Self::Rename { .. } => AdminWhat::Rename,
            Self::SetDescription { .. } => AdminWhat::Description,
            Self::SetAvatar { .. } => AdminWhat::Avatar,
            Self::SetDeputy { .. } => AdminWhat::Role,
            Self::TransferOwner { .. } => AdminWhat::Owner,
            Self::Remove { .. } => AdminWhat::Remove,
            Self::Block { .. } => AdminWhat::Block,
            Self::Unblock { .. } => AdminWhat::Unblock,
            Self::UpdateSettings { .. } => AdminWhat::Settings,
            Self::Review { .. } => AdminWhat::Review,
            Self::EnableLink { .. } | Self::DisableLink { .. } | Self::PreviewLink { .. } => {
                AdminWhat::Link
            }
            Self::JoinLink { .. } => AdminWhat::Join,
            Self::Leave { .. } | Self::HandOverAndLeave { .. } => AdminWhat::Leave,
            Self::Disband { .. } => AdminWhat::Disband,
        }
    }
}

/// What the client reports: answers to [`AdminCommand`]s, and what other admins did
/// (realtime group controls).
#[derive(Clone, PartialEq, Eq)]
pub enum AdminEvent {
    /// Whether the group is a community (`type` 2 of `getmg-v2`).
    Community {
        conv: ConvId,
        community: bool,
    },
    Analyzed {
        conv: ConvId,
        days: Vec<crate::group_stats::DayStats>,
    },
    Loaded {
        conv: ConvId,
        description: String,
        settings: GroupSettings,
        link: Option<GroupLink>,
        pending: Vec<JoinRequest>,
        blocked: Vec<BlockedMember>,
        profiles: Vec<crate::Profile>,
    },
    Renamed {
        conv: ConvId,
        name: String,
    },
    DescriptionChanged {
        conv: ConvId,
        description: String,
    },
    AvatarChanged {
        conv: ConvId,
        url: Option<String>,
    },
    /// `users` are deputies (`deputy`), or members again.
    RoleChanged {
        conv: ConvId,
        users: Vec<UserId>,
        deputy: bool,
    },
    OwnerChanged {
        conv: ConvId,
        owner: UserId,
    },
    MembersJoined {
        conv: ConvId,
        users: Vec<UserId>,
        profiles: Vec<crate::Profile>,
    },
    /// Taken out of the group; `blocked` also bars them from rejoining.
    MembersRemoved {
        conv: ConvId,
        users: Vec<UserId>,
        blocked: bool,
    },
    Unblocked {
        conv: ConvId,
        users: Vec<UserId>,
    },
    SettingsChanged {
        conv: ConvId,
        settings: GroupSettings,
    },
    LinkChanged {
        conv: ConvId,
        link: GroupLink,
    },
    /// New requests (realtime), added to the list.
    JoinRequested {
        conv: ConvId,
        requests: Vec<JoinRequest>,
    },
    /// `users` were approved or rejected; they leave the list.
    RequestsReviewed {
        conv: ConvId,
        users: Vec<UserId>,
        approve: bool,
    },
    /// The account left `conv` (here or on another device).
    Left {
        conv: ConvId,
    },
    /// The owner disbanded `conv`.
    Disbanded {
        conv: ConvId,
    },
    LinkPreviewed(LinkPreview),
    Joined {
        link: String,
        outcome: JoinOutcome,
    },
    Failed(AdminFailure),
}

zalo_redact::redacted_debug!(
    enum AdminEvent {
        Community,
        Analyzed,
        Loaded,
        Renamed,
        DescriptionChanged,
        AvatarChanged,
        RoleChanged,
        OwnerChanged,
        MembersJoined,
        MembersRemoved,
        Unblocked,
        SettingsChanged,
        LinkChanged,
        JoinRequested,
        RequestsReviewed,
        Left,
        Disbanded,
        Joined,
    },
    nested {
        LinkPreviewed,
        Failed
    }
);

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

#[cfg(test)]
mod scenario_tests;
