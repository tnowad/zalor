//! Group administration: deputies, owner, removing and blocking members, group settings, the
//! join link, join requests, leaving and disbanding (`docs/re/group-admin.md`).
//!
//! Domains, paths and command ids are from `endpoints_table.rs`. Key names and **key order**
//! were read from the Zalo PC bundle (`ZaloApi` group section; reimplemented, nothing copied)
//! and cross-checked against zca-js@7d514b9c1b761521d5763a391858efe64b291430
//! (`addGroupDeputy.ts`, `changeGroupOwner.ts`, `updateGroupSettings.ts`, `enableGroupLink.ts`,
//! `getGroupLinkDetail.ts`, `joinGroupLink.ts`, `leaveGroup.ts`, `disperseGroup.ts`,
//! `getPendingGroupMembers.ts`, `reviewPendingMemberRequest.ts`, `getGroupBlockedMember.ts`;
//! MIT, Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, `JustKemForFun`).
//!
//! Nothing here was sent by zalor yet: the shapes are what PC builds (**B** in the document).
//! The four read-only calls ([`GetGroupLink`], [`ListPendingMembers`], [`ListBlockedMembers`]
//! and the existing `getmg-v2`) are meant for the live read-only check. Every change call is
//! unverified, and none may be tried on a real group without the user's say-so.
//!
//! Answers are lenient: `#[serde(default)]`, unknown keys kept in `extra`. Calls that answer
//! `""` use [`Value`].

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ApiCall;
use super::IntOrStr;
use super::models::GroupInfo;
use super::types::NumStr;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `error_code` of "only the owner or a deputy can do this" (PC `STR_APPROVE_MEMBER_ERR_166`).
pub const ERR_NOT_ALLOWED: i64 = 166;
/// `error_code` of "blocked by an admin from this group" (PC `STR_GROUP_INVITE_ERR_175`).
pub const ERR_BLOCKED: i64 = 175;
/// `error_code` of "the request went to the admins for approval" (PC
/// `STR_GROUP_INVITATION_JOIN_ERR_240`).
pub const ERR_NEEDS_APPROVAL: i64 = 240;

// ---- the join link ------------------------------------------------------------------------------

/// The join link of a group: answer of `link/detail` and `link/new` (zca-js
/// `GetGroupLinkDetailResponse`). `link` is absent while the link is off.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkDetail {
    pub link: Option<String>,
    pub expiration_date: NumStr,
    /// 1 = on.
    pub enabled: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct LinkDetail { enabled });

/// `GET {group}/api/group/link/detail` (11821): `{grid, imei}`. Read-only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GetGroupLink {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct GetGroupLink {}
);

impl ApiCall for GetGroupLink {
    const COMMAND_ID: u32 = 11821;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/link/detail";
    const METHOD: Method = Method::Get;
    type Response = LinkDetail;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {group}/api/group/link/new` (11822): `{grid, imei}`. Turns the link on, or makes a new
/// one (PC `renewGroupLink`): the old link stops working.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct NewGroupLink {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct NewGroupLink {}
);

impl ApiCall for NewGroupLink {
    const COMMAND_ID: u32 = 11822;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/link/new";
    const METHOD: Method = Method::Get;
    type Response = LinkDetail;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {group}/api/group/link/disable` (11823): `{grid}`. Answers `""`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DisableGroupLink {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct DisableGroupLink {}
);

impl ApiCall for DisableGroupLink {
    const COMMAND_ID: u32 = 11823;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/link/disable";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("grid", self.grid.as_str()))
    }
}

/// `GET {group}/api/group/link/ginfo` (11824): what a link points at, before joining.
/// `{link, avatar_size, member_avatar_size, mpage}`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GetLinkGroupInfo {
    pub link: String,
}

zalo_redact::redacted_debug!(
    struct GetLinkGroupInfo {}
);

impl ApiCall for GetLinkGroupInfo {
    const COMMAND_ID: u32 = 11824;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/link/ginfo";
    const METHOD: Method = Method::Get;
    /// The same shape as a `getmg-v2` entry (zca-js `GetGroupLinkInfoResponse`).
    type Response = GroupInfo;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("link", self.link.as_str())
                .with("avatar_size", 120)
                .with("member_avatar_size", 120)
                .with("mpage", 1),
        )
    }
}

/// `GET {group}/api/group/link/join` (11825): `{link, clientLang}`. Answers `""`; error 240
/// means the request waits for an admin ([`ERR_NEEDS_APPROVAL`]), 166 and 175 that the account
/// is blocked.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct JoinGroupLink {
    pub link: String,
}

zalo_redact::redacted_debug!(
    struct JoinGroupLink {}
);

impl ApiCall for JoinGroupLink {
    const COMMAND_ID: u32 = 11825;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/link/join";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("link", self.link.as_str())
                .with("clientLang", info.language.as_str()),
        )
    }
}

// ---- join requests --------------------------------------------------------------------------------

/// One person waiting to be approved (`pending-mems/list` `users[]`).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingUser {
    pub uid: NumStr,
    /// Display name.
    pub dpn: String,
    pub avatar: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct PendingUser {}
);

/// `pending-mems/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingList {
    pub time: i64,
    pub users: Vec<PendingUser>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PendingList { time });

/// `GET {group}/api/group/pending-mems/list` (10064): `{grid, imei}`. Read-only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ListPendingMembers {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct ListPendingMembers {}
);

impl ApiCall for ListPendingMembers {
    const COMMAND_ID: u32 = 10064;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/pending-mems/list";
    const METHOD: Method = Method::Get;
    type Response = PendingList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `GET {group}/api/group/pending-mems/review` (10065): `{grid, members, isApprove}`
/// (`isApprove` 1 approve, 0 reject). Answers `{<uid>: status}` (0 done, 170 not pending, 178
/// already a member, 166 not allowed).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ReviewPendingMembers {
    pub grid: String,
    pub members: Vec<String>,
    pub approve: bool,
}

zalo_redact::redacted_debug!(struct ReviewPendingMembers { approve });

impl ApiCall for ReviewPendingMembers {
    const COMMAND_ID: u32 = 10065;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/pending-mems/review";
    const METHOD: Method = Method::Get;
    type Response = Map<String, Value>;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("members", self.members.clone())
                .with("isApprove", i64::from(self.approve)),
        )
    }
}

// ---- roles, removing, blocking ---------------------------------------------------------------------

/// `GET {group}/api/group/admins/add` (11814) or `.../remove` (11815): `{grid, members, imei}`.
/// Makes the members deputies, or takes it away. Answers `""`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AddDeputies {
    pub grid: String,
    pub members: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct AddDeputies {}
);

impl ApiCall for AddDeputies {
    const COMMAND_ID: u32 = 11814;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/admins/add";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(members_params(&self.grid, &self.members, info))
    }
}

/// See [`AddDeputies`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RemoveDeputies {
    pub grid: String,
    pub members: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct RemoveDeputies {}
);

impl ApiCall for RemoveDeputies {
    const COMMAND_ID: u32 = 11815;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/admins/remove";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(members_params(&self.grid, &self.members, info))
    }
}

fn members_params(grid: &str, members: &[String], info: &ClientInfo) -> Params {
    Params::new()
        .with("grid", grid)
        .with("members", members.to_vec())
        .with("imei", info.imei.as_str())
}

/// `GET {group}/api/group/change-owner` (10063): `{grid, newAdminId, imei, language}`. The
/// account becomes a normal member. Answers `{time}`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ChangeGroupOwner {
    pub grid: String,
    pub new_owner: String,
}

zalo_redact::redacted_debug!(
    struct ChangeGroupOwner {}
);

impl ApiCall for ChangeGroupOwner {
    const COMMAND_ID: u32 = 10063;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/change-owner";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("newAdminId", self.new_owner.as_str())
                .with("imei", info.imei.as_str())
                .with("language", info.language.as_str()),
        )
    }
}

/// `POST {group}/api/group/kickout` (11187): `{grid, members, imei}`. Answers
/// `{errorMembers}`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct KickMembers {
    pub grid: String,
    pub members: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct KickMembers {}
);

/// `kickout` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KickResult {
    pub error_members: Vec<NumStr>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct KickResult {}
);

impl ApiCall for KickMembers {
    const COMMAND_ID: u32 = 11187;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/kickout";
    const METHOD: Method = Method::Post;
    type Response = KickResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(members_params(&self.grid, &self.members, info))
    }
}

/// `GET {group}/api/group/blockedmems/add` (11812): `{grid, members}` (no imei). A blocked
/// person cannot rejoin until an admin unblocks them. Answers `""`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct BlockMembers {
    pub grid: String,
    pub members: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct BlockMembers {}
);

impl ApiCall for BlockMembers {
    const COMMAND_ID: u32 = 11812;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/blockedmems/add";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("members", self.members.clone()),
        )
    }
}

/// `GET {group}/api/group/blockedmems/remove` (11813): `{grid, members}`. **I**: the keys are
/// those of `add` (PC `unblockMember` takes `(grid, members)` too; its body was not read).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct UnblockMembers {
    pub grid: String,
    pub members: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct UnblockMembers {}
);

impl ApiCall for UnblockMembers {
    const COMMAND_ID: u32 = 11813;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/blockedmems/remove";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("members", self.members.clone()),
        )
    }
}

/// One blocked person (`blockedmems/list` `blocked_members[]`).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockedUser {
    pub id: NumStr,
    #[serde(rename = "dName")]
    pub d_name: String,
    #[serde(rename = "zaloName")]
    pub zalo_name: String,
    pub avatar: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct BlockedUser {}
);

/// `blockedmems/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockedList {
    pub blocked_members: Vec<BlockedUser>,
    pub has_more: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct BlockedList { has_more });

/// `GET {group}/api/group/blockedmems/list` (11811): `{grid, page, count, imei}`. Read-only.
#[derive(Clone, PartialEq, Eq)]
pub struct ListBlockedMembers {
    pub grid: String,
    pub page: u32,
    pub count: u32,
}

zalo_redact::redacted_debug!(struct ListBlockedMembers { page, count });

impl ListBlockedMembers {
    /// The first page of 50, as PC asks.
    pub fn first(grid: impl Into<String>) -> Self {
        Self {
            grid: grid.into(),
            page: 1,
            count: 50,
        }
    }
}

impl ApiCall for ListBlockedMembers {
    const COMMAND_ID: u32 = 11811;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/blockedmems/list";
    const METHOD: Method = Method::Get;
    type Response = BlockedList;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("page", self.page)
                .with("count", self.count)
                .with("imei", info.imei.as_str()),
        )
    }
}

// ---- settings ---------------------------------------------------------------------------------------

/// What `group/setting/update` carries: every switch, always (the server replaces the set, so a
/// change sends the others as they are). `true` is 1.
#[allow(clippy::struct_excessive_bools)] // the official toggles, one each
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettingsWire {
    /// Members cannot change the name and avatar.
    pub block_name: bool,
    /// Admin messages are highlighted.
    pub sign_admin_msg: bool,
    /// Members cannot pin messages.
    pub set_topic_only: bool,
    /// New members read the recent messages.
    pub enable_msg_history: bool,
    /// New members need approval.
    pub join_appr: bool,
    /// Members cannot create notes and reminders.
    pub lock_create_post: bool,
    /// Members cannot create polls.
    pub lock_create_poll: bool,
    /// Members cannot send messages.
    pub lock_send_msg: bool,
    /// Members cannot see the full member list.
    pub lock_view_member: bool,
}

impl SettingsWire {
    /// The switches of a `getmg-v2` entry's `setting`.
    pub fn from_setting(s: &super::GroupSetting) -> Self {
        Self {
            block_name: s.block_name == 1,
            sign_admin_msg: s.sign_admin_msg == 1,
            set_topic_only: s.set_topic_only == 1,
            enable_msg_history: s.enable_msg_history == 1,
            join_appr: s.join_appr == 1,
            lock_create_post: s.lock_create_post == 1,
            lock_create_poll: s.lock_create_poll == 1,
            lock_send_msg: s.lock_send_msg == 1,
            lock_view_member: s.lock_view_member == 1,
        }
    }
}

/// `GET {group}/api/group/setting/update` (11816). Params in zca-js order: the nine switches,
/// `bannFeature` 0, `dirtyMedia` 0, `banDuration` 0, `blocked_members` `[]`, `grid`, `imei`.
/// (PC passes its settings object through and appends `grid`, `imei`: **I** for the order of
/// the first twelve keys.) Answers `""`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct UpdateGroupSettings {
    pub grid: String,
    pub settings: SettingsWire,
}

zalo_redact::redacted_debug!(
    struct UpdateGroupSettings {}
);

impl ApiCall for UpdateGroupSettings {
    const COMMAND_ID: u32 = 11816;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/setting/update";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let s = &self.settings;
        Some(
            Params::new()
                .with("blockName", i64::from(s.block_name))
                .with("signAdminMsg", i64::from(s.sign_admin_msg))
                .with("setTopicOnly", i64::from(s.set_topic_only))
                .with("enableMsgHistory", i64::from(s.enable_msg_history))
                .with("joinAppr", i64::from(s.join_appr))
                .with("lockCreatePost", i64::from(s.lock_create_post))
                .with("lockCreatePoll", i64::from(s.lock_create_poll))
                .with("lockSendMsg", i64::from(s.lock_send_msg))
                .with("lockViewMember", i64::from(s.lock_view_member))
                .with("bannFeature", 0)
                .with("dirtyMedia", 0)
                .with("banDuration", 0)
                .with("blocked_members", Vec::<String>::new())
                .with("grid", self.grid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

// ---- name, description, leaving, disbanding ----------------------------------------------------------

/// `POST {group}/api/group/updateinfo` (11188): `{grid, gname, imei}` renames (PC
/// `updateGroupName`, zca-js `changeGroupName`). With a description: `{grid, gname, gdesc,
/// imei}`; PC has no description editor, `gdesc` is the key `group/create/v2` uses (**I**).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct UpdateGroupInfo {
    pub grid: String,
    pub name: String,
    /// `Some` sends `gdesc` (**I**).
    pub description: Option<String>,
}

zalo_redact::redacted_debug!(
    struct UpdateGroupInfo {}
);

impl ApiCall for UpdateGroupInfo {
    const COMMAND_ID: u32 = 11188;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/updateinfo";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let mut p = Params::new()
            .with("grid", self.grid.as_str())
            .with("gname", self.name.as_str());
        if let Some(d) = &self.description {
            p = p.with("gdesc", d.as_str());
        }
        Some(p.with("imei", info.imei.as_str()))
    }
}

/// `POST {group}/api/group/leave` (11189): `{grids: [grid], imei, silent, language}`.
/// `silent` 1 tells only the owner and deputies (PC `leaveGroup(id, silent)`). Answers
/// `{memberError}`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LeaveGroup {
    pub grid: String,
    pub silent: bool,
}

zalo_redact::redacted_debug!(struct LeaveGroup { silent });

impl ApiCall for LeaveGroup {
    const COMMAND_ID: u32 = 11189;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/leave";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grids", vec![self.grid.clone()])
                .with("imei", info.imei.as_str())
                .with("silent", i64::from(self.silent))
                .with("language", info.language.as_str()),
        )
    }
}

/// `POST {group}/api/group/disperse` (11832): `{imei, grid}` (PC key order). Owner only. All
/// members are removed and the group ends. Answers `""`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DisperseGroup {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct DisperseGroup {}
);

impl ApiCall for DisperseGroup {
    const COMMAND_ID: u32 = 11832;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/disperse";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("imei", info.imei.as_str())
                .with("grid", self.grid.as_str()),
        )
    }
}

#[cfg(test)]
mod tests;

/// `GET {group}/api/group/analyse` (12407, PC `getGroupAnalyze`): `{grid}`. The answer is a
/// JSON string `{data: [day, ...]}`. Read-only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AnalyzeGroup {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct AnalyzeGroup {}
);

impl ApiCall for AnalyzeGroup {
    const COMMAND_ID: u32 = 12407;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/analyse";
    const METHOD: Method = Method::Get;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("grid", self.grid.as_str()))
    }
}

/// One entry of [`AnalyzeGroup`]'s `data[]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AnalyzeDay {
    pub time: IntOrStr,
    pub txtmsg: IntOrStr,
    pub totalmsg: IntOrStr,
    pub photomsg: IntOrStr,
    pub stickermsg: IntOrStr,
    pub filemsg: IntOrStr,
    pub useractive: IntOrStr,
    pub usernew: IntOrStr,
    pub userleft: IntOrStr,
}

/// The days in [`AnalyzeGroup`]'s answer, whether it comes as the JSON string or an object.
/// `None` when it is neither.
pub fn analyze_days(answer: &Value) -> Option<Vec<AnalyzeDay>> {
    let parsed;
    let answer = match answer {
        Value::String(s) => {
            parsed = serde_json::from_str::<Value>(s).ok()?;
            &parsed
        }
        other => other,
    };
    serde_json::from_value(answer.get("data")?.clone()).ok()
}
