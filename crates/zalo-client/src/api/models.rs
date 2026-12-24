//! Response types shared by several calls (`docs/re/web-api-catalog.md` §4,
//! §5.2, §9 "Shared response types").
//!
//! Every struct is `#[serde(default)]` and keeps fields it does not name in
//! `extra`, because many arrays came back empty in capture `web-1` and their
//! item shapes are only partly known. Ids accept a string or a number
//! ([`NumStr`]); fields seen as both int and string are [`IntOrStr`].

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::types::{IntOrStr, NumStr};

/// A user profile (`me-v2` `data.profile`, `getfriends` items,
/// `getprofiles/v2` `changed_profiles` values), §4.1.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    pub user_id: NumStr,
    pub username: String,
    pub display_name: String,
    pub zalo_name: String,
    pub avatar: String,
    pub bgavatar: String,
    pub cover: String,
    pub gender: i64,
    /// A string in `me-v2` / `getprofiles/v2`, an int in `getfriends`.
    pub dob: IntOrStr,
    pub sdob: String,
    pub status: String,
    pub phone_number: NumStr,
    pub is_fr: i64,
    pub is_blocked: i64,
    pub last_action_time: IntOrStr,
    pub last_update_time: IntOrStr,
    pub is_active: i64,
    pub key: IntOrStr,
    #[serde(rename = "type")]
    pub kind: i64,
    #[serde(rename = "isActivePC")]
    pub is_active_pc: i64,
    pub is_active_web: i64,
    pub is_valid: i64,
    pub user_key: String,
    pub account_status: i64,
    pub oa_info: Option<OaInfo>,
    #[serde(rename = "user_mode")]
    pub user_mode: i64,
    pub global_id: String,
    pub biz_pkg: Option<BizPkg>,
    pub created_ts: IntOrStr,
    pub is_enterprise_account: i64,
    #[serde(rename = "oa_status")]
    pub oa_status: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct Profile { gender, is_fr, is_blocked, is_active, kind, is_active_pc, is_active_web, is_valid, account_status, user_mode, is_enterprise_account });

impl Profile {
    /// `displayName`, else `zaloName`, else the uid.
    pub fn name(&self) -> &str {
        [&self.display_name, &self.zalo_name]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or(self.user_id.as_str(), String::as_str)
    }
}

/// Official-account info. The middle five fields are `{label, value, icon}`
/// objects; kept as raw values.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OaInfo {
    pub description: Value,
    pub app_url: Value,
    pub hotline: Value,
    pub category: Value,
    pub website: Value,
    pub address: Value,
    pub open_time: Value,
    #[serde(rename = "group_msg")]
    pub group_msg: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct OaInfo { group_msg });

/// `bizPkg`: `{label: null | {bg_color, VI, title_color, EN}, pkgId}`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BizPkg {
    pub label: Option<Value>,
    pub pkg_id: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct BizPkg { pkg_id });

/// `getminiprofiles` values.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MiniProfile {
    pub user_id: NumStr,
    pub avatar: String,
    pub global_id: String,
    #[serde(rename = "type")]
    pub kind: i64,
    pub biz_pkg: Option<BizPkg>,
    pub oa_info: Option<OaInfo>,
    pub zalo_name: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct MiniProfile { kind });

/// `social/group/members` `profiles` values.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MemberProfile {
    pub display_name: String,
    pub zalo_name: String,
    pub avatar: String,
    pub account_status: i64,
    #[serde(rename = "type")]
    pub kind: i64,
    pub last_update_time: IntOrStr,
    pub global_id: String,
    pub id: NumStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct MemberProfile { account_status, kind });

/// `getmg-v2` `gridInfoMap` values, §4.2. Members are not inline
/// (`memberIds` is empty); they come from `memVerList` and
/// [`super::GetGroupMembers`].
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupInfo {
    pub group_id: NumStr,
    pub name: String,
    pub desc: String,
    #[serde(rename = "type")]
    pub kind: i64,
    pub creator_id: NumStr,
    pub version: NumStr,
    pub avt: String,
    pub full_avt: String,
    pub member_ids: Vec<NumStr>,
    pub admin_ids: Vec<NumStr>,
    pub current_mems: Vec<Value>,
    pub update_mems: Vec<Value>,
    /// `"<uid>_<version>"` entries; feed them to [`super::GetGroupMembers`].
    pub mem_ver_list: Vec<String>,
    pub admins: Vec<Value>,
    pub has_more_member: i64,
    pub sub_type: i64,
    pub total_member: i64,
    pub max_member: i64,
    pub setting: Option<GroupSetting>,
    pub created_time: i64,
    pub visibility: i64,
    pub global_id: String,
    pub e2ee: i64,
    pub status: i64,
    pub pending_approve: Option<Value>,
    pub extra_info: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct GroupInfo { kind, has_more_member, sub_type, total_member, max_member, created_time, visibility, e2ee, status });

/// `GroupInfo.setting` (ints per zca-js `GroupSetting`).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupSetting {
    pub block_name: i64,
    pub sign_admin_msg: i64,
    pub add_member_only: i64,
    pub set_topic_only: i64,
    pub enable_msg_history: i64,
    pub lock_create_post: i64,
    pub lock_create_poll: i64,
    pub join_appr: i64,
    pub bann_feature: i64,
    pub dirty_media: i64,
    pub ban_duration: i64,
    pub lock_send_msg: i64,
    pub lock_view_member: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct GroupSetting { block_name, sign_admin_msg, add_member_only, set_topic_only, enable_msg_history, lock_create_post, lock_create_poll, join_appr, bann_feature, dirty_media, ban_duration, lock_send_msg, lock_view_member });

/// A `getmute` entry.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Mute {
    pub id: NumStr,
    pub duration: i64,
    pub start_time: i64,
    pub system_time: i64,
    pub current_time: i64,
    pub mute_mode: i64,
    pub advanced: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct Mute { duration, start_time, system_time, current_time, mute_mode });

/// An `alias/list/v2` item.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Alias {
    pub user_id: NumStr,
    pub alias: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(
    struct Alias {}
);

/// A `clearUnreads` entry: the thread `idTo` was read up to `lastMsgId`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClearUnread {
    pub action_id: NumStr,
    pub id_to: NumStr,
    pub last_msg_id: NumStr,
    pub is_group: i64,
    #[serde(rename = "type")]
    pub kind: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct ClearUnread { is_group, kind });

/// A message, in the websocket cmd 521 `groupMsgs[]` shape (§5.2), which the
/// bundle also uses for `getrecentv2` and `get-last-msgs` items.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupMsg {
    pub action_id: NumStr,
    pub msg_id: NumStr,
    pub cli_msg_id: NumStr,
    /// `webchat` for text; other values for stickers, photos, links, ...
    pub msg_type: String,
    pub uid_from: NumStr,
    pub id_to: NumStr,
    pub d_name: String,
    /// Milliseconds since the epoch, as a string.
    pub ts: NumStr,
    pub status: i64,
    /// A string for text messages, an object otherwise.
    pub content: Value,
    pub notify: NumStr,
    pub ttl: i64,
    pub user_id: NumStr,
    pub uin: NumStr,
    pub top_out: Value,
    pub top_out_time_out: Value,
    pub top_out_impr_time_out: Value,
    pub property_ext: Option<Value>,
    pub params_ext: Option<ParamsExt>,
    pub cmd: i64,
    pub st: i64,
    pub at: i64,
    pub real_msg_id: NumStr,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct GroupMsg { status, ttl, cmd, st, at });

/// A 1-1 message. **Shape not captured** (no cmd 501 in `web-1`); assumed to
/// be the group shape, as in zca-js `TMessage`.
pub type UserMsg = GroupMsg;

impl GroupMsg {
    /// The text of a text message.
    pub fn text(&self) -> Option<&str> {
        self.content.as_str()
    }

    /// A one-line description: the text, or `[msgType] title/href` for
    /// structured content.
    pub fn preview(&self) -> String {
        if let Some(t) = self.text() {
            return t.to_owned();
        }
        let detail = ["title", "description", "href"]
            .iter()
            .find_map(|k| {
                self.content
                    .get(*k)
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();
        let kind = if self.msg_type.is_empty() {
            "message"
        } else {
            &self.msg_type
        };
        if detail.is_empty() {
            format!("[{kind}]")
        } else {
            format!("[{kind}] {detail}")
        }
    }

    /// The chat-list line for this message, in the marker format of the app model's
    /// `MessageBody::preview_text` (`[Image]`, `[Video]`, `[Sticker]`, `[File] name`, call lines
    /// such as `Missed call`), which the desktop chat list turns into icons. Text messages give
    /// their first line. `own`: the account sent it (decides the call direction).
    ///
    /// Types and call actions are the PC client's (`chat.recommended` with
    /// `action` `recommened.calltime` / `misscall` / `calling` / `receivecall` is a call line).
    pub fn list_preview(&self, own: bool) -> String {
        let field = |k: &str| {
            self.content
                .get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let with = |label: &str, detail: Option<&str>| match detail {
            Some(d) => format!("{label} {}", d.lines().next().unwrap_or_default()),
            None => label.to_owned(),
        };
        let first_line = |s: &str| s.lines().next().unwrap_or_default().to_owned();
        match self.msg_type.as_str() {
            "chat.photo" => "[Image]".to_owned(),
            "chat.video.msg" => "[Video]".to_owned(),
            "chat.sticker" => "[Sticker]".to_owned(),
            "share.file" => format!("[File] {}", field("title").unwrap_or("file")),
            "chat.voice" => "[Voice message]".to_owned(),
            "chat.gif" => "[GIF]".to_owned(),
            "chat.doodle" => "[Drawing]".to_owned(),
            "chat.location.new" => "[Location]".to_owned(),
            "group.poll" => with("[Poll]", field("title")),
            "chat.ecard" => with("[Card]", field("title")),
            "chat.todo" => with("[Task]", field("title")),
            "chat.recommended" | "chat.link" | "chat.webcontent" => {
                let action = self.content.get("action").and_then(Value::as_str);
                match (action, own) {
                    (Some("recommened.misscall"), true) => "Outgoing call · no answer".to_owned(),
                    (Some("recommened.misscall"), false) => "Missed call".to_owned(),
                    (
                        Some(
                            "recommened.calltime" | "recommened.calling" | "recommened.receivecall",
                        ),
                        true,
                    ) => "Outgoing call".to_owned(),
                    (
                        Some(
                            "recommened.calltime" | "recommened.calling" | "recommened.receivecall",
                        ),
                        false,
                    ) => "Incoming call".to_owned(),
                    (Some("recommened.user"), _) => with("[Contact]", field("title")),
                    _ => with("[Link]", field("title").or_else(|| field("href"))),
                }
            }
            _ => match self.text() {
                Some(t) => first_line(t),
                None => field("title")
                    .or_else(|| field("description"))
                    .map_or_else(|| "[Message]".to_owned(), first_line),
            },
        }
    }

    /// `ts` in milliseconds.
    pub fn ts_ms(&self) -> Option<u64> {
        self.ts.as_u64()
    }

    /// The unread count the server attached (`paramsExt.countUnread`).
    pub fn count_unread(&self) -> Option<i64> {
        self.params_ext.as_ref().map(|p| p.count_unread)
    }
}

/// `GroupMsg.paramsExt`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ParamsExt {
    pub count_unread: i64,
    pub contain_type: i64,
    pub platform_type: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

zalo_redact::redacted_debug!(struct ParamsExt { count_unread, contain_type, platform_type });
