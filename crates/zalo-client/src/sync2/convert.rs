//! Synced messages in the [`GroupMsg`] shape that history and realtime messages already use, so
//! the apps show them with their existing code.

use serde_json::Value;

use super::run::{SyncedConversation, SyncedMessage};
use super::store::StoredConversation;
use crate::api::GroupMsg;
use crate::compose::{ChatRow, Names, empty_row};

/// The web's `msgType` string for the phone's numeric type. The numbers come from ctdozlite's
/// mapping (unverified against a capture); the strings are the ones the web uses for the same
/// content. Unknown numbers become `sync.<n>`.
pub fn msg_type_name(msg_type: i32) -> String {
    match msg_type {
        0 | 1 => "webchat",
        2 => "chat.doodle",
        3 | 4 | 31 => "chat.photo",
        6 => "chat.voice",
        10 => "chat.sticker",
        12 => "chat.recommended",
        18 => "chat.location.new",
        19 => "chat.video.msg",
        // Official Account templates (docs/re/oa-templates.md).
        15 => "chat.list.action",
        20 => "chat.system",
        21 => "chat.link",
        24 => "chat.webcontent",
        53 => "chat.webcontent.v2",
        22 => "share.file",
        23 => "chat.gif",
        25 => "chat.live",
        26 => "group.poll",
        33 => "chat.delete",
        36 => "chat.undo",
        n => return format!("sync.{n}"),
    }
    .to_owned()
}

/// The phone's `msgType` for a recalled ("undo") message.
pub const RECALLED_MSG_TYPE: i32 = 36;

/// The text a recalled message shows instead of its content.
pub const RECALLED_TEXT: &str = "This message was recalled";

/// The message a recall row points at, when it names one other than itself: `globalMsgId` /
/// `cliMsgId` in a JSON `content`, the shape of a realtime recall (`content.deleteMsg`).
fn recall_target(m: &SyncedMessage) -> Option<(Option<String>, Option<String>)> {
    let v: Value = serde_json::from_str(&m.content).ok()?;
    let id = |k: &str| match v.get(k)? {
        Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
        Value::Number(n) if n.as_u64().is_some_and(|n| n != 0) => Some(n.to_string()),
        _ => None,
    };
    let (gid, cli) = (id("globalMsgId"), id("cliMsgId"));
    let own = gid.as_deref() == Some(m.msg_id.as_str())
        || (gid.is_none() && cli.as_deref() == Some(m.cli_msg_id.as_str()));
    (!own && (gid.is_some() || cli.is_some())).then_some((gid, cli))
}

/// Marks `m` recalled: type 36, and its text and attachments dropped.
pub(super) fn mark_recalled(m: &mut SyncedMessage) {
    m.msg_type = RECALLED_MSG_TYPE;
    m.content.clear();
    m.meta = None;
}

/// Applies the recall (type 36) rows of a conversation's messages.
///
/// In the phone's data a recalled message comes back as a type-36 row with the recalled
/// message's own ids (live run: an empty `content`, and `params.original_type`/`is_deleted` in
/// its attachment), so the row is the target: its text and attachments are dropped. A row that
/// names another message (`globalMsgId`/`cliMsgId`, as realtime recalls do) marks that message
/// recalled and is removed; it is kept, as a recalled placeholder, while its target is not in
/// `msgs`.
pub fn apply_recalls(msgs: &mut Vec<SyncedMessage>) {
    let mut applied = vec![false; msgs.len()];
    for i in 0..msgs.len() {
        if msgs[i].msg_type != RECALLED_MSG_TYPE {
            continue;
        }
        let Some((gid, cli)) = recall_target(&msgs[i]) else {
            mark_recalled(&mut msgs[i]);
            continue;
        };
        let target = msgs.iter().position(|t| match &gid {
            Some(g) => t.msg_id == *g,
            None => cli.as_deref() == Some(t.cli_msg_id.as_str()),
        });
        match target {
            Some(t) if t != i => {
                mark_recalled(&mut msgs[t]);
                applied[i] = true;
            }
            _ => mark_recalled(&mut msgs[i]),
        }
    }
    let mut it = applied.into_iter();
    msgs.retain(|_| !it.next().unwrap_or(false));
}

/// Whether the account sent `m`. With a resolved sender this is a comparison; without one, a 1-1
/// message whose sender is not the peer must be ours (the partition is the peer's global id).
pub fn is_own(conv: &SyncedConversation, m: &SyncedMessage, self_uid: &str) -> bool {
    match &m.uid_from {
        Some(uid) => uid == self_uid || uid == "0",
        None => !conv.group && !m.sender_gid.is_empty() && m.sender_gid != conv.global_id,
    }
}

/// `content` for the [`GroupMsg`]: the text for text messages; for others the JSON object the
/// phone sent, or one built from the first attachment, or the raw string.
fn content(m: &SyncedMessage, text: bool) -> Value {
    if text {
        return Value::String(m.content.clone());
    }
    if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(&m.content) {
        return v;
    }
    // An Official Account template is all of its parts (header, rows).
    if m.msg_type == 15
        && let Some(parts @ Value::Array(_)) = m.meta.as_ref().and_then(|meta| meta.get("attachs"))
    {
        return parts.clone();
    }
    if let Some(a) = m
        .meta
        .as_ref()
        .and_then(|meta| meta.get("attachs"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        // The attachment as the web sends it (`title`, `href`, `thumb`, `params`, `action`,
        // sticker `id`/`catId`, ...), plus the phone's one-line rendering of the message as
        // `label` ("[Photo] caption", or the text of a system line).
        let mut v = a.clone();
        if let Value::Object(o) = &mut v {
            if !m.content.is_empty() {
                o.insert("label".to_owned(), Value::String(m.content.clone()));
            }
            return v;
        }
    }
    Value::String(m.content.clone())
}

/// `m` as a [`GroupMsg`] of `conv` (for 1-1 conversations too; the realtime path does the same).
///
/// A recalled message (type 36, see [`apply_recalls`]) keeps `msgType` `chat.undo` but its
/// `content` is [`RECALLED_TEXT`], so its preview is that notice, and it carries
/// `"recalled": true`.
///
/// - `msgId`: the global id, or `c<cliMsgId>` when the phone has none.
/// - `uidFrom`: the resolved sender; `self_uid` for own messages; for an unresolved sender the
///   peer (1-1) or the global id (group).
/// - `idTo`: the group, or the other side of the 1-1 chat.
pub fn to_group_msg(conv: &SyncedConversation, m: &SyncedMessage, self_uid: &str) -> GroupMsg {
    let own = is_own(conv, m, self_uid);
    let thread = conv
        .thread_id
        .clone()
        .unwrap_or_else(|| conv.global_id.clone());
    let uid_from = if own {
        self_uid.to_owned()
    } else if let Some(uid) = &m.uid_from {
        uid.clone()
    } else if conv.group {
        m.sender_gid.clone()
    } else {
        thread.clone()
    };
    let id_to = if conv.group || own {
        thread.clone()
    } else {
        self_uid.to_owned()
    };
    let recalled = m.msg_type == RECALLED_MSG_TYPE;
    let kind = msg_type_name(m.msg_type);
    let content = if recalled {
        // Shown as a notice, never as `[chat.undo] ...` or the recalled text.
        Value::String(RECALLED_TEXT.to_owned())
    } else {
        content(m, kind == "webchat")
    };
    let mut extra = serde_json::Map::new();
    if recalled {
        extra.insert("recalled".to_owned(), Value::Bool(true));
    } else if let Some(meta) = &m.meta {
        // Where the web has them: top-level `quote` and `mentions`, and the styles of formatted
        // text (an `rtf` attachment's `params`) as `textProperties`.
        for key in ["quote", "mentions"] {
            if let Some(v) = meta.get(key) {
                extra.insert(key.to_owned(), v.clone());
            }
        }
        if let Some(rtf) = meta
            .get("attachs")
            .and_then(Value::as_array)
            .and_then(|a| {
                a.iter()
                    .find(|a| a.get("action").and_then(Value::as_str) == Some("rtf"))
            })
            .and_then(|a| a.get("params"))
        {
            extra.insert("textProperties".to_owned(), rtf.clone());
        }
    }
    GroupMsg {
        msg_id: m.key().into(),
        cli_msg_id: m.cli_msg_id.as_str().into(),
        content,
        msg_type: kind,
        uid_from: uid_from.as_str().into(),
        id_to: id_to.as_str().into(),
        ts: m.ts.to_string().as_str().into(),
        status: i64::from(m.status),
        // The disappearing-message ttl the phone stored (`meta.ttl`, milliseconds).
        ttl: m.ttl_ms(),
        extra,
        ..GroupMsg::default()
    }
}

/// Adds the stored synced conversations to a chat list: a conversation the list lacks becomes a
/// row (named from `names` when possible, else by id), and a row whose last activity is older
/// than the synced one gets the synced preview (or, for a conversation synced without messages,
/// its `lastTs`). `responded_by_me` is set from the phone's flag and from own synced messages.
/// Rows are re-sorted newest first, rows without a time last. Group senders are named from
/// `names` too (friends, group members and looked-up profiles), not from friends only.
///
/// A synced 1-1 conversation without stored messages does not become a row: the official list
/// only has conversations with a last message. ("My Documents" is added by
/// [`crate::compose::ChatList::finish`] either way.)
pub fn merge_synced_rows(
    rows: &mut Vec<ChatRow>,
    stored: &[StoredConversation],
    self_uid: &str,
    names: &Names,
) {
    for s in stored {
        let synced = s.to_synced();
        let last = s
            .messages
            .last()
            .map(|m| to_group_msg(&synced, m, self_uid));
        let responded =
            s.responded_by_me || s.messages.iter().any(|m| is_own(&synced, m, self_uid));
        let ts = last.as_ref().and_then(GroupMsg::ts_ms).unwrap_or(s.last_ts);
        let disappearing = s.messages.last().is_some_and(|m| m.ttl_ms() > 0);
        let (from, from_uid, preview, msg_id) = match &last {
            Some(m) => {
                let own = m.uid_from.as_str() == self_uid;
                (
                    if own {
                        "me".to_owned()
                    } else {
                        names
                            .user(m.uid_from.as_str())
                            .map_or_else(|| m.uid_from.to_string(), str::to_owned)
                    },
                    m.uid_from.to_string(),
                    m.list_preview(own),
                    m.msg_id.as_u64(),
                )
            }
            None => (String::new(), String::new(), String::new(), None),
        };
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.group == s.group && r.id == s.thread_id)
        {
            row.responded_by_me |= responded;
            if ts != 0 && row.ts.is_none_or(|t| t < ts) {
                row.ts = Some(ts);
                if last.is_some() {
                    row.preview = preview;
                    row.disappearing = disappearing;
                    row.from = from;
                    row.from_uid = from_uid;
                    row.msg_id = msg_id;
                }
            }
            continue;
        }
        if !s.group && s.messages.is_empty() {
            continue;
        }
        let name = if s.group {
            names.group(&s.thread_id)
        } else {
            names.user(&s.thread_id)
        }
        .map_or_else(|| s.thread_id.clone(), str::to_owned);
        let mut row = empty_row(s.group, &s.thread_id, &name);
        row.ts = (ts != 0).then_some(ts);
        row.msg_id = msg_id;
        row.from = from;
        row.from_uid = from_uid;
        row.preview = preview;
        row.disappearing = disappearing;
        row.responded_by_me = responded;
        rows.push(row);
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.ts));
}
