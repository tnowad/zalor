//! Creating a group (docs/re/group-create.md): `group/create/v2`, then the group photo with
//! `group/upavatar`. The shapes come from the PC bundle (`createGroupV2`, `updateAvatar`); they
//! were not captured on the wire, hence the `unverified-api` feature.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ApiCall;
use super::group::now_ms;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ApiRequest, ClientInfo, Method, Multipart, Part};

/// Longest group name the official client accepts (`group_config.max_group_name_length`).
pub const MAX_NAME_CHARS: usize = 50;
/// Fewest people a group is created with, the account included ("Tạo nhóm từ 3 người trở lên").
pub const MIN_PEOPLE: usize = 3;
/// `memberTypes` entry of a member picked from the friend list.
pub const MEMBER_FROM_FRIENDS: i64 = -1;
/// `memberTypes` entry of a member found by phone number.
pub const MEMBER_FROM_PHONE: i64 = 85;

/// Characters the official client refuses in a group name (`STR_GROUP_NAME_INVALID`).
pub const INVALID_NAME_CHARS: &[char] = &['`', '~', '!', '@', '#', '%', '*', '^', '$'];

/// `GET {group}/api/group/create/v2` (12443): a new group with `members` (not the account).
#[derive(Clone, PartialEq, Eq)]
pub struct CreateGroup {
    /// The client's id for the request (a millisecond time).
    pub client_id: i64,
    pub name: String,
    /// Member uids, without the account's own.
    pub members: Vec<String>,
    /// Where each member was picked ([`MEMBER_FROM_FRIENDS`], ...), parallel to `members`.
    pub member_types: Vec<i64>,
    /// The user typed the name (`nameChanged` 1), rather than it being made from members.
    pub name_changed: bool,
}

zalo_redact::redacted_debug!(struct CreateGroup { client_id, name_changed });

impl CreateGroup {
    /// A group of friends named `name`, or (empty `name`) named after them
    /// ([`default_name`] of `member_names`).
    pub fn new(name: &str, members: Vec<String>, member_names: &[&str]) -> Self {
        let typed = clean_name(name);
        let name_changed = !typed.is_empty();
        let name = if name_changed {
            typed
        } else {
            default_name(member_names)
        };
        Self {
            client_id: now_ms(),
            name,
            member_types: vec![MEMBER_FROM_FRIENDS; members.len()],
            members,
            name_changed,
        }
    }
}

impl ApiCall for CreateGroup {
    const COMMAND_ID: u32 = 12443;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/create/v2";
    const METHOD: Method = Method::Get;
    type Response = CreateGroupResp;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("clientId", self.client_id)
                .with("gname", self.name.as_str())
                .with("gdesc", Value::Null)
                .with("members", self.members.clone())
                .with("memberTypes", self.member_types.clone())
                .with("nameChanged", i64::from(self.name_changed))
                .with("createLink", 1)
                .with("clientLang", info.language.as_str())
                .with("imei", info.imei.as_str()),
        )
    }

    /// Never retried on another host after an error status: the group may exist already.
    fn request(&self, info: &ClientInfo) -> ApiRequest {
        ApiRequest::get(Self::DOMAIN, Self::PATH)
            .params(self.params(info).unwrap_or_default())
            .retry_on_status(false)
    }
}

/// `group/create/v2` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CreateGroupResp {
    /// The new group's id (without the `g` the official client prefixes locally).
    pub group_id: String,
    /// The members that were added (`sucessMembers`, sic).
    #[serde(rename = "sucessMembers")]
    pub success_members: Vec<String>,
    /// An identical group exists; the official client opens it instead.
    pub exist_group: bool,
    /// Error code -> members that could not be added.
    #[serde(rename = "error_data")]
    pub error_data: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct CreateGroupResp { exist_group });

/// `name` without the characters the official client strips, trimmed.
pub fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !INVALID_NAME_CHARS.contains(c))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Whether `name` has characters the official client refuses.
pub fn name_is_valid(name: &str) -> bool {
    !name.contains(INVALID_NAME_CHARS)
}

/// The name of a group created without one: the members' names joined with ", " (cleaned),
/// "New group" when there are none, and past [`MAX_NAME_CHARS`] cut with "....".
pub fn default_name(member_names: &[&str]) -> String {
    let joined = member_names
        .iter()
        .map(|n| n.trim())
        .filter(|n| !n.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let name = clean_name(&joined);
    if name.is_empty() {
        return "New group".to_owned();
    }
    if name.chars().count() > MAX_NAME_CHARS {
        let cut: String = name.chars().take(MAX_NAME_CHARS).collect();
        format!("{cut}....")
    } else {
        name
    }
}

/// `POST {file}/api/group/upavatar` (11195): the photo of group `group_id` as multipart
/// `fileContent`.
#[derive(Clone, PartialEq, Eq)]
pub struct UploadGroupAvatar {
    pub group_id: String,
    /// The account's uid (the `clientId` is `<uid><time>`).
    pub self_uid: String,
    pub width: u32,
    pub height: u32,
    /// JPEG bytes.
    pub jpeg: Vec<u8>,
}

zalo_redact::redacted_debug!(struct UploadGroupAvatar { width, height });

impl UploadGroupAvatar {
    pub fn params(&self, info: &ClientInfo) -> Params {
        Params::new()
            .with("grid", self.group_id.as_str())
            .with("avatarSize", 160)
            .with("clientId", format!("{}{}", self.self_uid, now_ms()))
            .with("originWidth", self.width)
            .with("originHeight", self.height)
            .with("imei", info.imei.as_str())
    }

    /// The request (send it with `ApiClient::call`).
    pub fn request(&self, info: &ClientInfo) -> ApiRequest {
        ApiRequest::post(DomainType::File, "/api/group/upavatar")
            .params(self.params(info))
            .multipart(Multipart::new().part(Part::file(
                "fileContent",
                "avatar.jpg",
                "image/jpeg",
                self.jpeg.clone(),
            )))
            .timeout(Duration::from_mins(1))
    }
}

#[cfg(test)]
mod tests;
