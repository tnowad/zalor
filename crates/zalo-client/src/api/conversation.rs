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
///
/// # The incremental cursor (not used by default)
///
/// The PC client's preload (`getLastMessagesForPreview`, `_doPreload`) sends a map built by its
/// preload cache (`getLocalMsgIdForPreload`): for every conversation in the cache (at most
/// `max_preload_msg` = 40, oldest by time dropped; `updateLastMsg` sets the entry from every
/// message it receives) one entry `"<id>_0": <msgId>` for a user thread and `"<id>_1": <msgId>`
/// for a group thread, the value being the newest server message id held locally. That request
/// shape is read from the bundle: [`thread_key`] and [`GetLastMsgs::with_local_ids`] build it.
///
/// What is **not** known is what the server answers for such a map: whether `msgs`/`groupMsgs`
/// then hold only messages newer than the given ids (a delta), and whether threads that are
/// absent from the delta are still listed. zalor builds its chat list from the unfiltered answer
/// ([`crate::compose::merge_chats`]), so a delta answer would drop rows; until a live capture of
/// the answer with a non-empty map exists, nothing sends it and the default stays `{}`. To
/// verify: sign in a throwaway session, send the map for two known threads, and compare the
/// answer with the `{}` answer (see `docs/re/cache-system.md`, work item 1).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GetLastMsgs {
    /// `(thread id, newest local message id)`, sent in this order.
    pub thread_id_local_msg_id: Vec<(String, String)>,
}

zalo_redact::redacted_debug!(
    struct GetLastMsgs {}
);

/// The key of a thread in `threadIdLocalMsgId`: `<id>_0` for a user, `<id>_1` for a group
/// (`getLocalMsgIdForPreload`).
pub fn thread_key(id: &str, group: bool) -> String {
    format!("{id}_{}", u8::from(group))
}

impl GetLastMsgs {
    /// The request that tells the server which message each thread already has locally.
    /// `threads` are `(thread id, is group, newest server message id)`. Not used by default; see
    /// the type's documentation for what is unverified. Entries with an empty id are skipped.
    pub fn with_local_ids<'a>(threads: impl IntoIterator<Item = (&'a str, bool, &'a str)>) -> Self {
        Self {
            thread_id_local_msg_id: threads
                .into_iter()
                .filter(|(id, _, msg)| !id.is_empty() && !msg.is_empty())
                .map(|(id, group, msg)| (thread_key(id, group), msg.to_owned()))
                .collect(),
        }
    }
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
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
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

zalo_redact::redacted_debug!(struct LastMsgs { more });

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

/// `pinconvers/list` data: pinned conversations, highest first, in both tabs.
///
/// Ids are prefixed strings, `g<group id>` or `u<uid>` (the PC client's
/// `updatePinnedConversations` adds the `u`). `"m1"` is skipped by the PC client
/// (`PinDataManager._parseData`, main-startup `@594900`); [`PinnedConvs::ids`]
/// does the same. Numbers are accepted too.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PinnedConvs {
    #[serde(deserialize_with = "lenient_ids")]
    pub other_tab_convs: Vec<String>,
    #[serde(deserialize_with = "lenient_ids")]
    pub conversations: Vec<String>,
    pub version: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct PinnedConvs { version });

impl PinnedConvs {
    /// Every pinned conversation as `(is_group, id)`, highest first: `conversations`, then
    /// `otherTabConvs` (the order the PC client feeds them to its pin store), `"m1"` and
    /// duplicates left out.
    pub fn ids(&self) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for raw in self.conversations.iter().chain(&self.other_tab_convs) {
            if raw == "m1" || raw.is_empty() {
                continue;
            }
            let key = if let Some(g) = raw.strip_prefix('g') {
                (true, g.to_owned())
            } else {
                (false, raw.strip_prefix('u').unwrap_or(raw).to_owned())
            };
            if !key.1.is_empty() && !out.contains(&key) {
                out.push(key);
            }
        }
        out
    }
}

/// A list of ids that may come as strings or numbers.
fn lenient_ids<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let ids: Option<Vec<NumStr>> = Deserialize::deserialize(d)?;
    Ok(ids.unwrap_or_default().into_iter().map(|n| n.0).collect())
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

/// `hiddenconvers/get-all` data: the hidden threads and the PIN that unlocks them (not used).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiddenConvs {
    pub pin: Option<Value>,
    pub threads: Vec<HiddenThread>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct HiddenConvs {}
);

/// One `threads` entry: `{thread_id, is_group}` (the PC client's `HiddenChatManager`
/// `replaceFromServer` builds `g<thread_id>` when `is_group` is set).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiddenThread {
    pub thread_id: NumStr,
    pub is_group: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct HiddenThread { is_group });

/// `GET {label}/api/archivedchat/list` (12076): the conversations of the "Other" tab.
///
/// The PC client sends its cached `version` (1 when it has none) and replaces its list only
/// when the answer's `version` differs; zalor keeps no cache and sends 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListArchived {
    pub version: i64,
}

impl ApiCall for ListArchived {
    const COMMAND_ID: u32 = 12076;
    const DOMAIN: DomainType = DomainType::Label;
    const PATH: &'static str = "/api/archivedchat/list";
    const METHOD: Method = Method::Get;
    type Response = ArchivedChats;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("version", self.version)
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `archivedchat/list` data.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchivedChats {
    pub items: Vec<ArchivedItem>,
    pub version: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct ArchivedChats { version });

/// One `items` entry. `type` 1 is a group, whose `id` has no `g` prefix; anything else is a
/// user (the PC client's `ArchivedChatManager`: `1==n.type ? GROUPID_PREFIX+n.id : n.id`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchivedItem {
    pub id: NumStr,
    #[serde(rename = "type")]
    pub kind: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct ArchivedItem { kind });

impl ArchivedItem {
    /// `(is_group, id)`. A group id that still carries a `g` prefix is accepted too.
    pub fn key(&self) -> (bool, String) {
        let id = self.id.as_str();
        if self.kind == 1 {
            (true, id.strip_prefix('g').unwrap_or(id).to_owned())
        } else {
            (false, id.to_owned())
        }
    }
}

/// `GET {conversation}/api/conv/getUnreadMark` (12011): the conversations marked unread by
/// hand ("Mark as unread"). Params are `{}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GetUnreadMarks;

impl ApiCall for GetUnreadMarks {
    const COMMAND_ID: u32 = 12011;
    const DOMAIN: DomainType = DomainType::Conversation;
    const PATH: &'static str = "/api/conv/getUnreadMark";
    const METHOD: Method = Method::Get;
    type Response = UnreadMarksResp;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new())
    }
}

/// `getUnreadMark` data: `{data: json<{convsGroup, convsUser}>, status}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnreadMarksResp {
    pub data: JsonString<UnreadMarks>,
    pub status: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct UnreadMarksResp { status });

/// The marked conversations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UnreadMarks {
    pub convs_group: Vec<UnreadMark>,
    pub convs_user: Vec<UnreadMark>,
}

impl UnreadMarks {
    /// Every mark as `(is_group, id)`.
    pub fn keys(&self) -> impl Iterator<Item = (bool, String)> + '_ {
        let g = self.convs_group.iter().map(|m| (true, m.id.to_string()));
        g.chain(self.convs_user.iter().map(|m| (false, m.id.to_string())))
    }
}

/// One mark: the conversation and the message it was set on (the PC client's
/// `_transformAddParams`: `{id, cliMsgId, fromUid, ts}`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UnreadMark {
    pub id: NumStr,
    pub cli_msg_id: NumStr,
    pub from_uid: NumStr,
    pub ts: NumStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct UnreadMark {}
);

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
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtabSeenItem {
    pub sct: i64,
    pub id: i64,
    #[serde(rename = "msgId")]
    pub msg_id: String,
}

zalo_redact::redacted_debug!(struct SubtabSeenItem { sct, id });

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
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeenResult {
    pub status: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct SeenResult { status });
