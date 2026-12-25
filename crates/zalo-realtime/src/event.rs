//! Typed realtime events and the frame → event classifier.
//!
//! **Verified shapes** come from the Zalo Web capture `web-1`
//! (`docs/re/capture-2026-12-06-web-1-ws.md` §3; structure in
//! `crates/zalo-proto/tests/fixtures/captured/web-1/ws_shapes.jsonl`):
//! the shared queue container ([`QueueBatch`]) of 504/510/511/515/517/518/
//! 521/522/544 and of the control queues 601/603/610/611, group messages
//! (521 `groupMsgs[]`), delivery receipts (522 `delivereds[]`), clear-unread
//! (504 `clearUnreads[]`), E2EE session items (`eesession[]`), controls
//! (`controls[]`, including the sync-v2 `transfer_sync2` data and the 603
//! `temp_key` data), 537 `actions[]` and 621.
//!
//! The capture redacted the control `act`/`act_type` values, so the routing
//! strings in [`ControlKind`] come from the official bundle
//! (`docs/re/sync-v2-flow.md` §1.5, §2.1, §4.2), not from the wire.
//!
//! **Unverified** (not in the capture, kept from zca-js@7d514b9c1b761521d5763a391858efe64b291430
//! `src/apis/listen.ts` and `src/models/*.ts`, MIT, Copyright (c) 2024 - 2025
//! RFS-ADRENO, truong9c2208, `JustKemForFun`): 1-1 messages (501 / `msgs[]`;
//! assumed to match the group item minus the group fields), recalls
//! ([`UndoEvent`]), seen receipts ([`SeenEvent`], `seens[]`/`groupSeens[]`
//! were always empty), typing and other 602 actions, and reactions (612,
//! `reacts[]`/`reactGroups[]` were always empty).
//!
//! Every typed event keeps the item's JSON in `raw`.
//!
//! Ids arrive as strings or as 64-bit numbers (zca-js parses with
//! `json-bigint`); both are normalised to `String`. `serde_json` without
//! `arbitrary_precision` keeps u64/i64 exactly, so no precision is lost.

mod types;
pub use types::*;

use serde_json::{Map, Value};
use zalo_proto::Frame;
use zalo_proto::ws::{self, CipherKey, QueueId, WsError, cmd};

/// A decoded frame, before classification.
pub(crate) enum Body {
    /// No envelope (cmd 2 pong, cmd 4 reply).
    Bare(Value),
    /// The inner envelope's `data` (or its error), plus the `reqId` found
    /// in it, which is kept even when the inner `error_code` is non-zero.
    Data {
        req_id: Option<String>,
        data: Result<Value, WsError>,
    },
}

zalo_redact::redacted_debug!(
    enum Body {
        Bare,
        Data,
    }
);

/// Runs a parse of what came off the socket: a panic (an overflow is one) costs that frame,
/// not the connection's task.
pub(crate) fn guarded<T>(parse: impl FnOnce() -> T) -> Option<T> {
    zalo_redact::catching(std::panic::AssertUnwindSafe(parse)).ok()
}

/// Outer decode, then split off the inner envelope (keeping `reqId`).
pub(crate) fn decode_body(frame: &Frame, key: Option<&CipherKey>) -> Result<Body, WsError> {
    guarded(|| decode_parts(frame, key)).unwrap_or(Err(WsError::Unreadable))
}

fn decode_parts(frame: &Frame, key: Option<&CipherKey>) -> Result<Body, WsError> {
    let json = frame.parse_json()?;
    if ws::is_bare(&json) {
        return Ok(Body::Bare(json));
    }
    let payload: ws::Payload = serde_json::from_value(json)?;
    let decoded = payload.decode_json(key)?;
    let req_id =
        id(decoded.get("data").and_then(|d| d.get("reqId"))).or_else(|| id(decoded.get("reqId")));
    Ok(Body::Data {
        req_id,
        data: ws::unwrap_inner(decoded),
    })
}

/// Decode a received frame's payload into events. Handshake (1), ping (2),
/// keep-active (4) and takeover (3000) are handled by the client; here they
/// come out as `Unknown`.
pub fn decode_events(frame: &Frame, key: Option<&CipherKey>) -> Vec<RealtimeEvent> {
    let error = |e: &WsError| RealtimeEvent::FrameError {
        cmd: Some(frame.cmd),
        sub_cmd: Some(frame.sub_cmd),
        error: e.to_string(),
    };
    match decode_body(frame, key) {
        Err(e) | Ok(Body::Data { data: Err(e), .. }) => vec![error(&e)],
        Ok(Body::Bare(v) | Body::Data { data: Ok(v), .. }) => classify(frame.cmd, frame.sub_cmd, v),
    }
}

/// Classify a decoded `data` (inner envelope already stripped).
pub fn classify(cmd: u16, sub_cmd: u8, data: Value) -> Vec<RealtimeEvent> {
    guarded(|| sorted(cmd, sub_cmd, data)).unwrap_or_else(|| {
        vec![RealtimeEvent::FrameError {
            cmd: Some(cmd),
            sub_cmd: Some(sub_cmd),
            error: WsError::Unreadable.to_string(),
        }]
    })
}

fn sorted(cmd: u16, sub_cmd: u8, data: Value) -> Vec<RealtimeEvent> {
    let typed = match cmd {
        cmd::CTRL_ACTION => actions(&data),
        cmd::PULL_LIST_INTERACTIVE_FILE => interactive_files(&data),
        cmd::CLOUD_NEED_VERIFY => Some(vec![cloud(&data)]),
        cmd::AUTHEN | cmd::PING | cmd::PING_ACTIVE | cmd::MAX_CONNECTION => None,
        _ => container(cmd, sub_cmd, &data),
    };
    typed.unwrap_or_else(|| {
        vec![RealtimeEvent::Unknown {
            cmd,
            sub_cmd,
            json: data,
        }]
    })
}

/// `queueStatus` of a decoded `data`, as `(queue, lastId)` pairs.
pub(crate) fn queue_cursors(data: &Value) -> Vec<(QueueId, String)> {
    data.get("queueStatus")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((QueueId::parse(k)?, id(v.get("lastId"))?)))
        .collect()
}

/// The queues `queueStatus` marks as overflowed (`evict` 1).
pub(crate) fn evicted_queues(data: &Value) -> Vec<String> {
    data.get("queueStatus")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, v)| flag(v.get("evict")))
        .map(|(k, _)| k.clone())
        .collect()
}

pub(crate) fn id(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub(crate) fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

/// An int/bool/numeric-string flag; absent is `false`.
pub(crate) fn flag(v: Option<&Value>) -> bool {
    int(v).is_some_and(|n| n != 0)
}

fn ids(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| id(Some(x))).collect())
        .unwrap_or_default()
}

fn str_field(o: &Value, k: &str) -> String {
    o.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Parse a string that holds JSON; anything else is returned unchanged.
fn parse_json_string(v: &Value) -> Value {
    match v {
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| v.clone()),
        other => other.clone(),
    }
}

fn objects<'a>(b: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    b.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| v.is_object())
}

/// Keys of the shared container; a body with none of them is not a container.
const CONTAINER_KEYS: [&str; 14] = [
    "lastActionId",
    "more",
    "queueStatus",
    "msgs",
    "groupMsgs",
    "clearUnreads",
    "delivereds",
    "seens",
    "groupSeens",
    "eesession",
    "controls",
    "reacts",
    "reactGroups",
    "pageMsgs",
];

/// The shared queue container (§3.1, §3.4): a [`QueueBatch`] when it has a
/// cursor or `more`, then one event per item, list by list.
fn container(cmd: u16, sub_cmd: u8, b: &Value) -> Option<Vec<RealtimeEvent>> {
    let o = b.as_object()?;
    if !CONTAINER_KEYS.iter().any(|k| o.contains_key(*k)) {
        return None;
    }
    let mut out = Vec::new();
    if ["lastActionId", "more", "queueStatus"]
        .iter()
        .any(|k| o.contains_key(*k))
    {
        let queue_status = o
            .get("queueStatus")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(k, v)| {
                (
                    k.clone(),
                    QueueStatus {
                        ids: ids(v.get("ids")),
                        last_id: id(v.get("lastId")),
                        evict: int(v.get("evict")),
                    },
                )
            })
            .collect();
        out.push(RealtimeEvent::Batch(Box::new(QueueBatch {
            cmd,
            sub_cmd,
            last_action_id: id(o.get("lastActionId")),
            more: flag(o.get("more")),
            queue_status,
            req_id: id(o.get("reqId")),
            raw: b.clone(),
        })));
    }
    out.extend(objects(b, "msgs").map(|m| message(ThreadKind::User, m)));
    out.extend(objects(b, "groupMsgs").map(|m| message(ThreadKind::Group, m)));
    let default_thread = if cmd == cmd::PUSH_STATUS_1_1 {
        ThreadKind::User
    } else {
        ThreadKind::Group
    };
    out.extend(objects(b, "delivereds").map(|d| delivered(default_thread, d)));
    out.extend(objects(b, "seens").map(|s| seen(ThreadKind::User, s)));
    out.extend(objects(b, "groupSeens").map(|s| seen(ThreadKind::Group, s)));
    out.extend(objects(b, "clearUnreads").map(clear_unread));
    out.extend(objects(b, "eesession").map(|e| e2ee_session(cmd, e)));
    out.extend(objects(b, "controls").map(control));
    out.extend(objects(b, "reacts").map(|r| reaction(ThreadKind::User, r)));
    out.extend(objects(b, "reactGroups").map(|r| reaction(ThreadKind::Group, r)));
    Some(out)
}

fn message(thread: ThreadKind, m: &Value) -> RealtimeEvent {
    let uid_from = id(m.get("uidFrom")).unwrap_or_default();
    let id_to = id(m.get("idTo")).unwrap_or_default();
    let is_self = uid_from == "0";
    let thread_id = match thread {
        ThreadKind::User if !is_self => uid_from.clone(),
        _ => id_to.clone(),
    };
    let content = m.get("content").cloned().unwrap_or(Value::Null);
    let ts = int(m.get("ts"));
    let msg_id = id(m.get("msgId")).unwrap_or_default();
    if content.get("deleteMsg").is_some() {
        return RealtimeEvent::Undo(Box::new(UndoEvent {
            thread,
            thread_id,
            uid_from,
            is_self,
            msg_id,
            ts,
            target_msg_id: id(content.get("globalMsgId")),
            target_cli_msg_id: id(content.get("cliMsgId")),
            raw: m.clone(),
        }));
    }
    let property_ext = m.get("propertyExt").map(|p| {
        let mut p = p.clone();
        if let Some(ext) = p.get_mut("ext") {
            *ext = parse_json_string(ext);
        }
        p
    });
    let params_ext = m
        .get("paramsExt")
        .filter(|p| p.is_object())
        .map(|p| ParamsExt {
            count_unread: int(p.get("countUnread")),
            contain_type: int(p.get("containType")),
            platform_type: int(p.get("platformType")),
        });
    RealtimeEvent::Message(Box::new(ChatMessage {
        thread,
        thread_id,
        msg_id,
        cli_msg_id: id(m.get("cliMsgId")).unwrap_or_default(),
        real_msg_id: id(m.get("realMsgId")),
        action_id: id(m.get("actionId")),
        msg_type: str_field(m, "msgType"),
        uid_from,
        id_to,
        user_id: id(m.get("userId")),
        display_name: m.get("dName").and_then(Value::as_str).map(str::to_owned),
        ts,
        status: int(m.get("status")),
        ttl: int(m.get("ttl")),
        notify: id(m.get("notify")),
        is_self,
        content,
        property_ext,
        params_ext,
        raw: m.clone(),
    }))
}

fn delivered(default: ThreadKind, it: &Value) -> RealtimeEvent {
    let delivered_uids = ids(it.get("deliveredUids"));
    let group_id = id(it.get("groupId"));
    let thread = if group_id.is_some() {
        ThreadKind::Group
    } else {
        default
    };
    // The bundle: `groupId`, else `threadId`, else `deliveredUids[0]`.
    let thread_id = match thread {
        ThreadKind::Group => group_id,
        ThreadKind::User => id(it.get("threadId")).or_else(|| delivered_uids.first().cloned()),
    };
    RealtimeEvent::Delivered(Box::new(DeliveredEvent {
        thread,
        thread_id,
        msg_id: id(it.get("msgId")),
        real_msg_id: id(it.get("realMsgId")),
        seen: flag(it.get("seen")),
        delivered_uids,
        seen_uids: ids(it.get("seenUids")),
        m_sts: int(it.get("mSTs")),
        raw: it.clone(),
    }))
}

fn seen(thread: ThreadKind, it: &Value) -> RealtimeEvent {
    let thread_id = match thread {
        ThreadKind::Group => id(it.get("groupId")),
        ThreadKind::User => id(it.get("idTo")),
    };
    RealtimeEvent::Seen(Box::new(SeenEvent {
        thread,
        thread_id,
        msg_id: id(it.get("msgId")),
        real_msg_id: id(it.get("realMsgId")),
        seen_uids: ids(it.get("seenUids")),
        raw: it.clone(),
    }))
}

fn clear_unread(it: &Value) -> RealtimeEvent {
    RealtimeEvent::ClearUnread(Box::new(ClearUnreadEvent {
        thread: if flag(it.get("isGroup")) {
            ThreadKind::Group
        } else {
            ThreadKind::User
        },
        thread_id: id(it.get("idTo")),
        last_msg_id: id(it.get("lastMsgId")),
        last_cli_msg_id: id(it.get("lastCliMsgId")),
        kind: int(it.get("type")),
        sct: int(it.get("sct")),
        ts: int(it.get("ts")),
        raw: it.clone(),
    }))
}

fn e2ee_session(frame_cmd: u16, it: &Value) -> RealtimeEvent {
    let sd = it.get("sessionData").unwrap_or(&Value::Null);
    RealtimeEvent::E2eeSession(Box::new(E2eeSessionEvent {
        cmd: int(it.get("cmd")).or(Some(i64::from(frame_cmd))),
        frame_cmd,
        sub_cmd: int(it.get("subCmd")),
        msg_id: id(it.get("msgId")).or_else(|| id(sd.get("msgId"))),
        uid_from: id(sd.get("uidFrom")),
        uid_to: id(sd.get("uidTo")),
        device_id: int(sd.get("deviceId")),
        kind: int(sd.get("type")),
        raw: it.clone(),
    }))
}

fn control(c: &Value) -> RealtimeEvent {
    let content = c.get("content").unwrap_or(c);
    let act_type = str_field(content, "act_type");
    let act = str_field(content, "act");
    let data = content.get("data").map_or(Value::Null, parse_json_string);
    if let Some(online) = online_status(&act_type, &act, &data) {
        return RealtimeEvent::OnlineStatus(Box::new(online));
    }
    RealtimeEvent::Control(Box::new(ControlEvent {
        kind: control_kind(&act_type, &act, &data),
        act_type,
        act,
        data,
        action_id: id(c.get("actionId")),
        control_id: id(c.get("controlId")),
        ts: int(content.get("ts")),
        raw: c.clone(),
    }))
}

/// Route a control on `act_type`/`act` (bundle strings, sync-v2-flow.md).
pub fn control_kind(act_type: &str, act: &str, data: &Value) -> ControlKind {
    match act_type {
        "transfer_sync2" => ControlKind::TransferSync2(match act {
            "transfer_status" => Sync2Control::Status(TransferStatus {
                sync_id: id(data.get("syncId")).unwrap_or_default(),
                status: int(data.get("status")),
                from_device: int(data.get("fromDevice")),
            }),
            "upload_batch" => Sync2Control::UploadBatch(upload_batch(data)),
            "transfer_error" => Sync2Control::Error(upload_batch(data)),
            _ => Sync2Control::Other,
        }),
        "transfer_msg" => match id(data.get("temp_key")) {
            Some(temp_key) => ControlKind::TransferMsg(TransferMsg {
                act: act.to_owned(),
                temp_key,
                imei: id(data.get("imei")),
                pc: int(data.get("pc")),
            }),
            None => ControlKind::Other,
        },
        "user_devices" => ControlKind::UserDevices(data.clone()),
        _ => ControlKind::Other,
    }
}

fn upload_batch(d: &Value) -> UploadBatch {
    let err = int(d.get("err"))
        .filter(|e| *e != 0)
        .or_else(|| int(d.get("errorCode")))
        .unwrap_or(0);
    UploadBatch {
        sync_id: id(d.get("syncId")).unwrap_or_default(),
        idx: int(d.get("idx")),
        is_last: flag(d.get("isLast")),
        err,
        msg_url: d.get("msgUrl").and_then(Value::as_str).map(str::to_owned),
        batch_type: int(d.get("batchType")),
        from_device: int(d.get("fromDevice")),
        ik: d.get("ik").and_then(Value::as_str).map(str::to_owned),
        req_id: id(d.get("reqId")),
        ts: int(d.get("ts")),
        scopes: objects(d, "scopes")
            .map(|s| SyncScope {
                partition: str_field(s, "partition"),
                from: int(s.get("from")),
                to: int(s.get("to")),
            })
            .collect(),
    }
}

fn actions(b: &Value) -> Option<Vec<RealtimeEvent>> {
    let items = b.get("actions")?.as_array()?;
    Some(
        items
            .iter()
            .map(|a| {
                let act_type = str_field(a, "act_type");
                let act = str_field(a, "act");
                let data = a.get("data").map_or(Value::Null, action_data);
                if matches!(act_type.as_str(), "typing" | "fsending")
                    && let Some(t) = typing(&act_type, &act, &data)
                {
                    return RealtimeEvent::Typing(Box::new(t));
                }
                if let Some(online) = online_status(&act_type, &act, &data) {
                    return RealtimeEvent::OnlineStatus(Box::new(online));
                }
                RealtimeEvent::Action(Box::new(ControlEvent {
                    kind: control_kind(&act_type, &act, &data),
                    act_type,
                    act,
                    data,
                    action_id: id(a.get("actionId")),
                    control_id: None,
                    ts: int(a.get("ts")),
                    raw: a.clone(),
                }))
            })
            .collect(),
    )
}

/// zca-js: `JSON.parse("{" + action.data + "}")`. The braces are missing on
/// the wire; accept a complete object or an object value too.
fn action_data(v: &Value) -> Value {
    match v {
        Value::String(s) => serde_json::from_str::<Map<String, Value>>(&format!("{{{s}}}"))
            .map(Value::Object)
            .or_else(|_| serde_json::from_str(s))
            .unwrap_or_else(|_| v.clone()),
        other => other.clone(),
    }
}

fn typing(act_type: &str, act: &str, data: &Value) -> Option<TypingEvent> {
    let thread = match (act_type, act) {
        ("typing", "typing") | ("fsending", "sending") => ThreadKind::User,
        ("typing", "gtyping") | ("fsending", "gsending") => ThreadKind::Group,
        _ => return None,
    };
    let uid = id(data.get("uid"))?;
    let thread_id = match thread {
        ThreadKind::User => uid.clone(),
        ThreadKind::Group => id(data.get("gid"))?,
    };
    let activity = if act_type == "typing" {
        TypingActivity::Typing
    } else {
        file_activity(data)
    };
    Some(TypingEvent {
        thread,
        thread_id,
        uid,
        ts: int(data.get("ts")),
        is_pc: flag(data.get("isPC")),
        activity,
        raw: data.clone(),
    })
}

/// `fsending` data: `fdata` is a JSON string `{act, fType, clientId}` with
/// `act` 1 send, 2 cancel, 3 group photo, 4 clear group photo; `fType` 1 file,
/// 2 folder (bundle `qe.b` / `qe.c` constants).
fn file_activity(data: &Value) -> TypingActivity {
    let fdata = data.get("fdata").map_or(Value::Null, parse_json_string);
    let client_id = id(fdata.get("clientId"));
    match int(fdata.get("act")) {
        Some(1) => TypingActivity::SendingFile {
            folder: int(fdata.get("fType")) == Some(2),
            client_id,
        },
        Some(2) => TypingActivity::FileCancelled { client_id },
        _ => TypingActivity::Other,
    }
}

fn online_status(act_type: &str, act: &str, data: &Value) -> Option<OnlineStatusEvent> {
    if act_type != "profile" || act != "online_status" {
        return None;
    }
    // The bundle JSON-parses `data` from the 602 action and uses it as an
    // object from a control.
    let data = parse_json_string(data);
    Some(OnlineStatusEvent {
        uid: id(data.get("uid"))?,
        last_online: int(data.get("lastOnline")).filter(|t| *t > 0)?,
        raw: data,
    })
}

fn reaction(thread: ThreadKind, r: &Value) -> RealtimeEvent {
    let mut raw = r.clone();
    if let Some(c) = raw.get_mut("content") {
        *c = parse_json_string(c);
    }
    let content = raw.get("content").cloned().unwrap_or(Value::Null);
    let uid_from = id(raw.get("uidFrom")).unwrap_or_default();
    let is_self = uid_from == "0";
    let thread_id = match thread {
        ThreadKind::User if !is_self => uid_from.clone(),
        _ => id(raw.get("idTo")).unwrap_or_default(),
    };
    let targets = objects(&content, "rMsg")
        .map(|t| ReactionTarget {
            global_msg_id: id(t.get("gMsgID")),
            cli_msg_id: id(t.get("cMsgID")),
            msg_type: int(t.get("msgType")),
        })
        .collect();
    RealtimeEvent::Reaction(Box::new(ReactionEvent {
        thread,
        thread_id,
        uid_from,
        is_self,
        msg_id: id(raw.get("msgId")),
        ts: int(raw.get("ts")),
        icon: str_field(&content, "rIcon"),
        r_type: int(content.get("rType")),
        targets,
        raw,
    }))
}

fn interactive_files(b: &Value) -> Option<Vec<RealtimeEvent>> {
    b.get("actions")?.as_array()?;
    let has_more = flag(b.get("hasMore"));
    Some(
        objects(b, "actions")
            .map(|a| {
                RealtimeEvent::InteractiveFile(Box::new(InteractiveFileEvent {
                    id: id(a.get("id")),
                    thread_id: id(a.get("threadId")),
                    dest_type: int(a.get("destType")),
                    client_msg_id: id(a.get("clientmsgId")),
                    platform: int(a.get("platform")),
                    device_id: id(a.get("deviceId")),
                    from_uid: id(a.get("fromUid")),
                    created_action_time: int(a.get("createdActionTime")),
                    has_more,
                    raw: a.clone(),
                }))
            })
            .collect(),
    )
}

fn cloud(b: &Value) -> RealtimeEvent {
    // A third envelope; tolerate it being already unwrapped.
    let inner = match ws::unwrap_inner(b.clone()) {
        Ok(v) => parse_json_string(&v),
        Err(_) => Value::Null,
    };
    RealtimeEvent::CloudNeedVerify(Box::new(CloudEvent {
        data: inner,
        raw: b.clone(),
    }))
}

#[cfg(test)]
mod tests;
