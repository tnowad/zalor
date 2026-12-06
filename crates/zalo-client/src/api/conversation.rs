//! Conversation state: last messages, pins, hidden chats, read marks
//! (§4.3, §4.5).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::models::{ClearUnread, GroupMsg, UserMsg};
use super::types::{JsonString, NumStr};
use super::{ApiCall, NRETRY};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `GET {conversation}/api/preloadconvers/get-last-msgs` (10053): the last
/// message of recent threads, and read marks.
///
/// The web sends `threadIdLocalMsgId` as `"{}"` (nothing known locally),
/// which is what [`GetLastMsgs::default`] does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetLastMsgs {
    /// `(thread id, newest local message id)`, sent in this order.
    pub thread_id_local_msg_id: Vec<(String, String)>,
}

impl ApiCall for GetLastMsgs {
    const COMMAND_ID: u32 = 10053;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/preloadconvers/get-last-msgs";
    const METHOD: Method = Method::Get;
    type Response = LastMsgs;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let map: Params = self
            .thread_id_local_msg_id
            .iter()
            .map(|(t, m)| (t.clone(), m.clone()))
            .collect();
        Some(
            Params::new()
                .with("threadIdLocalMsgId", JsonString(map).to_json())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `get-last-msgs` data. `msgs`/`groupMsgs` were empty in the capture; their
/// items are assumed to have the cmd 521 shape.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LastMsgs {
    pub last_action_id: NumStr,
    pub last_action_id_other: NumStr,
    pub more: i64,
    pub msgs: Vec<UserMsg>,
    pub group_msgs: Vec<GroupMsg>,
    pub page_msgs: Vec<Value>,
    pub clear_unreads: Vec<ClearUnread>,
    pub clear_unreads_react: Vec<ClearUnread>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `GET {conversation}/api/pinconvers/list` (12120).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListPinned;

impl ApiCall for ListPinned {
    const COMMAND_ID: u32 = 12120;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/pinconvers/list";
    const METHOD: Method = Method::Get;
    type Response = PinnedConvs;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

/// `pinconvers/list` data. The id format of `conversations` was not captured
/// (empty); zca-js types it as `string[]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PinnedConvs {
    pub other_tab_convs: Vec<Value>,
    pub conversations: Vec<NumStr>,
    pub version: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `GET {conversation}/api/hiddenconvers/get-all` (10048).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListHidden;

impl ApiCall for ListHidden {
    const COMMAND_ID: u32 = 10048;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/hiddenconvers/get-all";
    const METHOD: Method = Method::Get;
    type Response = HiddenConvs;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

/// `hiddenconvers/get-all` data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiddenConvs {
    pub pin: Option<Value>,
    pub threads: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `POST {chat}/api/subtab/seen` (16214), query `nretry`.
///
/// Seen once in the capture, after a group send, with `sct` 1 and `id` -1;
/// whether it marks the current tab read or only the "other" sub-tab is not
/// clear. Not in the desktop endpoint table. The web sent it to the
/// *second* `chat` host; this uses the active one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtabSeen {
    pub msg_infos: SubtabSeenInfo,
}

impl SubtabSeen {
    /// The captured form: one entry, `sct` 1, `id` -1.
    pub fn new(msg_id: impl Into<String>) -> Self {
        Self {
            msg_infos: SubtabSeenInfo {
                seens: vec![SubtabSeenItem {
                    sct: 1,
                    id: -1,
                    msg_id: msg_id.into(),
                }],
            },
        }
    }
}

/// `msgInfos` of `subtab/seen` (sent as a JSON string).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtabSeenInfo {
    pub seens: Vec<SubtabSeenItem>,
}

/// One `seens` entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtabSeenItem {
    pub sct: i64,
    pub id: i64,
    #[serde(rename = "msgId")]
    pub msg_id: String,
}

impl ApiCall for SubtabSeen {
    const COMMAND_ID: u32 = 16214;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/subtab/seen";
    const METHOD: Method = Method::Post;
    const EXTRA_QUERY: &'static [(&'static str, &'static str)] = &[NRETRY];
    type Response = SeenResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("msgInfos", JsonString(&self.msg_infos).to_json())
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `{status}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeenResult {
    pub status: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
