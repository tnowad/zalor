//! Sync V2: "sync messages from phone".
//!
//! The phone holds the message history; the server keeps none for 1-1 chats and hides most
//! group history (`getrecentv2` answers `isFiltered 1`). Zalo PC and Web ask the phone for it
//! over the realtime websocket, and the phone uploads encrypted batch files that only this
//! client can open. The flow, with what is verified and what is inferred, is in
//! `docs/re/sync-v2-flow.md`. In short:
//!
//! 1. cmd 590 `{syncId, ik, ek, req:{type, queries}}` (one request per "session"); the answer
//!    `{reqId, err, ts}` only says the server took it.
//! 2. cmd 601 controls `transfer_sync2`: `transfer_status` (the phone's state: 3 = the user must
//!    confirm on the phone, 4/5 = confirmed, 6..10 = refused) and `upload_batch` (one file per
//!    `idx`, the last one has `isLast`).
//! 3. Each `msgUrl` file is `[u32 LE len][chunk]...`. Chunks of the `batchType 2` file are
//!    metadata ciphers that give the session key; the others are message ciphers. Plaintexts
//!    are zstd + `Sync2.*.SyncChunk` protobufs ([`zalo_sync::history`]).
//! 4. cmd 591 `{syncId, toDevice, reason}` closes the session (there is no per-batch ack).
//! 5. Ids in the payload are "global" (noised); `/api/gid/decrypt` maps them to uids and group
//!    ids.
//!
//! One run ([`SyncRun`]) asks for the conversation list first, then for the messages of up to
//! 30 conversations per request, resolves the ids and returns a [`SyncResult`]. The crypto is
//! [`zalo_sync`]; the websocket, HTTP and id calls go through [`SyncIo`] so tests can fake them
//! ([`LiveSyncIo`] is the real one). [`HistoryStore`] keeps the result on disk and
//! [`to_group_msg`] turns a synced message into the [`GroupMsg`] shape the apps already show.
//!
//! Logs (`log` target `zalo_client::sync2`, debug level) name commands, `syncId` prefixes,
//! statuses, batch indices, sizes and URL hosts; never keys, `tempKey`, URL queries or text.
//!
//! [`GroupMsg`]: crate::api::GroupMsg

mod convert;
mod identity;
mod run;
mod session;
mod store;
mod wire;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use serde_json::Value;
use thiserror::Error;
use zalo_realtime::{RealtimeHandle, RequestError};

use crate::SessionCodec;
use crate::api::DecryptGlobalIds;
use crate::http::{ApiClient, Transport};

pub use convert::{
    RECALLED_MSG_TYPE, RECALLED_TEXT, apply_recalls, is_own, merge_synced_rows, msg_type_name,
    to_group_msg,
};
pub use identity::{IDENTITY_FILE, SyncIdentity};
pub use run::{BatchFailure, SyncResult, SyncRun, SyncedConversation, SyncedMessage};
pub use store::{HISTORY_DIR, HistoryStore, Listed, StoredConversation, plain_path};
pub use zalo_sync::chunks::{SyncDeviceStatus, batch_error_name};

/// What a sync needs from the outside: the websocket request channel, file downloads and the
/// global-id lookup.
pub trait SyncIo: Send + Sync {
    /// A websocket request (`subCmd 0`), answered by the frame with the same `reqId`. Returns
    /// the answer's `data` (`{reqId, err, ts}` for 590/591).
    fn request(
        &self,
        cmd: u16,
        body: Value,
        timeout: Duration,
    ) -> impl Future<Output = Result<Value, RequestError>> + Send;

    /// The bytes of an uploaded batch file (`msgUrl`). One attempt; the caller retries.
    fn download(
        &self,
        url: &str,
        timeout: Duration,
    ) -> impl Future<Output = Result<Vec<u8>, SyncError>> + Send;

    /// Global ids to uids or group ids (at most 50 per call). Unknown ids are left out.
    fn resolve_ids(
        &self,
        global_ids: &[String],
    ) -> impl Future<Output = Result<BTreeMap<String, String>, SyncError>> + Send;
}

/// [`SyncIo`] over a running realtime connection and the session's HTTP client.
pub struct LiveSyncIo<'a, T> {
    pub realtime: &'a RealtimeHandle,
    pub api: &'a ApiClient<T>,
    pub codec: &'a SessionCodec,
}

impl<T: Transport> SyncIo for LiveSyncIo<'_, T> {
    async fn request(
        &self,
        cmd: u16,
        body: Value,
        timeout: Duration,
    ) -> Result<Value, RequestError> {
        self.realtime
            .request_with_timeout(cmd, 0, body, timeout)
            .await
    }

    async fn download(&self, url: &str, timeout: Duration) -> Result<Vec<u8>, SyncError> {
        let parsed =
            url::Url::parse(url).map_err(|e| SyncError::Download(format!("bad msgUrl: {e}")))?;
        let host = parsed.host_str().unwrap_or("?").to_owned();
        let (status, body) = self
            .api
            .transport()
            .get_bytes(parsed, timeout)
            .await
            .map_err(|e| SyncError::Download(format!("{host}: {e}")))?;
        log::debug!(
            "sync2: download from {host}: HTTP {status}, {} bytes",
            body.len()
        );
        match status {
            200..=299 => Ok(body),
            404 => Err(SyncError::Download(format!("{host}: HTTP 404 (expired?)"))),
            s => Err(SyncError::Download(format!("{host}: HTTP {s}"))),
        }
    }

    async fn resolve_ids(
        &self,
        global_ids: &[String],
    ) -> Result<BTreeMap<String, String>, SyncError> {
        let call = DecryptGlobalIds {
            global_uids: global_ids.to_vec(),
        };
        let resp = self
            .api
            .call_api(&call, self.codec)
            .await
            .map_err(|e| SyncError::Ids(e.to_string()))?;
        Ok(resp
            .data
            .into_iter()
            .map(|(k, v)| (k, v.0))
            .filter(|(_, v)| !v.is_empty() && v != "0")
            .collect())
    }
}

/// Knobs of a run. The defaults follow zca-js (120 s to confirm, 30 s between batches), which
/// are safer than the official 10 s defaults until the server's remote config is captured.
#[derive(Clone)]
pub struct SyncOptions {
    /// Only data newer than this (milliseconds since the epoch).
    pub from_ms: u64,
    /// `false`: the conversation list only.
    pub messages: bool,
    /// The label the phone shows. Zalo PC sends the OS host name.
    pub device_name: String,
    /// One-time key from a `transfer_msg` control (login "sync messages" on the phone). Sent in
    /// the first request only; the phone is expected to skip its prompt (unverified).
    pub temp_key: Option<String>,
    /// How long the user has to confirm on the phone (and how long a silent phone is waited
    /// for after the request).
    pub confirm_timeout: Duration,
    /// Longest gap between two batches once the phone has confirmed.
    pub batch_timeout: Duration,
    /// How long an idle phone (app in background) is waited for after a wake-up (592).
    pub wakeup_timeout: Duration,
    /// Timeout of each 590/591/592 request.
    pub request_timeout: Duration,
    /// Per-file download timeout (the official client uses 60 s, 3 attempts).
    pub download_timeout: Duration,
    pub download_attempts: u32,
    pub download_retry_delay: Duration,
    /// `req.batchSize` (the official `transferBatchSize`).
    pub batch_size: u32,
    /// Conversations per message request (Zalo Web never sends more than 30).
    pub max_partitions: usize,
    /// `req.priority` of the conversation request (zca-js `High`).
    pub conversation_priority: i64,
    /// `req.priority` of message requests (zca-js `Low`).
    pub message_priority: i64,
}

zalo_redact::redacted_debug!(struct SyncOptions { from_ms, messages, download_attempts, batch_size, max_partitions, conversation_priority, message_priority });

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            from_ms: 0,
            messages: true,
            device_name: "zalor".to_owned(),
            temp_key: None,
            confirm_timeout: Duration::from_mins(2),
            batch_timeout: Duration::from_secs(30),
            wakeup_timeout: Duration::from_mins(3),
            request_timeout: Duration::from_secs(10),
            download_timeout: Duration::from_mins(1),
            download_attempts: 3,
            download_retry_delay: Duration::from_secs(1),
            batch_size: 2000,
            max_partitions: 30,
            conversation_priority: 0,
            message_priority: 2,
        }
    }
}

impl SyncOptions {
    /// Data from the last `days` days (`from_ms` = now - days).
    pub fn last_days(days: u32, now_ms: u64) -> Self {
        Self {
            from_ms: now_ms.saturating_sub(u64::from(days) * 86_400_000),
            ..Self::default()
        }
    }
}

/// The two kinds of request (`req.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    /// `"conversation"`: the conversation list.
    Conversations,
    /// `"message"`: the messages of some conversations.
    Messages,
}

impl RequestKind {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Conversations => "conversation",
            Self::Messages => "message",
        }
    }
}

/// Which wait ran out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutKind {
    /// No answer, or no confirmation, from the phone (official `ConnectTimeout`, 1200).
    Confirm,
    /// The phone stopped sending batches (`BatchTimeout`, 1400).
    Batch,
    /// The phone stayed in the background after a wake-up (`WakeupTimeout`, 1300).
    WakeUp,
}

/// Progress of a run, for the UI.
#[derive(Clone, PartialEq, Eq)]
pub enum SyncEvent {
    /// Sessions left over from an earlier run were closed (cmd 591 reason 3).
    CleanedUp { sessions: usize },
    /// The server accepted a request; the phone has been asked.
    Requested {
        kind: RequestKind,
        index: u32,
        partitions: usize,
    },
    /// The phone reported its state.
    Phone(SyncDeviceStatus),
    /// The phone shows a prompt: the user has to confirm the sync in the Zalo app.
    ApprovalNeeded,
    /// The phone app is in the background; the server was asked to wake it (cmd 592).
    WakeUpSent,
    /// A batch was announced (`failed`: the phone could not produce it).
    Batch {
        kind: RequestKind,
        idx: i64,
        received: usize,
        total: Option<i64>,
        failed: bool,
    },
    /// Batch files are being downloaded and decrypted.
    Downloading {
        kind: RequestKind,
        done: usize,
        total: usize,
    },
    /// The conversation list arrived.
    ConversationsListed { total: usize },
    /// Messages of `done` of `total` conversations arrived.
    MessagesProgress {
        done: usize,
        total: usize,
        messages: usize,
    },
    /// Global ids are being resolved to uids and group ids.
    ResolvingIds { count: usize },
    /// The run is over.
    Finished {
        conversations: usize,
        messages: usize,
        failures: usize,
    },
}

zalo_redact::redacted_debug!(
    enum SyncEvent {
        CleanedUp,
        Requested,
        Phone,
        ApprovalNeeded,
        WakeUpSent,
        Batch,
        Downloading,
        ConversationsListed,
        MessagesProgress,
        ResolvingIds,
        Finished,
    }
);

impl SyncEvent {
    /// A one-line description for progress output.
    pub fn describe(&self) -> String {
        match self {
            Self::CleanedUp { sessions } => {
                format!("Closed {sessions} unfinished sync session(s) from an earlier run.")
            }
            Self::Requested {
                kind: RequestKind::Conversations,
                ..
            } => "Asked the phone for the conversation list. Keep Zalo open on the phone.".into(),
            Self::Requested {
                kind: RequestKind::Messages,
                index,
                partitions,
            } => format!("Asked the phone for the messages of {partitions} conversation(s) (request {index})."),
            Self::Phone(status) => format!("Phone: {}", status_text(*status)),
            Self::ApprovalNeeded => "ACTION NEEDED: open Zalo on your phone and confirm the request to sync \
                 messages to this computer."
                .into(),
            Self::WakeUpSent => {
                "The Zalo app on the phone is in the background; asked it to wake up. Open Zalo on the phone."
                    .into()
            }
            Self::Batch {
                idx,
                received,
                total,
                failed,
                ..
            } => {
                let total = total.map_or_else(|| "?".to_owned(), |t| t.to_string());
                let failed = if *failed { " (failed on the phone)" } else { "" };
                format!("Received batch {idx} ({received}/{total}){failed}.")
            }
            Self::Downloading { done, total, .. } => format!("Downloading and decrypting {done}/{total} file(s)."),
            Self::ConversationsListed { total } => format!("The phone listed {total} conversation(s)."),
            Self::MessagesProgress {
                done,
                total,
                messages,
            } => format!("Messages: {done}/{total} conversation(s), {messages} message(s) so far."),
            Self::ResolvingIds { count } => format!("Resolving {count} id(s)."),
            Self::Finished {
                conversations,
                messages,
                failures,
            } => format!(
                "Done: {messages} message(s) in {conversations} conversation(s){}.",
                if *failures > 0 {
                    format!(", {failures} part(s) failed on the phone")
                } else {
                    String::new()
                }
            ),
        }
    }
}

/// The phone's state in words.
pub fn status_text(status: SyncDeviceStatus) -> &'static str {
    match status {
        SyncDeviceStatus::Active => "active",
        SyncDeviceStatus::Idle => "app in the background",
        SyncDeviceStatus::WaitingConfirm => "waiting for you to confirm",
        SyncDeviceStatus::Confirmed => "confirmed",
        SyncDeviceStatus::BypassConfirmed => "confirmed (no prompt needed)",
        SyncDeviceStatus::UserReject => "the request was rejected on the phone",
        SyncDeviceStatus::UserCancel => "the sync was cancelled on the phone",
        SyncDeviceStatus::Busy => "the phone is busy syncing with another device",
        SyncDeviceStatus::LowStorage => "the phone does not have enough storage",
        SyncDeviceStatus::Logout => "Zalo is logged out on the phone",
    }
}

/// Why a run failed.
#[derive(Debug, Error)]
pub enum SyncError {
    /// 590 answered `211` (`ClientNotSupport`).
    #[error("the server does not accept sync requests from this client (code 211)")]
    NotSupported,
    /// 590 answered another non-zero code.
    #[error("the server refused the sync request (code {0})")]
    Refused(i64),
    #[error("websocket request failed: {0}")]
    Request(#[from] RequestError),
    /// The phone ended the session (statuses 6..10).
    #[error("{}", status_text(*.0))]
    Phone(SyncDeviceStatus),
    #[error("{}", match .0 {
        TimeoutKind::Confirm => "the phone did not answer or the request was not confirmed in time; \
            make sure the phone is online with Zalo open",
        TimeoutKind::Batch => "the phone stopped sending data",
        TimeoutKind::WakeUp => "the Zalo app on the phone did not come back from the background in time",
    })]
    Timeout(TimeoutKind),
    /// The realtime connection went away (no more control events).
    #[error("the realtime connection closed during the sync")]
    ControlsClosed,
    #[error("downloading sync data failed: {0}")]
    Download(String),
    /// Message batches arrived but no metadata batch could be decrypted.
    #[error("the phone did not send the keys for its sync data")]
    MissingSessionKeys,
    #[error("decrypting sync data failed: {0}")]
    Crypto(String),
    #[error("decoding sync data failed: {0}")]
    Decode(String),
    #[error("resolving ids failed: {0}")]
    Ids(String),
    #[error("the sync was cancelled")]
    Cancelled,
}

/// The `transfer_sync2` control in a realtime event, for [`SyncRun::controls`].
pub fn sync_control(event: &zalo_realtime::RealtimeEvent) -> Option<zalo_realtime::Sync2Control> {
    match event {
        zalo_realtime::RealtimeEvent::Control(c) | zalo_realtime::RealtimeEvent::Action(c) => {
            match &c.kind {
                zalo_realtime::ControlKind::TransferSync2(s) => Some(s.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// How old a `transfer_msg` control may be for its `temp_key` to be used.
pub const TEMP_KEY_MAX_AGE_MS: i64 = 10 * 60 * 1000;

/// The one-time `temp_key` of a `transfer_msg` control ("sync messages" accepted on the phone at
/// login), when it is for this device (`imei` absent or equal to `imei`) and at most
/// [`TEMP_KEY_MAX_AGE_MS`] old (when it has a `ts`). The official client applies the same three
/// checks (`isTransferAfterLoginControlEvent`); the age limit is ours.
pub fn temp_key(event: &zalo_realtime::RealtimeEvent, imei: &str, now_ms: i64) -> Option<String> {
    let (zalo_realtime::RealtimeEvent::Control(c) | zalo_realtime::RealtimeEvent::Action(c)) =
        event
    else {
        return None;
    };
    let zalo_realtime::ControlKind::TransferMsg(t) = &c.kind else {
        return None;
    };
    let for_us = t.imei.as_deref().is_none_or(|i| i.is_empty() || i == imei);
    let fresh =
        c.ts.is_none_or(|ts| now_ms.saturating_sub(ts) <= TEMP_KEY_MAX_AGE_MS);
    log::debug!(
        "sync2: transfer_msg control (act {}): for this device {for_us}, fresh {fresh}",
        t.act
    );
    (for_us && fresh && !t.temp_key.is_empty()).then(|| t.temp_key.clone())
}
