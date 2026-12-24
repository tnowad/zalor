//! Groups: list, info, members, history, send, typing and delivery receipts
//! (§4.2, §4.4, §4.5).

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::models::{GroupInfo, GroupMsg, MemberProfile};
use super::types::{JsonString, NumStr};
use super::{ApiCall, NRETRY};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `globalMsgId` for "from the newest message": the decimal string of 2^63,
/// as the web sends on the first `getrecentv2` page.
pub const NEWEST_MSG_ID: &str = "9223372036854775808";

/// Milliseconds since the epoch (the web's `clientId`).
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `GET {group}/api/group/getlg/v4` (12027): ids and versions of every group.
/// No `params` at all; the response is still session-encrypted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetGroupList;

impl ApiCall for GetGroupList {
    const COMMAND_ID: u32 = 12027;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/getlg/v4";
    const METHOD: Method = Method::Get;
    type Response = GroupList;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        None
    }
}

/// `getlg/v4` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupList {
    pub version: NumStr,
    /// Group id -> group version.
    pub grid_ver_map: BTreeMap<String, NumStr>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct GroupList {}
);

/// `POST {group}/api/group/getmg-v2` (12028): group info for
/// `{groupId: knownVersion}` (version 0 = fetch).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GetGroupInfo {
    /// `(group id, known version)`, sent in this order.
    pub grid_ver_map: Vec<(String, u64)>,
}

zalo_redact::redacted_debug!(
    struct GetGroupInfo {}
);

impl GetGroupInfo {
    /// Full info for every id (all versions 0, as the web does at boot).
    pub fn all<S: AsRef<str>>(group_ids: impl IntoIterator<Item = S>) -> Self {
        Self {
            grid_ver_map: group_ids
                .into_iter()
                .map(|g| (g.as_ref().to_owned(), 0))
                .collect(),
        }
    }
}

impl ApiCall for GetGroupInfo {
    const COMMAND_ID: u32 = 12028;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/getmg-v2";
    const METHOD: Method = Method::Post;
    type Response = GroupInfoResp;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let map: Params = self
            .grid_ver_map
            .iter()
            .map(|(g, v)| (g.clone(), *v))
            .collect();
        Some(Params::new().with("gridVerMap", JsonString(map).to_json()))
    }
}

/// `getmg-v2` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupInfoResp {
    pub removeds_group: Vec<Value>,
    pub unchangeds_group: Vec<Value>,
    pub grid_info_map: BTreeMap<String, GroupInfo>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct GroupInfoResp {}
);

/// `POST {profile}/api/social/group/members` (12030): member profiles from a
/// group's `memVerList` (`"<uid>_<version>"`). No `imei`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GetGroupMembers {
    pub friend_pversion_map: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct GetGroupMembers {}
);

impl ApiCall for GetGroupMembers {
    const COMMAND_ID: u32 = 12030;
    const DOMAIN: DomainType = DomainType::Profile;
    const PATH: &'static str = "/api/social/group/members";
    const METHOD: Method = Method::Post;
    type Response = GroupMembersResp;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("friend_pversion_map", self.friend_pversion_map.clone()))
    }
}

/// `social/group/members` data (snake-case keys on the wire).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupMembersResp {
    /// Keyed by uid.
    pub profiles: BTreeMap<String, MemberProfile>,
    pub unchangeds_profile: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct GroupMembersResp {}
);

/// `GET {group_cloud_message}/api/cm/getrecentv2` (12506), query `nretry`:
/// a page of group history.
#[derive(Clone, PartialEq, Eq)]
pub struct GetGroupRecent {
    pub group_id: String,
    /// [`NEWEST_MSG_ID`] for the newest page.
    pub global_msg_id: String,
    /// 50 on the web.
    pub count: u32,
    pub msg_ids: Vec<String>,
    /// 1 on the web.
    pub src: i64,
}

zalo_redact::redacted_debug!(struct GetGroupRecent { count, src });

impl GetGroupRecent {
    /// The newest `count` messages (the captured first page).
    pub fn newest(group_id: impl Into<String>, count: u32) -> Self {
        Self {
            group_id: group_id.into(),
            global_msg_id: NEWEST_MSG_ID.into(),
            count,
            msg_ids: Vec::new(),
            src: 1,
        }
    }

    /// The page before `msg_id` (a previous page's `minMsgId`).
    /// **Unverified**: scroll-back was not captured; this assumes the same
    /// call with a real `globalMsgId`.
    pub fn before(group_id: impl Into<String>, msg_id: impl Into<String>, count: u32) -> Self {
        Self {
            global_msg_id: msg_id.into(),
            ..Self::newest(group_id, count)
        }
    }
}

impl ApiCall for GetGroupRecent {
    const COMMAND_ID: u32 = 12506;
    const DOMAIN: DomainType = DomainType::GroupCloud;
    const PATH: &'static str = "/api/cm/getrecentv2";
    const METHOD: Method = Method::Get;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    /// `data` is a JSON string.
    type Response = JsonString<GroupRecent>;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("groupId", self.group_id.as_str())
                .with("globalMsgId", self.global_msg_id.as_str())
                .with("count", self.count)
                .with("msgIds", self.msg_ids.clone())
                .with("imei", info.imei.as_str())
                .with("src", self.src),
        )
    }
}

/// `getrecentv2` data (inside the JSON string).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupRecent {
    pub error: i64,
    pub last_msg_id: NumStr,
    pub min_msg_id: NumStr,
    pub max_msg_id: NumStr,
    pub msg_jump_id: NumStr,
    pub has_more: i64,
    pub is_old: i64,
    pub is_filtered: i64,
    pub root_msg_id: Option<Value>,
    pub is_root_del: i64,
    /// Empty in the capture; the cmd 521 item shape is assumed.
    pub group_msgs: Vec<GroupMsg>,
    pub ts_join_group: Option<Value>,
    pub is_filtered_by_phase: i64,
    pub is_filtered_by_time_join: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct GroupRecent { error, has_more, is_old, is_filtered, is_root_del, is_filtered_by_phase, is_filtered_by_time_join });

/// `POST {group}/api/group/sendmsg` (11163), query `nretry`: send a text to
/// a group. Answers `{msgId}`; the message then comes back as a websocket
/// cmd 521 echo with `cliMsgId == client_id`.
#[derive(Clone, PartialEq, Eq)]
pub struct SendGroupText {
    pub message: String,
    /// Milliseconds since the epoch.
    pub client_id: i64,
    pub ttl: i64,
    pub visibility: i64,
    pub grid: String,
}

zalo_redact::redacted_debug!(struct SendGroupText { client_id, ttl, visibility });

impl SendGroupText {
    /// `message` to group `grid`, with `clientId` = now.
    pub fn new(grid: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            client_id: now_ms(),
            ttl: 0,
            visibility: 0,
            grid: grid.into(),
        }
    }
}

impl ApiCall for SendGroupText {
    const COMMAND_ID: u32 = 11163;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/sendmsg";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SendResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("message", self.message.as_str())
                .with("clientId", self.client_id)
                .with("imei", info.imei.as_str())
                .with("ttl", self.ttl)
                .with("visibility", self.visibility)
                .with("grid", self.grid.as_str()),
        )
    }
}

/// `{msgId}`, the answer to a send.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SendResult {
    pub msg_id: NumStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct SendResult {}
);

/// `POST {group}/api/group/typing` (11196). No decodable response was
/// captured, so the response is kept raw.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GroupTyping {
    pub grid: String,
}

zalo_redact::redacted_debug!(
    struct GroupTyping {}
);

impl ApiCall for GroupTyping {
    const COMMAND_ID: u32 = 11196;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/typing";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `POST {group}/api/group/deliveredv2` (12119): delivery receipt. The web
/// sends it about 250 ms after a cmd 521 message arrives (own echoes
/// included). Answers `""`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupDelivered {
    pub msg_infos: DeliveredInfo,
}

/// `msgInfos` of `deliveredv2` (sent as a JSON string, keys in this order).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveredInfo {
    pub seen: i64,
    pub data: Vec<DeliveredItem>,
    pub grid: String,
}

zalo_redact::redacted_debug!(struct DeliveredInfo { seen });

/// One delivered message.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveredItem {
    /// `cliMsgId`.
    pub cmi: String,
    /// `msgId`.
    pub gmi: String,
    /// `uidFrom` (`"0"` for an own message).
    pub si: String,
    /// `idTo` (the group).
    pub di: String,
    /// `msgType` (`webchat`).
    pub mt: String,
    pub st: i64,
    pub at: i64,
    pub cmd: i64,
    pub ts: String,
}

zalo_redact::redacted_debug!(struct DeliveredItem { st, at, cmd });

impl DeliveredItem {
    /// The receipt for a received group message (cmd 521 item).
    pub fn for_message(m: &GroupMsg) -> Self {
        Self {
            cmi: m.cli_msg_id.to_string(),
            gmi: m.msg_id.to_string(),
            si: m.uid_from.to_string(),
            di: m.id_to.to_string(),
            mt: m.msg_type.clone(),
            st: m.st,
            at: m.at,
            cmd: m.cmd,
            ts: m.ts.to_string(),
        }
    }
}

impl GroupDelivered {
    /// Not-seen receipts for `messages` in group `grid`.
    pub fn delivered(grid: impl Into<String>, messages: &[GroupMsg]) -> Self {
        Self {
            msg_infos: DeliveredInfo {
                seen: 0,
                data: messages.iter().map(DeliveredItem::for_message).collect(),
                grid: grid.into(),
            },
        }
    }
}

impl ApiCall for GroupDelivered {
    const COMMAND_ID: u32 = 12119;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/deliveredv2";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("msgInfos", JsonString(&self.msg_infos).to_json())
                .with("imei", info.imei.as_str()),
        )
    }
}
