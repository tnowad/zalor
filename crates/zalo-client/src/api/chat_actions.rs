//! Chat-list actions: pin, mark as unread, archive ("Other" tab), hide, delete a conversation
//! for me, and the conversation labels ("Phân loại"). See `docs/re/chat-list-actions.md`, which
//! marks every fact verified (seen in the PC bundle's code) or inferred.
//!
//! Paths, command ids and domains come from `endpoints_table.rs`; request keys, key order and
//! encodings from the official Zalo PC bundle. None of these writes was captured on the wire,
//! so they sit behind the `unverified-api` feature with the other bundle-derived calls. The one
//! new read, [`GetLabels`], is safe to try live.
//!
//! Conversation ids in the request bodies are Zalo's: a bare uid for a person, a bare group id
//! where a field takes `{id, type}`, and `g<group id>` / `u<uid>` where a field takes prefixed
//! ids (pins).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::ApiCall;
use super::types::{IntOrStr, JsonString};
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// `actionType` of `pinconvers/updatev2`: pin (the pin manager's `u`).
pub const PIN: i64 = 1;
/// `actionType` of `pinconvers/updatev2`: unpin (`h`).
pub const UNPIN: i64 = 2;
/// `actionType` of `archivedchat/update`: move to the "Other" tab.
pub const ARCHIVE_ADD: i64 = 0;
/// `actionType` of `archivedchat/update`: move back to the focused tab.
pub const ARCHIVE_REMOVE: i64 = 1;

/// A prefixed conversation id: `g<group id>` or `u<uid>`.
pub fn prefixed(is_group: bool, id: &str) -> String {
    format!("{}{id}", if is_group { 'g' } else { 'u' })
}

/// `POST {conversation}/api/pinconvers/updatev2` (12122): pin or unpin conversations.
///
/// PC sends `{actionType, conversations, tab}`; `tab` is `undefined` (so absent) in the pin
/// manager's calls. `actionType` 1 pins, 2 unpins. The server rejects with `error_code` 160
/// when the client's list is out of date (PC then re-reads `pinconvers/list`).
#[derive(Clone, PartialEq, Eq)]
pub struct UpdatePinned {
    pub action_type: i64,
    /// `g<id>` / `u<uid>`.
    pub conversations: Vec<String>,
}

zalo_redact::redacted_debug!(struct UpdatePinned { action_type });

impl UpdatePinned {
    pub fn pin(conversations: Vec<String>) -> Self {
        Self {
            action_type: PIN,
            conversations,
        }
    }

    pub fn unpin(conversations: Vec<String>) -> Self {
        Self {
            action_type: UNPIN,
            conversations,
        }
    }
}

impl ApiCall for UpdatePinned {
    const COMMAND_ID: u32 = 12122;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/pinconvers/updatev2";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("actionType", self.action_type)
                .with("conversations", self.conversations.clone()),
        )
    }
}

/// One conversation marked unread: `{id, cliMsgId, fromUid, ts}` of its last message
/// (`_transformAddParams`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreadMarkRef {
    pub id: String,
    pub cli_msg_id: String,
    pub from_uid: String,
    pub ts: String,
}

zalo_redact::redacted_debug!(
    struct UnreadMarkRef {}
);

/// `POST {conversation}/api/conv/addUnreadMark` (12013): "Mark as unread".
///
/// The body is `{"param": "<json>"}`, a JSON string of `{convsGroup, convsUser, imei}` whose
/// entries are [`UnreadMarkRef`]s (group ids without the `g`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AddUnreadMark {
    pub groups: Vec<UnreadMarkRef>,
    pub users: Vec<UnreadMarkRef>,
}

impl ApiCall for AddUnreadMark {
    const COMMAND_ID: u32 = 12013;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/conv/addUnreadMark";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let inner = json!({
            "convsGroup": self.groups,
            "convsUser": self.users,
            "imei": info.imei,
        });
        Some(Params::new().with("param", inner.to_string()))
    }
}

/// `{id, ts}` of a removed mark.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedMark {
    pub id: String,
    pub ts: i64,
}

zalo_redact::redacted_debug!(struct RemovedMark { ts });

/// `POST {conversation}/api/conv/removeUnreadMark` (12014): "Mark as read".
///
/// `{"param": "<json>"}` of `{convsGroup:[id], convsUser:[id], convsGroupData:[{id,ts}],
/// convsUserData:[{id,ts}]}`; no `imei`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoveUnreadMark {
    pub groups: Vec<RemovedMark>,
    pub users: Vec<RemovedMark>,
}

impl ApiCall for RemoveUnreadMark {
    const COMMAND_ID: u32 = 12014;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/conv/removeUnreadMark";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let ids = |v: &[RemovedMark]| v.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        let inner = json!({
            "convsGroup": ids(&self.groups),
            "convsUser": ids(&self.users),
            "convsGroupData": self.groups,
            "convsUserData": self.users,
        });
        Some(Params::new().with("param", inner.to_string()))
    }
}

/// `{id, type}` of an archive request; `type` 1 is a group, 0 a user.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveRef {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: i64,
}

zalo_redact::redacted_debug!(struct ArchiveRef { kind });

impl ArchiveRef {
    pub fn new(is_group: bool, id: &str) -> Self {
        Self {
            id: id.to_owned(),
            kind: i64::from(is_group),
        }
    }
}

/// `POST {label}/api/archivedchat/update` (12077): move conversations to the "Other" tab
/// (`actionType` 0) or back (1). `version` is the last `archivedchat/list` version; the answer
/// carries the new one (and `needSync` when the list should be read again).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateArchived {
    pub ids: Vec<ArchiveRef>,
    pub version: i64,
    pub action_type: i64,
}

impl ApiCall for UpdateArchived {
    const COMMAND_ID: u32 = 12077;
    const DOMAIN: DomainType = DomainType::Label;
    const PATH: &'static str = "/api/archivedchat/update";
    const METHOD: Method = Method::Post;
    type Response = ArchiveUpdated;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("ids", serde_json::to_value(&self.ids).unwrap_or_default())
                .with("version", self.version)
                .with("actionType", self.action_type)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `archivedchat/update` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArchiveUpdated {
    pub version: i64,
    pub need_sync: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct ArchiveUpdated { version, need_sync });

/// `POST {conversation}/api/hiddenconvers/add-remove` (10049): hide or unhide conversations.
///
/// `{del_threads, add_threads, imei}`, each thread list a JSON *string* of `[{thread_id,
/// is_group}]`. Hidden chats are behind a PIN that `hiddenconvers/update-pin` sets (the md5 of
/// the digits); `hiddenconvers/get-all` says whether one is set.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct UpdateHidden {
    /// `(is_group, id)`.
    pub add: Vec<(bool, String)>,
    pub del: Vec<(bool, String)>,
}

zalo_redact::redacted_debug!(
    struct UpdateHidden {}
);

fn threads(list: &[(bool, String)]) -> String {
    let items: Vec<Value> = list
        .iter()
        .map(|(g, id)| json!({"thread_id": id, "is_group": i64::from(*g)}))
        .collect();
    Value::Array(items).to_string()
}

impl ApiCall for UpdateHidden {
    const COMMAND_ID: u32 = 10049;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/hiddenconvers/add-remove";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("del_threads", threads(&self.del))
                .with("add_threads", threads(&self.add))
                .with("imei", info.imei.as_str()),
        )
    }
}

/// The last message of a conversation, which a delete names (`conver`): PC's `_initObjDel`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteMarker {
    pub owner_id: String,
    pub cli_msg_id: String,
    pub global_msg_id: String,
}

zalo_redact::redacted_debug!(
    struct DeleteMarker {}
);

/// `POST {chat}/api/message/deleteconver` (11778): "Delete conversation" with a person, for
/// this account only (`onlyMe` 1), up to and including the last message `conver`. `cli_msg_id`
/// is a fresh request id.
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteUserConversation {
    pub to_id: String,
    pub cli_msg_id: String,
    pub conver: DeleteMarker,
}

zalo_redact::redacted_debug!(
    struct DeleteUserConversation {}
);

impl ApiCall for DeleteUserConversation {
    const COMMAND_ID: u32 = 11778;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/deleteconver";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("toid", self.to_id.as_str())
                .with("cliMsgId", self.cli_msg_id.as_str())
                .with(
                    "conver",
                    serde_json::to_value(&self.conver).unwrap_or_default(),
                )
                .with("onlyMe", 1)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `POST {group}/api/group/deleteconver` (11835): the group form of
/// [`DeleteUserConversation`] (`grid` instead of `toid`).
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteGroupConversation {
    pub grid: String,
    pub cli_msg_id: String,
    pub conver: DeleteMarker,
}

zalo_redact::redacted_debug!(
    struct DeleteGroupConversation {}
);

impl ApiCall for DeleteGroupConversation {
    const COMMAND_ID: u32 = 11835;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/deleteconver";
    const METHOD: Method = Method::Post;
    type Response = Value;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("cliMsgId", self.cli_msg_id.as_str())
                .with(
                    "conver",
                    serde_json::to_value(&self.conver).unwrap_or_default(),
                )
                .with("onlyMe", 1)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// One conversation label ("Phân loại"), an item of `labelData`.
///
/// `conversations` holds the labelled conversations as the PC client ids them: a bare uid, or
/// `g<group id>`. `color` is a CSS hex string; `text_key` names a built-in label (for example
/// `STR_LABEL_TODO`) whose text the client translates; `emoji` and `offset` (sort position) are
/// carried through untouched.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LabelItem {
    pub id: i64,
    pub text: String,
    pub text_key: String,
    pub conversations: Vec<String>,
    pub color: String,
    pub offset: i64,
    pub emoji: String,
    pub create_time: IntOrStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct LabelItem { id, offset });

/// `GET {label}/api/convlabel/get` (12161): the labels and what they are put on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetLabels;

impl ApiCall for GetLabels {
    const COMMAND_ID: u32 = 12161;
    const DOMAIN: DomainType = DomainType::Label;
    const PATH: &'static str = "/api/convlabel/get";
    const METHOD: Method = Method::Get;
    type Response = Labels;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("imei", info.imei.as_str()))
    }
}

/// `convlabel/get` and `convlabel/update` data: `{labelData: json<[LabelItem]>, version,
/// lastUpdateTime}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Labels {
    pub label_data: JsonString<Vec<LabelItem>>,
    pub version: i64,
    pub last_update_time: IntOrStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct Labels { version });

/// `POST {label}/api/convlabel/update` (12160): replaces **the whole label list** (PC's
/// "legacy" label flow, which every create, rename, recolour, delete and assignment goes
/// through): `{labelData: json<[LabelItem]>, version, imei}`. The answer is [`Labels`] with the
/// new `version`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateLabels {
    pub labels: Vec<LabelItem>,
    pub version: i64,
}

impl ApiCall for UpdateLabels {
    const COMMAND_ID: u32 = 12160;
    const DOMAIN: DomainType = DomainType::Label;
    const PATH: &'static str = "/api/convlabel/update";
    const METHOD: Method = Method::Post;
    type Response = Labels;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("labelData", JsonString(&self.labels).to_json())
                .with("version", self.version)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// What a `pinned_convers` control (`act` `update`) says: `data {pinIds: ["g<id>"|"u<uid>"],
/// action, ts}`; `action` 1 is a pin, anything else an unpin.
#[derive(Clone, PartialEq, Eq)]
pub struct PinChange {
    /// `(is_group, id)`.
    pub convs: Vec<(bool, String)>,
    pub pinned: bool,
}

zalo_redact::redacted_debug!(struct PinChange { pinned });

/// Reads the `data` of a `pinned_convers` / `update` control.
pub fn pin_change(data: &Value) -> Option<PinChange> {
    let ids = data.get("pinIds")?.as_array()?;
    let convs: Vec<(bool, String)> = ids
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|raw| match raw.strip_prefix('g') {
            Some(g) if !g.is_empty() => Some((true, g.to_owned())),
            _ => raw
                .strip_prefix('u')
                .filter(|u| !u.is_empty())
                .map(|u| (false, u.to_owned())),
        })
        .collect();
    let action = data.get("action").and_then(|a| {
        a.as_i64()
            .or_else(|| a.as_str().and_then(|s| s.parse().ok()))
    });
    (!convs.is_empty()).then_some(PinChange {
        convs,
        pinned: action == Some(1),
    })
}

/// What a `hidden_chat` `add_remove` control says: `data {add_items, del_items}`, each a list of
/// `{thread_id, is_group}` (inferred from `applyRemoteChanges`).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct HiddenChange {
    pub hide: Vec<(bool, String)>,
    pub unhide: Vec<(bool, String)>,
}

zalo_redact::redacted_debug!(
    struct HiddenChange {}
);

/// Reads the `data` of a `hidden_chat` / `add_remove` control. The lists may be arrays or JSON
/// strings of arrays.
pub fn hidden_change(data: &Value) -> HiddenChange {
    let list = |key: &str| -> Vec<(bool, String)> {
        let v = match data.get(key) {
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let id = match t.get("thread_id")? {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => return None,
                };
                let group = t
                    .get("is_group")
                    .and_then(|g| g.as_i64().or_else(|| g.as_bool().map(i64::from)))
                    .unwrap_or(0);
                Some((group != 0, id))
            })
            .collect()
    };
    HiddenChange {
        hide: list("add_items"),
        unhide: list("del_items"),
    }
}
