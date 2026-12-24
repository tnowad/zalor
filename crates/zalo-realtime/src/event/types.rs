//! The events and their payloads.

use super::int;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use zalo_proto::ws::QueueId;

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

    /// Everything a frame with queue cursors brought is before this: commit it
    /// once that is saved.
    Checkpoint(crate::delivery::Checkpoint),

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
        Checkpoint,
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
    /// The consumer fell too far behind while an answer was waited for (see
    /// [`crate::EventReceiver`]). Reconnects once it has caught up and pulls
    /// from the saved cursors.
    Backlog,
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
