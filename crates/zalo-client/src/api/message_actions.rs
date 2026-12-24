//! Message actions beyond send: forward, delete for the account only, and group invites
//! (`docs/re/message-actions.md`).
//!
//! **Not captured.** Paths, command ids, key orders and the constants come from the official PC
//! bundle (`forwardMultiMessage`, `transformForwardMessage`, `deleteOneOneMessageV2`,
//! `deleteGroupMessageV2`, `inviteMemberV2`); the shape of each forwarded `msgInfo` is inferred
//! from the bundle's own rebuild of a forward (the E2EE path), so it is marked inferred there.
//! Behind the `unverified-api` feature like the rest of [`super::unverified`].
//!
//! | Call | Request |
//! |---|---|
//! | [`ForwardUsers`] | `POST {file}/api/message/mforward` (12440) |
//! | [`ForwardGroups`] | `POST {file}/api/group/mforward` (12442) |
//! | [`DeleteUserMessage`] | `POST {chat}/api/message/delete` (11779) |
//! | [`DeleteGroupMessage`] | `POST {group}/api/group/deletemsg` (11834) |
//! | [`InviteMembers`] | `POST {group}/api/group/invite/v2` (12444) |

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::ApiCall;
use super::group::now_ms;
use super::models::GroupMsg;
use crate::codec::Params;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};

/// The `msgType` of a forward (the bundle's `MSGTYPE_FORWARD_*`; verified in the bundle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardKind {
    File,
    Photo,
    Voice,
    Gif,
    Video,
    Contact,
    Location,
    Text,
    Sticker,
    Link,
}

impl ForwardKind {
    /// The number sent as `msgType`.
    pub fn code(self) -> i64 {
        match self {
            Self::File => 1,
            Self::Photo => 2,
            Self::Voice => 3,
            Self::Gif => 4,
            Self::Video => 5,
            Self::Contact => 6,
            Self::Location => 7,
            Self::Text => 8,
            Self::Sticker => 9,
            Self::Link => 10,
        }
    }
}

/// What a forward carries: its type and the `msgInfo` object.
#[derive(Clone, PartialEq)]
pub struct ForwardItem {
    pub kind: ForwardKind,
    pub info: Value,
}

zalo_redact::redacted_debug!(
    struct ForwardItem {}
);

impl ForwardItem {
    /// The same forward without a photo's or video's caption (their `msgInfo.title`), as if
    /// the file had been sent bare. Other kinds are unchanged.
    #[must_use]
    pub fn without_caption(mut self) -> Self {
        if matches!(self.kind, ForwardKind::Photo | ForwardKind::Video)
            && let Some(title) = self.info.get_mut("title")
        {
            *title = Value::from("");
        }
        self
    }
}

fn text_of(content: &Value, key: &str) -> String {
    content
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `content.params`: a JSON string on the wire, an object in some paths.
fn params_of(content: &Value) -> Value {
    match content.get("params") {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        Some(v @ Value::Object(_)) => v.clone(),
        _ => Value::Null,
    }
}

/// The forward of message `m` (as the server described it), or `None` for kinds that cannot be
/// forwarded (calls, polls, notices, recalled messages, cards).
#[expect(clippy::too_many_lines, reason = "one arm per message type")]
pub fn forward_item(m: &GroupMsg) -> Option<ForwardItem> {
    let c = &m.content;
    let p = params_of(c);
    let pick = |key: &str| p.get(key).cloned().unwrap_or(Value::Null);
    Some(match m.msg_type.as_str() {
        "webchat" => ForwardItem {
            kind: ForwardKind::Text,
            info: json!({"message": c.as_str()?}),
        },
        "chat.photo" => ForwardItem {
            kind: ForwardKind::Photo,
            info: json!({
                "title": text_of(c, "title"),
                "oriUrl": text_of(c, "href"),
                "thumbUrl": text_of(c, "thumb"),
                "hdUrl": p.get("hd").cloned().unwrap_or_else(|| json!(text_of(c, "href"))),
                "width": pick("width"),
                "height": pick("height"),
                "rawThumbUrl": pick("rawThumbUrl"),
            }),
        },
        "chat.sticker" => ForwardItem {
            kind: ForwardKind::Sticker,
            info: json!({
                "emoId": c.get("id").cloned().unwrap_or(Value::Null),
                "catId": c.get("catId").cloned().unwrap_or(Value::Null),
                "type": c.get("type").cloned().unwrap_or(Value::Null),
            }),
        },
        "share.file" => ForwardItem {
            kind: ForwardKind::File,
            info: json!({
                "url": text_of(c, "href"),
                "thumbUrl": text_of(c, "thumb"),
                "fileName": text_of(c, "title"),
                "extension": pick("fileExt"),
                "checksum": pick("checksum"),
                "size": pick("fileSize"),
                "fType": p.get("fType").cloned().unwrap_or_else(|| json!(1)),
            }),
        },
        "chat.voice" => ForwardItem {
            kind: ForwardKind::Voice,
            info: json!({"voiceUrl": text_of(c, "href"), "m4aUrl": pick("m4a")}),
        },
        "chat.video.msg" => ForwardItem {
            kind: ForwardKind::Video,
            info: json!({
                "videoUrl": text_of(c, "href"),
                "thumbUrl": text_of(c, "thumb"),
                "title": text_of(c, "title"),
                "duration": pick("duration"),
                "width": pick("video_width"),
                "height": pick("video_height"),
                "fileSize": pick("fileSize"),
            }),
        },
        "chat.gif" => ForwardItem {
            kind: ForwardKind::Gif,
            info: json!({
                "msg": text_of(c, "title"),
                "href": text_of(c, "href"),
                "thumbUrl": text_of(c, "thumb"),
                "hdUrl": text_of(c, "href"),
                "width": pick("width"),
                "height": pick("height"),
            }),
        },
        "chat.location.new" => ForwardItem {
            kind: ForwardKind::Location,
            info: json!({
                "title": text_of(c, "title"),
                "desc": text_of(c, "desc"),
                "lat": pick("latitude"),
                "lon": pick("longitude"),
            }),
        },
        "chat.recommended" | "chat.link" => {
            if text_of(c, "action") == "recommened.user" {
                ForwardItem {
                    kind: ForwardKind::Contact,
                    info: json!({
                        "title": text_of(c, "title"),
                        "thumb": text_of(c, "thumb"),
                        "href": text_of(c, "href"),
                        "contactUid": text_of(c, "description"),
                        "phone": pick("phone"),
                        "qrCodeUrl": pick("qrCodeUrl"),
                    }),
                }
            } else {
                ForwardItem {
                    kind: ForwardKind::Link,
                    info: json!({
                        "link": text_of(c, "href"),
                        "linkTitle": text_of(c, "title"),
                        "linkThumb": text_of(c, "thumb"),
                        "linkDesc": text_of(c, "description"),
                        "message": text_of(c, "href"),
                        "extData": c.get("params").cloned().unwrap_or(Value::Null),
                    }),
                }
            }
        }
        _ => return None,
    })
}

/// One recipient of a multi-forward: the web client's `clientId` (a millisecond time, distinct
/// per recipient), the conversation id and `ttl` 0 (inferred: zca-js sends 0).
#[derive(Clone, PartialEq, Eq)]
pub struct ForwardTarget {
    pub client_id: i64,
    pub id: String,
}

zalo_redact::redacted_debug!(struct ForwardTarget { client_id });

impl ForwardTarget {
    /// Recipients `ids`, with client ids counted up from `base` so each is unique.
    pub fn many(ids: &[String], base: i64) -> Vec<Self> {
        ids.iter()
            .zip(base..)
            .map(|(id, client_id)| Self {
                client_id,
                id: id.clone(),
            })
            .collect()
    }

    fn json(&self, key: &str) -> Value {
        json!({"clientId": self.client_id.to_string(), key: self.id, "ttl": 0})
    }
}

fn forward_params(
    first: (&str, Value),
    imei: Option<&str>,
    item: &ForwardItem,
    total: usize,
) -> Params {
    let mut p = Params::new().with(first.0, first.1);
    if let Some(imei) = imei {
        p = p.with("imei", imei);
    }
    p.with("ttl", 0)
        .with("msgType", item.kind.code().to_string())
        .with("totalIds", total)
        .with("msgInfo", item.info.to_string())
}

/// `POST {file}/api/message/mforward` (12440): `item` to several 1-1 conversations.
#[derive(Clone, Debug, PartialEq)]
pub struct ForwardUsers {
    pub item: ForwardItem,
    pub targets: Vec<ForwardTarget>,
}

impl ApiCall for ForwardUsers {
    const COMMAND_ID: u32 = 12440;
    const DOMAIN: DomainType = DomainType::File;
    const PATH: &'static str = "/api/message/mforward";
    const METHOD: Method = Method::Post;
    type Response = ActionResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        let ids: Vec<Value> = self.targets.iter().map(|t| t.json("toUid")).collect();
        Some(forward_params(
            ("toIds", Value::Array(ids)),
            Some(info.imei.as_str()),
            &self.item,
            self.targets.len(),
        ))
    }
}

/// `POST {file}/api/group/mforward` (12442): `item` to several groups.
#[derive(Clone, Debug, PartialEq)]
pub struct ForwardGroups {
    pub item: ForwardItem,
    pub targets: Vec<ForwardTarget>,
}

impl ApiCall for ForwardGroups {
    const COMMAND_ID: u32 = 12442;
    const DOMAIN: DomainType = DomainType::File;
    const PATH: &'static str = "/api/group/mforward";
    const METHOD: Method = Method::Post;
    type Response = ActionResult;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        let ids: Vec<Value> = self.targets.iter().map(|t| t.json("grid")).collect();
        Some(forward_params(
            ("grids", Value::Array(ids)),
            None,
            &self.item,
            self.targets.len(),
        ))
    }
}

/// A message to delete: `msgs[]` of the delete calls (`cliMsgId`, `globalMsgId`, `ownerId`,
/// `destId`; inferred from zca-js, the bundle builds them elsewhere).
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteTarget {
    pub cli_msg_id: String,
    pub global_msg_id: String,
    /// The sender's uid.
    pub owner_id: String,
    /// The conversation's id.
    pub dest_id: String,
}

zalo_redact::redacted_debug!(
    struct DeleteTarget {}
);

impl DeleteTarget {
    fn json(&self) -> Value {
        json!({
            "cliMsgId": self.cli_msg_id,
            "globalMsgId": self.global_msg_id,
            "ownerId": self.owner_id,
            "destId": self.dest_id,
        })
    }
}

/// `POST {chat}/api/message/delete` (11779): delete 1-1 messages. `only_me` (`onlyMe` 1) removes
/// them for the account only; 0 removes them for everyone, which Zalo refuses for old messages
/// and which is a different action from a recall.
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteUserMessage {
    pub toid: String,
    pub client_id: i64,
    pub msgs: Vec<DeleteTarget>,
    pub only_me: bool,
}

zalo_redact::redacted_debug!(struct DeleteUserMessage { client_id, only_me });

impl DeleteUserMessage {
    pub fn new(toid: &str, msgs: Vec<DeleteTarget>, only_me: bool) -> Self {
        Self {
            toid: toid.to_owned(),
            client_id: now_ms(),
            msgs,
            only_me,
        }
    }
}

impl ApiCall for DeleteUserMessage {
    const COMMAND_ID: u32 = 11779;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/delete";
    const METHOD: Method = Method::Post;
    type Response = ActionResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("toid", self.toid.as_str())
                .with("cliMsgId", self.client_id.to_string())
                .with(
                    "msgs",
                    Value::Array(self.msgs.iter().map(DeleteTarget::json).collect()),
                )
                .with("onlyMe", i64::from(self.only_me))
                .with("imei", info.imei.as_str()),
        )
    }
}

/// `POST {group}/api/group/deletemsg` (11834): delete group messages (see
/// [`DeleteUserMessage`]); no `imei`.
#[derive(Clone, PartialEq, Eq)]
pub struct DeleteGroupMessage {
    pub grid: String,
    pub client_id: i64,
    pub msgs: Vec<DeleteTarget>,
    pub only_me: bool,
}

zalo_redact::redacted_debug!(struct DeleteGroupMessage { client_id, only_me });

impl DeleteGroupMessage {
    pub fn new(grid: &str, msgs: Vec<DeleteTarget>, only_me: bool) -> Self {
        Self {
            grid: grid.to_owned(),
            client_id: now_ms(),
            msgs,
            only_me,
        }
    }
}

impl ApiCall for DeleteGroupMessage {
    const COMMAND_ID: u32 = 11834;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/deletemsg";
    const METHOD: Method = Method::Post;
    type Response = ActionResult;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("cliMsgId", self.client_id.to_string())
                .with(
                    "msgs",
                    Value::Array(self.msgs.iter().map(DeleteTarget::json).collect()),
                )
                .with("onlyMe", i64::from(self.only_me)),
        )
    }
}

/// `memberTypes` entry of a member picked from the friend list.
pub const MEMBER_FROM_FRIENDS: i64 = -1;
/// `memberTypes` entry of a member found by phone number.
pub const MEMBER_FROM_PHONE: i64 = 85;

/// `POST {group}/api/group/invite/v2` (12444): add `members` to group `grid`.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteMembers {
    pub grid: String,
    pub members: Vec<String>,
    /// The members found by phone number (`memberTypes` 85); the rest count as friends.
    pub by_phone: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct InviteMembers {}
);

impl ApiCall for InviteMembers {
    const COMMAND_ID: u32 = 12444;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/invite/v2";
    const METHOD: Method = Method::Post;
    type Response = InviteResult;

    fn params(&self, info: &ClientInfo) -> Option<Params> {
        Some(
            Params::new()
                .with("grid", self.grid.as_str())
                .with("members", self.members.clone())
                .with(
                    "memberTypes",
                    self.members
                        .iter()
                        .map(|m| {
                            if self.by_phone.contains(m) {
                                MEMBER_FROM_PHONE
                            } else {
                                MEMBER_FROM_FRIENDS
                            }
                        })
                        .collect::<Vec<_>>(),
                )
                .with("imei", info.imei.as_str())
                .with("clientLang", info.language.as_str()),
        )
    }
}

/// The answer of a forward or delete: nothing the app needs beyond success.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActionResult {
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct ActionResult {}
);

/// The answer of [`InviteMembers`]: members the server refused, by error code (the shape of
/// `group/create/v2`'s `error_data`, inferred).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InviteResult {
    #[serde(rename = "error_data")]
    pub error_data: Map<String, Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct InviteResult {}
);

impl InviteResult {
    /// How many members the server refused.
    pub fn refused(&self) -> usize {
        self.error_data
            .values()
            .filter_map(Value::as_array)
            .map(Vec::len)
            .sum()
    }
}

/// One entry of `msgs[]` of a multi recall (PC `MultiRecall.recall`): a fresh client id, the
/// target's `cliMsgId` and its server id. Read in the bundle (`PC@3320300`), not sent live.
#[derive(Clone, PartialEq, Eq)]
pub struct RecallTarget {
    pub cli_msg_id: i64,
    pub cli_msg_id_undo: String,
    pub global_msg_id: String,
}

zalo_redact::redacted_debug!(struct RecallTarget { cli_msg_id });

impl RecallTarget {
    fn json(&self) -> Value {
        json!({
            "cliMsgId": self.cli_msg_id,
            "cliMsgIdUndo": self.cli_msg_id_undo,
            "globalMsgId": self.global_msg_id,
        })
    }
}

/// `POST {chat}/api/message/multi_undo` (12115): recall several 1-1 messages at once. Params
/// (PC `undoMultiMessage`): `{toid, msgs}`.
#[derive(Clone, PartialEq, Eq)]
pub struct MultiUndoUser {
    pub toid: String,
    pub msgs: Vec<RecallTarget>,
}

zalo_redact::redacted_debug!(
    struct MultiUndoUser {}
);

impl ApiCall for MultiUndoUser {
    const COMMAND_ID: u32 = 12115;
    const DOMAIN: DomainType = DomainType::Chat;
    const PATH: &'static str = "/api/message/multi_undo";
    const METHOD: Method = Method::Post;
    type Response = ActionResult;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("toid", self.toid.as_str()).with(
            "msgs",
            Value::Array(self.msgs.iter().map(RecallTarget::json).collect()),
        ))
    }
}

/// `POST {group}/api/group/multi_undomsg` (12116): recall several group messages at once.
/// Params (PC `undoMultiMessage`): `{grid, msgs}`.
#[derive(Clone, PartialEq, Eq)]
pub struct MultiUndoGroup {
    pub grid: String,
    pub msgs: Vec<RecallTarget>,
}

zalo_redact::redacted_debug!(
    struct MultiUndoGroup {}
);

impl ApiCall for MultiUndoGroup {
    const COMMAND_ID: u32 = 12116;
    const DOMAIN: DomainType = DomainType::Group;
    const PATH: &'static str = "/api/group/multi_undomsg";
    const METHOD: Method = Method::Post;
    type Response = ActionResult;

    fn params(&self, _: &ClientInfo) -> Option<Params> {
        Some(Params::new().with("grid", self.grid.as_str()).with(
            "msgs",
            Value::Array(self.msgs.iter().map(RecallTarget::json).collect()),
        ))
    }
}

#[cfg(test)]
mod tests;
