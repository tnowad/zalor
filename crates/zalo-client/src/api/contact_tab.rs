//! The contact tab's "seen" marks and the group invitation box (`docs/re/contacts.md` §6).
//!
//! Every call is from the PC bundle's request builders (`readContactTab`,
//! `sendClearUnreadFriendRequest`, `getGroupInvitationList`, `joinGroupByInvitationBox`,
//! `deleteGroupInvitation`); none of the writes was sent live. The three reads
//! ([`LastReadContactTab`], [`ListGroupInvites`]) are safe to try.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::types::{IntOrStr, NumStr};
use super::{AVATAR_SIZE, ApiCall};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `POST {friend}/api/friend/recommendsv2/read-requests` (12232): the requests received that the
/// account has now looked at (`{uids_seen}`, PC `sendClearUnreadFriendRequest`). The PC sends it
/// when the "Friend requests" tab opens, for the entries whose `isSeenFriendReq` is 0.
#[derive(Clone, PartialEq, Eq)]
pub struct ReadRequests {
    pub uids_seen: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct ReadRequests {}
);

impl ApiCall for ReadRequests {
    const COMMAND_ID: u32 = 12232;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/recommendsv2/read-requests";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("uids_seen", self.uids_seen.clone()))
    }
}

/// `POST {friend}/api/friend/read-contact-tab` (12231): the contact tab was opened at `ts`
/// (`{ts}`, PC `readContactTab`). Other devices learn of it through a `contact_tab` control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadContactTab {
    pub ts: i64,
}

impl ApiCall for ReadContactTab {
    const COMMAND_ID: u32 = 12231;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/read-contact-tab";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("ts", self.ts))
    }
}

/// `GET {friend}/api/friend/last-read-contact-tab` (12230): `{ts}` of the last time any device
/// opened the contact tab. No params.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LastReadContactTab;

impl ApiCall for LastReadContactTab {
    const COMMAND_ID: u32 = 12230;
    const DOMAIN: DomainType = DomainType::Friend;
    const PATH: &'static str = "/api/friend/last-read-contact-tab";
    const METHOD: Method = Method::Get;
    type Response = LastRead;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        None
    }
}

/// `last-read-contact-tab` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastRead {
    pub ts: IntOrStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct LastRead {}
);

/// `GET {group}/api/group/inv-box/list` (12170): the group invitations received, a page at a
/// time (PC `getGroupInvitationList`). Params `{mpage, page, invPerPage, mcount, lastGroupId,
/// avatar_size, member_avatar_size}`.
#[derive(Clone, PartialEq, Eq)]
pub struct ListGroupInvites {
    pub page: u32,
    pub per_page: u32,
    /// Members of the group to include (for its avatar).
    pub member_count: u32,
    /// The last group of the previous page (`g<id>`, as the PC keeps it), or `None`.
    pub last_group_id: Option<String>,
}

zalo_redact::redacted_debug!(struct ListGroupInvites { page, per_page, member_count });

impl Default for ListGroupInvites {
    fn default() -> Self {
        Self {
            page: 0,
            per_page: 10,
            member_count: 10,
            last_group_id: None,
        }
    }
}

impl ApiCall for ListGroupInvites {
    const COMMAND_ID: u32 = 12170;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/inv-box/list";
    const METHOD: Method = Method::Get;
    type Response = GroupInvites;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let last = self
            .last_group_id
            .clone()
            .map_or(Value::Null, Value::String);
        Some(
            Params::new()
                .with("mpage", 1)
                .with("page", self.page)
                .with("invPerPage", self.per_page)
                .with("mcount", self.member_count)
                .with("lastGroupId", last)
                .with("avatar_size", AVATAR_SIZE)
                .with("member_avatar_size", AVATAR_SIZE),
        )
    }
}

/// `inv-box/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupInvites {
    pub invitations: Vec<GroupInvite>,
    pub has_more: bool,
    pub total: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct GroupInvites { has_more, total });

/// One invitation: the group, who invited the account, and when it expires.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupInvite {
    pub group_info: InvitedGroup,
    pub inviter_info: InviteUser,
    pub gr_creator_info: Option<InviteUser>,
    /// Milliseconds since the epoch.
    pub expired_ts: IntOrStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct GroupInvite {}
);

/// `groupInfo` of an invitation.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InvitedGroup {
    pub group_id: NumStr,
    pub name: String,
    pub avt: String,
    pub creator_id: NumStr,
    pub total_member: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct InvitedGroup { total_member });

/// A person in an invitation (`id`, `dName`, `zaloName`, `avatar`).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteUser {
    pub id: NumStr,
    pub d_name: String,
    pub zalo_name: String,
    pub avatar: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct InviteUser {}
);

impl InviteUser {
    /// The name to show: the display name, else the Zalo name.
    pub fn name(&self) -> &str {
        if self.d_name.is_empty() {
            &self.zalo_name
        } else {
            &self.d_name
        }
    }
}

/// `GET {group}/api/group/inv-box/join` (12172): accept an invitation (PC
/// `joinGroupByInvitationBox`). Params `{grid, lang}`; `lang` is the session's language.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinFromInvites {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct JoinFromInvites {}
);

impl ApiCall for JoinFromInvites {
    const COMMAND_ID: u32 = 12172;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/inv-box/join";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("lang", info.language.as_str()),
        )
    }
}

/// `GET {group}/api/group/inv-box/mdel-inv` (12171): decline invitations (PC
/// `deleteGroupInvitation`). Params `{invitations: "<json [{grid}]>", block}`; `block` 1 also
/// blocks invitations from those groups.
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteGroupInvites {
    pub grids: Vec<String>,
    pub block: bool,
}

zalo_redact::redacted_debug!(struct DeleteGroupInvites { block });

impl ApiCall for DeleteGroupInvites {
    const COMMAND_ID: u32 = 12171;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/inv-box/mdel-inv";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let items: Vec<Value> = self
            .grids
            .iter()
            .map(|g| serde_json::json!({ "grid": g }))
            .collect();
        Some(
            Params::new()
                .with("invitations", Value::Array(items).to_string())
                .with("block", i64::from(self.block)),
        )
    }
}
