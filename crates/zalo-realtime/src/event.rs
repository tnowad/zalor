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

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value};
use zalo_proto::Frame;
use zalo_proto::ws::{self, CipherKey, QueueId, WsError, cmd};

/// One-to-one or group conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThreadKind {
    User,
    Group,
}

/// Everything the client reports, in order.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum RealtimeEvent {
    /// A connection attempt to `url` is starting.
    Connecting { url: String, attempt: u32 },
    /// The cmd 1 handshake completed; the first ping, queued frames and the
    /// queue pulls went out. `auth` is the decoded AUTHEN `data` with the
    /// inner envelope stripped (`{qCmds, ctrl_qCmds, bk_cmds}`), or `None` if
    /// it did not decode. See [`AuthInfo`].
    Connected { url: String, auth: Option<Value> },
    /// The connection was lost; the client reconnects after `retry_in`.
    /// `attempt` is the retry number: consecutive failures since the last
    /// authenticated connection (0 for a requested reconnect, which does
    /// not count). See [`crate::RetryPolicy`].
    Disconnected {
        reason: DisconnectReason,
        retry_in: Duration,
        attempt: u32,
    },
    /// The client stopped. Always the last event.
    Terminated(TerminalReason),

    /// A queue container (push or pull answer), emitted before its items.
    /// Verified.
    Batch(Box<QueueBatch>),
    /// `msgs[]` (1-1, unverified) or `groupMsgs[]` (group, verified), one
    /// event per message.
    Message(Box<ChatMessage>),
    /// A message item whose `content` has `deleteMsg`: a recall. Unverified.
    Undo(Box<UndoEvent>),
    /// `delivereds[]`. Verified for groups (522).
    Delivered(Box<DeliveredEvent>),
    /// `seens[]` / `groupSeens[]`. Unverified.
    Seen(Box<SeenEvent>),
    /// `clearUnreads[]` (504, also in 610/611 answers). Verified.
    ClearUnread(Box<ClearUnreadEvent>),
    /// `eesession[]` (517 answer, 544 push). Verified.
    E2eeSession(Box<E2eeSessionEvent>),
    /// `controls[]` of 601 pushes and 603/610/611 answers. Verified shape;
    /// see [`ControlKind`] for routing.
    Control(Box<ControlEvent>),
    /// 602 `actions[]` with `act_type == "typing"` (`typing`/`gtyping`) or
    /// `"fsending"` (`sending`/`gsending`: a file or folder being sent). The
    /// act names and the 10 s / 20 s display timeouts come from the official
    /// bundle; no typing frame was captured.
    Typing(Box<TypingEvent>),
    /// `act == "online_status"`, `act_type == "profile"` (a 602 action or a
    /// control): `{uid, lastOnline}`. Bundle only, not captured.
    OnlineStatus(Box<OnlineStatusEvent>),
    /// 602 `actions[]` of any other `act_type`. Unverified.
    Action(Box<ControlEvent>),
    /// `reacts[]` / `reactGroups[]` (612, also the 610/611 lists). Unverified.
    Reaction(Box<ReactionEvent>),
    /// 537 `actions[]` (interactive-file list). Verified.
    InteractiveFile(Box<InteractiveFileEvent>),
    /// 621 `CLOUD_NEED_VERIFY`. Verified.
    CloudNeedVerify(Box<CloudEvent>),

    /// Any other cmd, or a known cmd whose body did not have the expected
    /// shape. `json` is the decoded `data` (inner envelope stripped).
    Unknown { cmd: u16, sub_cmd: u8, json: Value },
    /// A frame that could not be decoded (bad header, JSON, decryption,
    /// non-zero outer or inner `error_code`). The connection stays up, as in
    /// the official client.
    FrameError {
        cmd: Option<u16>,
        sub_cmd: Option<u8>,
        error: String,
    },
}

zalo_redact::redacted_debug!(
    enum RealtimeEvent {
        Connecting,
        Connected,
        Disconnected,
        Unknown,
        FrameError,
    },
    nested {
        Terminated,
        Batch,
        Message,
        Undo,
        Delivered,
        Seen,
        ClearUnread,
        E2eeSession,
        Control,
        Typing,
        OnlineStatus,
        Action,
        Reaction,
        InteractiveFile,
        CloudNeedVerify
    }
);

/// Why a connection ended (the client will retry).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisconnectReason {
    /// Connecting failed (DNS, TCP, TLS, HTTP upgrade).
    Connect(String),
    /// The HTTP upgrade was refused with this status.
    HttpStatus(u16),
    /// No cmd 1 within `establish_timeout`.
    EstablishTimeout,
    /// The cmd 1 frame was unusable (no key, bad key, `error_code != 0`).
    Handshake(String),
    /// No pong within `pong_timeout`, after `pong_retries` more pings.
    PingTimeout,
    /// The last pong is older than `ping_max_timeout` by the wall clock
    /// (official `ABNORMAL_STOP_PING`; typically after a suspend).
    /// Reconnects at once.
    StalePong,
    /// [`crate::RealtimeHandle::reconnect_now`] while connected. Reconnects
    /// at once and does not count as a failure.
    Requested,
    /// The server closed the socket with a non-terminal code.
    Closed { code: Option<u16>, reason: String },
    /// The stream ended without a close frame.
    Eof,
    /// Read or write error.
    Io(String),
}

impl DisconnectReason {
    /// Whether the server refused to authenticate this connection: the cmd 1
    /// answer carried an error (official 5007/5008), the upgrade came back 401
    /// or 403, or it closed with 3000 `NOT_AUTHENTICATED`. Repeated rejections
    /// may mean the session expired (see [`crate::SessionCheck`]); one alone
    /// does not.
    pub fn is_auth_rejection(&self) -> bool {
        match self {
            Self::Handshake(_) | Self::HttpStatus(401 | 403) => true,
            Self::Closed { code, .. } => *code == Some(3000),
            _ => false,
        }
    }
}

/// Why the client stopped.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TerminalReason {
    /// cmd 3000 (`MAX_CONNECTION`): another web/PC session took over.
    SessionTakenOver,
    /// The server closed with a code in `terminal_close_codes` (none by
    /// default: the official client retries 3000 and 3003).
    ServerClosed { code: u16, reason: String },
    /// `max_retries` consecutive failures.
    RetriesExhausted { last: DisconnectReason },
    /// Repeated authentication rejections, and the configured
    /// [`crate::SessionCheck`] said the session is no longer valid. Logging in
    /// again is the only way back; retrying cannot help.
    SessionExpired,
    /// [`crate::RealtimeHandle::shutdown`] was called.
    Shutdown,
}

zalo_redact::redacted_debug!(
    enum TerminalReason {
        SessionTakenOver,
        ServerClosed,
        RetriesExhausted,
        SessionExpired,
        Shutdown,
    }
);

/// What the client reads from the AUTHEN `data`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthInfo {
    /// `qCmds`, then `ctrl_qCmds`, then any extra `bk_cmds` key, deduplicated.
    pub queues: Vec<QueueId>,
    /// `ping_interval` (ms) if the server put one there (not seen in web-1).
    pub ping_interval: Option<Duration>,
}

impl AuthInfo {
    /// Parse the AUTHEN `data` (inner envelope already stripped).
    pub fn parse(auth: &Value) -> Self {
        let mut queues: Vec<QueueId> = Vec::new();
        let mut add = |q: QueueId| {
            if !queues.contains(&q) {
                queues.push(q);
            }
        };
        for list in ["qCmds", "ctrl_qCmds"] {
            for q in auth
                .get(list)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let c = int(q.get("cmd")).and_then(|c| u16::try_from(c).ok());
                let s = int(q.get("subCmd")).and_then(|s| u8::try_from(s).ok());
                if let (Some(c), Some(s)) = (c, s) {
                    add(QueueId::new(c, s));
                }
            }
        }
        for k in auth
            .get("bk_cmds")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(Map::keys)
        {
            if let Some(q) = QueueId::parse(k) {
                add(q);
            }
        }
        let ms = [
            &["ping_interval"][..],
            &["socket", "ping_interval"],
            &["settings", "features", "socket", "ping_interval"],
        ]
        .iter()
        .find_map(|path| int(path.iter().try_fold(auth, |v, k| v.get(k))));
        Self {
            queues,
            ping_interval: ms
                .and_then(|ms| u64::try_from(ms).ok())
                .filter(|ms| *ms >= 1000)
                .map(Duration::from_millis),
        }
    }
}

/// One queue cursor in `queueStatus` (key `"<cmd>_<subCmd>"`).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct QueueStatus {
    pub ids: Vec<String>,
    pub last_id: Option<String>,
    pub evict: Option<i64>,
}

zalo_redact::redacted_debug!(struct QueueStatus { evict });

/// The container shared by every message-queue and control-queue frame
/// (capture web-1 §3.1, §3.4). Its items come as separate events after it.
#[derive(Clone, PartialEq)]
pub struct QueueBatch {
    pub cmd: u16,
    pub sub_cmd: u8,
    /// Absent on 504, 518 and 522.
    pub last_action_id: Option<String>,
    /// `more != 0`: the queue has more items to pull.
    pub more: bool,
    /// Keyed `"<cmd>_<subCmd>"`, e.g. `511_0`/`511_1` on a 521 push.
    pub queue_status: BTreeMap<String, QueueStatus>,
    /// Only on pull answers.
    pub req_id: Option<String>,
    /// The whole container.
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct QueueBatch { cmd, sub_cmd, more });

/// `paramsExt` of a group message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParamsExt {
    /// Unread counter for the conversation.
    pub count_unread: Option<i64>,
    pub contain_type: Option<i64>,
    pub platform_type: Option<i64>,
}

/// A chat message (`groupMsgs[]` item, verified; `msgs[]` item, unverified).
#[derive(Clone, PartialEq)]
pub struct ChatMessage {
    pub thread: ThreadKind,
    /// The peer's uid for 1-1 (`idTo` if sent by us, else `uidFrom`); the
    /// group id (`idTo`) for groups.
    pub thread_id: String,
    /// Server message id (`msgId`, a decimal string on the wire).
    pub msg_id: String,
    /// Client id; dedupe against own sends.
    pub cli_msg_id: String,
    pub real_msg_id: Option<String>,
    /// Queue cursor / ordering.
    pub action_id: Option<String>,
    /// e.g. `webchat` (text, verified), `chat.photo`, `chat.sticker`.
    pub msg_type: String,
    /// `"0"` means the logged-in account (zca-js; unverified).
    pub uid_from: String,
    /// `"0"` means the logged-in account for 1-1 (unverified).
    pub id_to: String,
    pub user_id: Option<String>,
    pub display_name: Option<String>,
    /// Milliseconds since the epoch (a decimal string on the wire).
    pub ts: Option<i64>,
    pub status: Option<i64>,
    /// Disappearing-message ttl.
    pub ttl: Option<i64>,
    pub notify: Option<String>,
    /// Sent by this account (`uidFrom == "0"`).
    pub is_self: bool,
    /// A string for `webchat`, an object for other types.
    pub content: Value,
    /// `propertyExt` with its `ext` JSON string parsed.
    pub property_ext: Option<Value>,
    pub params_ext: Option<ParamsExt>,
    /// The whole item.
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct ChatMessage { ts, status, ttl, is_self });

impl ChatMessage {
    /// `content` when it is plain text.
    pub fn text(&self) -> Option<&str> {
        self.content.as_str()
    }
}

/// A recalled message (`content.deleteMsg` present). Unverified.
#[derive(Clone, PartialEq)]
pub struct UndoEvent {
    pub thread: ThreadKind,
    pub thread_id: String,
    pub uid_from: String,
    pub is_self: bool,
    /// Id of the undo action itself.
    pub msg_id: String,
    pub ts: Option<i64>,
    /// `content.globalMsgId`: the recalled message.
    pub target_msg_id: Option<String>,
    /// `content.cliMsgId`.
    pub target_cli_msg_id: Option<String>,
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct UndoEvent { is_self, ts });

/// `delivereds[]` item: `{msgId, seen, deliveredUids, seenUids, realMsgId,
/// groupId, mSTs}` (522, verified).
#[derive(Clone, PartialEq)]
pub struct DeliveredEvent {
    pub thread: ThreadKind,
    /// Group: `groupId`. 1-1: `deliveredUids[0]` (zca-js's guess, unverified).
    pub thread_id: Option<String>,
    pub msg_id: Option<String>,
    pub real_msg_id: Option<String>,
    /// `seen != 0`.
    pub seen: bool,
    pub delivered_uids: Vec<String>,
    pub seen_uids: Vec<String>,
    pub m_sts: Option<i64>,
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct DeliveredEvent { seen, m_sts });

/// `seens[]` / `groupSeens[]` item. Unverified.
#[derive(Clone, PartialEq)]
pub struct SeenEvent {
    pub thread: ThreadKind,
    /// Group: `groupId`. 1-1: `idTo`.
    pub thread_id: Option<String>,
    pub msg_id: Option<String>,
    pub real_msg_id: Option<String>,
    /// Group only.
    pub seen_uids: Vec<String>,
    pub raw: Value,
}

zalo_redact::redacted_debug!(
    struct SeenEvent {}
);

/// `clearUnreads[]` item: `{idTo, lastMsgId, lastCliMsgId, isGroup, type,
/// sct, ts}` (504, verified).
#[derive(Clone, PartialEq)]
pub struct ClearUnreadEvent {
    /// From `isGroup`.
    pub thread: ThreadKind,
    /// `idTo`.
    pub thread_id: Option<String>,
    pub last_msg_id: Option<String>,
    pub last_cli_msg_id: Option<String>,
    /// `type`.
    pub kind: Option<i64>,
    pub sct: Option<i64>,
    pub ts: Option<i64>,
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct ClearUnreadEvent { kind, sct, ts });

/// `eesession[]` item: `{cmd, subCmd, msgId, sessionData:{uidFrom, uidTo,
/// reqServerTs, forwardTs, data, deviceId, msgId, type}}` (verified).
#[derive(Clone, PartialEq)]
pub struct E2eeSessionEvent {
    /// The item's `cmd`; pushes that do not carry one get the frame's cmd.
    pub cmd: Option<i64>,
    /// The cmd of the frame the item came in (516/517 for the offline queues,
    /// the pushed cmd otherwise).
    pub frame_cmd: u16,
    pub sub_cmd: Option<i64>,
    pub msg_id: Option<String>,
    pub uid_from: Option<String>,
    pub uid_to: Option<String>,
    pub device_id: Option<i64>,
    /// `sessionData.type`.
    pub kind: Option<i64>,
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct E2eeSessionEvent { cmd, frame_cmd, sub_cmd, device_id, kind });

/// A 601/603 control (`controls[i]`) or a 602 action (`actions[i]`).
#[derive(Clone, PartialEq)]
pub struct ControlEvent {
    /// `file_done`, `group`, `fr`, `transfer_sync2`, `transfer_msg`,
    /// `user_devices`, `typing`, ...
    pub act_type: String,
    pub act: String,
    /// `data`, JSON-parsed when it was a JSON string (always, in the capture).
    pub data: Value,
    /// `actionId` (601/603 only).
    pub action_id: Option<String>,
    /// `controlId` (601/603 only).
    pub control_id: Option<String>,
    /// `content.ts`.
    pub ts: Option<i64>,
    /// Typed view of `data`, routed on `act_type`/`act`.
    pub kind: ControlKind,
    /// 601: `controls[i]` (the act fields are under `content`); 602: `actions[i]`.
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct ControlEvent { ts });

/// Typed controls. `act_type`/`act` strings are from the official bundle
/// (`docs/re/sync-v2-flow.md`); the `data` shapes are verified by capture
/// web-1 except [`ControlKind::UserDevices`].
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum ControlKind {
    /// `act_type == "transfer_sync2"` (sync v2 progress, 601).
    TransferSync2(Sync2Control),
    /// `act_type == "transfer_msg"` with a `temp_key` (603 answer on login:
    /// `{temp_key, imei, pc}`; bundle act `transfer_after_login`).
    TransferMsg(TransferMsg),
    /// `act_type == "user_devices"` (bundle act `update_user_devices`); the
    /// device list, unparsed. Unverified.
    UserDevices(Value),
    /// Anything else; use `act_type`/`act`/`data`.
    Other,
}

zalo_redact::redacted_debug!(
    enum ControlKind {
        TransferSync2,
        UserDevices,
        Other,
    },
    nested { TransferMsg }
);

/// `transfer_sync2` controls (`docs/re/sync-v2-flow.md` §2.1).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Sync2Control {
    /// `transfer_status`: `{syncId, fromDevice, status}`.
    Status(TransferStatus),
    /// `upload_batch` (an `err != 0` means a failed batch).
    UploadBatch(UploadBatch),
    /// `transfer_error`: the same fields, `errorCode` copied to `err`.
    Error(UploadBatch),
    /// Another `act`.
    Other,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TransferStatus {
    pub sync_id: String,
    pub status: Option<i64>,
    pub from_device: Option<i64>,
}

zalo_redact::redacted_debug!(struct TransferStatus { status, from_device });

/// `{err, reqId, ts, fromDevice, msgUrl, syncId, ik, batchType, idx,
/// isLast, scopes:[{partition, from, to}]}` (verified).
#[derive(Clone, PartialEq, Eq)]
pub struct UploadBatch {
    pub sync_id: String,
    pub idx: Option<i64>,
    /// `isLast` (int on the wire; bool and numeric strings accepted).
    pub is_last: bool,
    /// `err`, or `errorCode` when `err` is absent or 0.
    pub err: i64,
    pub msg_url: Option<String>,
    /// 1 message, 2 metadata.
    pub batch_type: Option<i64>,
    pub from_device: Option<i64>,
    pub ik: Option<String>,
    pub req_id: Option<String>,
    pub ts: Option<i64>,
    pub scopes: Vec<SyncScope>,
}

zalo_redact::redacted_debug!(struct UploadBatch { idx, is_last, err, batch_type, from_device, ts });

#[derive(Clone, PartialEq, Eq)]
pub struct SyncScope {
    pub partition: String,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

zalo_redact::redacted_debug!(struct SyncScope { from, to });

/// `transfer_msg` data: `{temp_key, imei, pc}` (verified shape, 603).
#[derive(Clone, PartialEq, Eq)]
pub struct TransferMsg {
    pub act: String,
    pub temp_key: String,
    /// `null` in the capture.
    pub imei: Option<String>,
    pub pc: Option<i64>,
}

zalo_redact::redacted_debug!(struct TransferMsg { pc });

/// What a [`TypingEvent`] says the user is doing. The strings are the
/// official bundle's (`act_type` `typing` / `fsending`, `fdata.act`).
#[derive(Clone, PartialEq, Eq)]
pub enum TypingActivity {
    /// `typing` / `gtyping`: composing a message.
    Typing,
    /// `fsending` with `fdata.act == 1`: sending a file or folder.
    SendingFile {
        folder: bool,
        client_id: Option<String>,
    },
    /// `fsending` with `fdata.act == 2`: that send was cancelled or finished.
    FileCancelled { client_id: Option<String> },
    /// `fsending` with another `fdata.act` (3 group photo skeleton, 4 clear
    /// it): the official app draws a placeholder in the log, not an
    /// indicator.
    Other,
}

zalo_redact::redacted_debug!(
    enum TypingActivity {
        Typing,
        SendingFile,
        FileCancelled,
        Other,
    }
);

/// 602 typing action (`typing`, `gtyping`, `sending`, `gsending`). Shape from
/// the official bundle; not captured.
#[derive(Clone, PartialEq)]
pub struct TypingEvent {
    pub thread: ThreadKind,
    /// `uid` for 1-1, `gid` for groups.
    pub thread_id: String,
    pub uid: String,
    pub ts: Option<i64>,
    pub is_pc: bool,
    pub activity: TypingActivity,
    /// The parsed `data` object.
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct TypingEvent { ts, is_pc });

/// `online_status` (bundle: `{uid, lastOnline}`, `lastOnline` in ms). Not
/// captured.
#[derive(Clone, PartialEq, Eq)]
pub struct OnlineStatusEvent {
    pub uid: String,
    pub last_online: i64,
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct OnlineStatusEvent { last_online });

/// Reaction (612 `reacts[]`/`reactGroups[]`). Unverified.
#[derive(Clone, PartialEq)]
pub struct ReactionEvent {
    pub thread: ThreadKind,
    pub thread_id: String,
    pub uid_from: String,
    pub is_self: bool,
    pub msg_id: Option<String>,
    pub ts: Option<i64>,
    /// `content.rIcon` (e.g. `/-heart`); empty when the reaction is removed.
    pub icon: String,
    /// `content.rType`.
    pub r_type: Option<i64>,
    /// `content.rMsg[]`.
    pub targets: Vec<ReactionTarget>,
    /// The item with `content` JSON-parsed.
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct ReactionEvent { is_self, ts, r_type });

#[derive(Clone, PartialEq, Eq)]
pub struct ReactionTarget {
    pub global_msg_id: Option<String>,
    pub cli_msg_id: Option<String>,
    pub msg_type: Option<i64>,
}

zalo_redact::redacted_debug!(struct ReactionTarget { msg_type });

/// 537 `actions[]` item: `{id, threadId, destType, clientmsgId, platform,
/// deviceId, fromUid, createdActionTime}` (verified).
#[derive(Clone, PartialEq)]
pub struct InteractiveFileEvent {
    pub id: Option<String>,
    pub thread_id: Option<String>,
    pub dest_type: Option<i64>,
    pub client_msg_id: Option<String>,
    pub platform: Option<i64>,
    pub device_id: Option<String>,
    pub from_uid: Option<String>,
    pub created_action_time: Option<i64>,
    /// The answer's `hasMore != 0`.
    pub has_more: bool,
    pub raw: Value,
}

zalo_redact::redacted_debug!(struct InteractiveFileEvent { dest_type, platform, created_action_time, has_more });

/// 621: the decoded `data` is a third envelope whose `data` is a JSON
/// string `{mycloudMedia:{..}}`.
#[derive(Clone, PartialEq)]
pub struct CloudEvent {
    /// The innermost `data`, JSON-parsed (`{mycloudMedia:{..}}`).
    pub data: Value,
    pub raw: Value,
}

zalo_redact::redacted_debug!(
    struct CloudEvent {}
);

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

/// Outer decode, then split off the inner envelope (keeping `reqId`).
pub(crate) fn decode_body(frame: &Frame, key: Option<&CipherKey>) -> Result<Body, WsError> {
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
mod tests {
    use serde_json::json;

    use super::*;

    fn one(cmd: u16, v: Value) -> RealtimeEvent {
        let mut e = classify(cmd, 0, v);
        assert_eq!(e.len(), 1, "{e:?}");
        e.pop().unwrap()
    }

    #[test]
    fn auth_info() {
        let a = AuthInfo::parse(&json!({
            "qCmds": [{"cmd": 515, "subCmd": 0, "queueName": "q"}, {"cmd": "510", "subCmd": 1}],
            "ctrl_qCmds": [{"cmd": 603, "subCmd": 1, "queueName": "c"}],
            "bk_cmds": {"510_1": "x", "611_1": "y", "bad": "z"},
        }));
        assert_eq!(
            a.queues,
            [
                QueueId::new(515, 0),
                QueueId::new(510, 1),
                QueueId::new(603, 1),
                QueueId::new(611, 1)
            ]
        );
        assert_eq!(a.ping_interval, None);
        let a = AuthInfo::parse(&json!({"ping_interval": 180_000}));
        assert_eq!(a.ping_interval, Some(Duration::from_mins(3)));
    }

    #[test]
    fn user_message_and_undo() {
        let ev = classify(
            501,
            0,
            json!({"msgs": [
                {"msgId": "100", "cliMsgId": 7, "msgType": "webchat", "uidFrom": "123",
                 "idTo": "0", "dName": "A", "ts": "1700000000000", "content": "hi"},
                {"msgId": 101_u64, "uidFrom": "0", "idTo": "123", "ts": 1,
                 "content": {"globalMsgId": 18_446_744_073_709_551_615_u64, "cliMsgId": 5, "deleteMsg": 1}}
            ]}),
        );
        let [RealtimeEvent::Message(m), RealtimeEvent::Undo(u)] = ev.as_slice() else {
            panic!("{ev:?}")
        };
        assert_eq!(m.thread_id, "123");
        assert_eq!(m.cli_msg_id, "7");
        assert_eq!(m.text(), Some("hi"));
        assert_eq!(m.ts, Some(1_700_000_000_000));
        assert!(!m.is_self);
        assert!(u.is_self);
        assert_eq!(u.thread_id, "123");
        assert_eq!(u.msg_id, "101");
        assert_eq!(u.target_msg_id.as_deref(), Some("18446744073709551615"));
    }

    #[test]
    fn group_message_captured_fields() {
        let ev = classify(
            521,
            0,
            json!({"lastActionId": "9", "more": 0, "msgs": [], "pageMsgs": [],
                "queueStatus": {"511_1": {"ids": ["8"], "lastId": "9"}, "511_0": {"ids": [], "lastId": "4"}},
                "groupMsgs": [{"msgId": "1", "cliMsgId": "2", "realMsgId": "3", "actionId": "9",
                    "msgType": "webchat", "uidFrom": "u", "idTo": "g1", "userId": "u", "dName": "D",
                    "ts": "1700000000000", "status": 1, "content": "x", "notify": "1", "ttl": 0,
                    "propertyExt": {"color": 0, "ext": "{\"shouldParseLinkOrContact\":0}"},
                    "paramsExt": {"countUnread": 3, "containType": 0, "platformType": 1}}]}),
        );
        let [RealtimeEvent::Batch(b), RealtimeEvent::Message(m)] = ev.as_slice() else {
            panic!("{ev:?}")
        };
        assert_eq!(b.last_action_id.as_deref(), Some("9"));
        assert_eq!(b.queue_status["511_0"].last_id.as_deref(), Some("4"));
        assert!(!b.more);
        assert_eq!((m.thread, m.thread_id.as_str()), (ThreadKind::Group, "g1"));
        assert_eq!(m.real_msg_id.as_deref(), Some("3"));
        assert_eq!(m.action_id.as_deref(), Some("9"));
        assert_eq!(m.ts, Some(1_700_000_000_000));
        assert_eq!(m.ttl, Some(0));
        assert_eq!(m.params_ext.unwrap().count_unread, Some(3));
        assert_eq!(
            m.property_ext.as_ref().unwrap()["ext"]["shouldParseLinkOrContact"],
            0
        );
        assert_eq!(
            queue_cursors(&b.raw),
            [
                (QueueId::new(511, 0), "4".to_owned()),
                (QueueId::new(511, 1), "9".to_owned())
            ]
        );
    }

    #[test]
    fn unexpected_shape_is_unknown() {
        let v = json!({"something": 1});
        assert_eq!(
            one(501, v.clone()),
            RealtimeEvent::Unknown {
                cmd: 501,
                sub_cmd: 0,
                json: v
            }
        );
    }

    #[test]
    fn receipts_and_clear_unread() {
        let ev = classify(
            522,
            0,
            json!({"more": 0, "delivereds": [{"msgId": "1", "seen": 1, "groupId": "g",
                    "deliveredUids": ["a", 2], "seenUids": [], "realMsgId": "5", "mSTs": 7}],
                   "groupSeens": [{"msgId": "1", "groupId": "g", "seenUids": ["a"]}]}),
        );
        let [
            RealtimeEvent::Batch(_),
            RealtimeEvent::Delivered(d),
            RealtimeEvent::Seen(s),
        ] = ev.as_slice()
        else {
            panic!("{ev:?}")
        };
        assert_eq!(d.delivered_uids, ["a", "2"]);
        assert_eq!(d.thread_id.as_deref(), Some("g"));
        assert!(d.seen);
        assert_eq!(d.m_sts, Some(7));
        assert_eq!(s.seen_uids, ["a"]);

        let RealtimeEvent::ClearUnread(c) = one(
            504,
            json!({"clearUnreads": [{"idTo": "g", "lastMsgId": "5", "lastCliMsgId": "6",
                "isGroup": 1, "type": 0, "sct": 1, "ts": "9"}]}),
        ) else {
            panic!()
        };
        assert_eq!(
            (c.thread, c.thread_id.as_deref()),
            (ThreadKind::Group, Some("g"))
        );
        assert_eq!(c.ts, Some(9));
    }

    #[test]
    fn receipts_user_empty_lists() {
        assert!(classify(502, 0, json!({"delivereds": [], "seens": []})).is_empty());
        let RealtimeEvent::Seen(s) = one(
            502,
            json!({"seens": [{"idTo": "u", "msgId": "5", "realMsgId": "6"}]}),
        ) else {
            panic!()
        };
        assert_eq!(s.thread_id.as_deref(), Some("u"));
        assert_eq!(s.real_msg_id.as_deref(), Some("6"));
    }

    #[test]
    fn controls_route_on_act_type() {
        let batch = json!({"syncId": "s", "idx": 2, "isLast": 1, "err": 0, "msgUrl": "https://f",
            "batchType": 1, "fromDevice": 1, "ik": "k", "reqId": "r", "ts": 5,
            "scopes": [{"partition": "group/1", "from": 1, "to": 9}]})
        .to_string();
        let ev = classify(
            601,
            0,
            json!({"controls": [
                {"actionId": "1", "controlId": "2", "content": {"act_type": "transfer_sync2",
                    "act": "upload_batch", "data": batch, "ts": 3}},
                {"content": {"act_type": "transfer_sync2", "act": "transfer_status",
                    "data": "{\"syncId\":\"s\",\"fromDevice\":1,\"status\":4}"}},
                {"content": {"act_type": "transfer_sync2", "act": "transfer_error",
                    "data": {"syncId": "s", "idx": 3, "errorCode": 701}}},
                {"content": {"act_type": "transfer_msg", "act": "transfer_after_login",
                    "data": "{\"temp_key\":\"t\",\"imei\":null,\"pc\":1}"}},
                {"content": {"act_type": "user_devices", "act": "update_user_devices", "data": {"devices": {}}}},
                {"content": {"act_type": "group", "act": "join", "data": "{\"groupId\":\"g\"}"}}
            ]}),
        );
        let kinds: Vec<&ControlKind> = ev
            .iter()
            .map(|e| match e {
                RealtimeEvent::Control(c) => &c.kind,
                other => panic!("{other:?}"),
            })
            .collect();
        let ControlKind::TransferSync2(Sync2Control::UploadBatch(u)) = kinds[0] else {
            panic!("{kinds:?}")
        };
        assert!(u.is_last);
        assert_eq!(u.idx, Some(2));
        assert_eq!(u.scopes[0].partition, "group/1");
        assert_eq!(u.msg_url.as_deref(), Some("https://f"));
        assert!(matches!(
            kinds[1],
            ControlKind::TransferSync2(Sync2Control::Status(TransferStatus {
                status: Some(4),
                ..
            }))
        ));
        assert!(matches!(
            kinds[2],
            ControlKind::TransferSync2(Sync2Control::Error(UploadBatch { err: 701, .. }))
        ));
        assert!(
            matches!(kinds[3], ControlKind::TransferMsg(t) if t.temp_key == "t" && t.imei.is_none() && t.pc == Some(1))
        );
        assert!(matches!(kinds[4], ControlKind::UserDevices(_)));
        assert_eq!(kinds[5], &ControlKind::Other);
        let RealtimeEvent::Control(c) = &ev[0] else {
            panic!()
        };
        assert_eq!(
            (c.action_id.as_deref(), c.control_id.as_deref(), c.ts),
            (Some("1"), Some("2"), Some(3))
        );
        let RealtimeEvent::Control(c) = &ev[5] else {
            panic!()
        };
        assert_eq!(c.data, json!({"groupId": "g"}));
    }

    #[test]
    fn typing_and_other_action() {
        let ev = classify(
            602,
            0,
            json!({"actions": [
                {"act_type": "typing", "act": "gtyping", "data": "\"uid\":\"1\",\"gid\":\"g\",\"ts\":\"5\",\"isPC\":1"},
                {"act_type": "typing", "act": "typing", "data": {"uid": "2", "ts": 6, "isPC": 0}},
                {"act_type": "other", "act": "x", "data": "1"}
            ]}),
        );
        let [
            RealtimeEvent::Typing(g),
            RealtimeEvent::Typing(u),
            RealtimeEvent::Action(a),
        ] = ev.as_slice()
        else {
            panic!("{ev:?}")
        };
        assert_eq!(
            (g.thread, g.thread_id.as_str(), g.is_pc),
            (ThreadKind::Group, "g", true)
        );
        assert_eq!((u.thread_id.as_str(), u.ts, u.is_pc), ("2", Some(6), false));
        assert_eq!(a.act_type, "other");
    }

    #[test]
    fn file_sending_and_online_status_actions() {
        let fdata = |act: i64, ftype: i64| {
            json!({"act": act, "fType": ftype, "clientId": "c1"}).to_string()
        };
        let ev = classify(
            602,
            0,
            json!({"actions": [
                {"act_type": "fsending", "act": "gsending",
                 "data": format!("\"uid\":\"1\",\"gid\":\"g\",\"ts\":\"5\",\"fdata\":{}",
                                 serde_json::to_string(&fdata(1, 2)).unwrap())},
                {"act_type": "fsending", "act": "sending",
                 "data": {"uid": "2", "ts": 6, "fdata": fdata(2, 1)}},
                {"act_type": "fsending", "act": "sending",
                 "data": {"uid": "2", "ts": 6, "fdata": fdata(3, 1)}},
                {"act_type": "profile", "act": "online_status",
                 "data": "{\"uid\":\"3\",\"lastOnline\":1700000000000}"},
                {"act_type": "profile", "act": "online_status", "data": "{\"uid\":\"4\"}"}
            ]}),
        );
        let [
            RealtimeEvent::Typing(g),
            RealtimeEvent::Typing(u),
            RealtimeEvent::Typing(o),
            RealtimeEvent::OnlineStatus(s),
            RealtimeEvent::Action(bad),
        ] = ev.as_slice()
        else {
            panic!("{ev:?}")
        };
        assert_eq!(g.thread, ThreadKind::Group);
        assert_eq!(
            g.activity,
            TypingActivity::SendingFile {
                folder: true,
                client_id: Some("c1".into())
            }
        );
        assert_eq!(
            u.activity,
            TypingActivity::FileCancelled {
                client_id: Some("c1".into())
            }
        );
        assert_eq!(o.activity, TypingActivity::Other);
        assert_eq!((s.uid.as_str(), s.last_online), ("3", 1_700_000_000_000));
        // No `lastOnline`: the bundle ignores it too.
        assert_eq!(bad.act, "online_status");
    }

    #[test]
    fn online_status_control_and_1_1_delivered_thread_id() {
        let ev = classify(
            601,
            0,
            json!({"controls": [{"content": {"act_type": "profile", "act": "online_status",
                                 "data": {"uid": "9", "lastOnline": 5}}}]}),
        );
        assert!(matches!(&ev[..], [RealtimeEvent::OnlineStatus(s)] if s.uid == "9"));
        let ev = classify(
            502,
            0,
            json!({"delivereds": [{"msgId": "1", "seen": 1, "threadId": "77",
                                   "deliveredUids": ["88"], "seenUids": ["77"]}]}),
        );
        assert!(
            matches!(&ev[..], [RealtimeEvent::Delivered(d)] if d.thread_id.as_deref() == Some("77") && d.seen)
        );
    }

    #[test]
    fn reactions() {
        let content = json!({"rMsg": [{"gMsgID": "10", "cMsgID": "11", "msgType": 1}],
                             "rIcon": "/-heart", "rType": 5, "source": 6})
        .to_string();
        let ev = classify(
            612,
            0,
            json!({"reacts": [], "reactGroups": [
                {"msgId": "1", "uidFrom": "0", "idTo": "g", "content": content, "ts": "3"}
            ]}),
        );
        let [RealtimeEvent::Reaction(r)] = ev.as_slice() else {
            panic!("{ev:?}")
        };
        assert_eq!(r.thread, ThreadKind::Group);
        assert!(r.is_self);
        assert_eq!(r.icon, "/-heart");
        assert_eq!(r.r_type, Some(5));
        assert_eq!(r.targets[0].global_msg_id.as_deref(), Some("10"));
        assert!(r.raw["content"].is_object());
    }

    #[test]
    fn interactive_files_and_cloud() {
        let RealtimeEvent::InteractiveFile(f) = one(
            537,
            json!({"hasMore": 1, "reqId": "r", "actions": [{"id": 1, "threadId": "t",
                "destType": 1, "clientmsgId": 5, "platform": 2, "deviceId": "d",
                "fromUid": "u", "createdActionTime": 9}]}),
        ) else {
            panic!()
        };
        assert!(f.has_more);
        assert_eq!(f.client_msg_id.as_deref(), Some("5"));
        let RealtimeEvent::CloudNeedVerify(c) = one(
            621,
            json!({"error_code": 0, "error_message": "",
                "data": "{\"mycloudMedia\":{\"pageSize\":1}}"}),
        ) else {
            panic!()
        };
        assert_eq!(c.data["mycloudMedia"]["pageSize"], 1);
    }

    #[test]
    fn decode_frame_errors() {
        let f = Frame::new(
            501,
            0,
            b"{\"error_code\":-1,\"error_message\":\"no\"}".to_vec(),
        );
        assert!(matches!(
            decode_events(&f, None).as_slice(),
            [RealtimeEvent::FrameError { cmd: Some(501), .. }]
        ));
        let f = Frame::new(501, 0, br#"{"encrypt":2,"data":"AAAA"}"#.to_vec());
        assert!(matches!(
            decode_events(&f, None).as_slice(),
            [RealtimeEvent::FrameError { .. }]
        ));
        // Inner envelope error.
        let inner = json!({"error_code": 5, "error_message": "x", "data": {}}).to_string();
        let f = Frame::json(
            501,
            0,
            &json!({"error_code": 0, "encrypt": 0, "data": inner}),
        )
        .unwrap();
        assert!(matches!(
            decode_events(&f, None).as_slice(),
            [RealtimeEvent::FrameError { error, .. }] if error.contains('5')
        ));
    }

    #[test]
    fn plain_string_data_is_parsed() {
        let inner = json!({"error_code": 0, "error_message": "",
            "data": {"msgs": [{"msgId": "1", "uidFrom": "2", "idTo": "0", "content": "a"}]}});
        let f = Frame::json(
            501,
            0,
            &json!({"error_code": 0, "encrypt": 0, "data": inner.to_string()}),
        )
        .unwrap();
        assert!(matches!(
            decode_events(&f, None).as_slice(),
            [RealtimeEvent::Message(_)]
        ));
    }
}
