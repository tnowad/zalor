//! Zalo realtime websocket (`zpw_ws`) client.
//!
//! [`RealtimeClient`] opens `zpw_ws[i]?zpw_ver=..&zpw_type=..&t=<ms>` with the
//! session cookie, waits for the cmd 1 (`AUTHEN`) frame and keeps its AES-GCM
//! key, pings with cmd 2/1 right away and then every `ping_interval`, pulls
//! the message and control queues that AUTHEN lists (tracking each queue's
//! `lastId` in a [`QueueStore`], so a reconnect resumes where it left off),
//! and reconnects when the socket drops, the server closes it, or pongs stop
//! coming back. Reconnects follow the official schedule ([`RetryPolicy`]:
//! 2/3/5/8 s, then Fibonacci up to 60 s, with noise) and move to the next
//! `zpw_ws` endpoint after repeated endpoint failures. Only cmd 3000 (another
//! session took over) ends it. [`RealtimeEvent::connection_status`] gives the
//! typed [`ConnectionStatus`]; [`RealtimeHandle::reconnect_now`] skips the
//! wait (after a resume, see [`ResumeDetector`]). Frames are decoded with
//! [`zalo_proto::ws`] into [`RealtimeEvent`]s; [`RealtimeHandle::request`]
//! sends a request and resolves on the answer with the same `reqId`.
//!
//! The client takes only plain inputs ([`RealtimeConfig`]); wiring it to a
//! `zalo-client` session is the caller's job. The transport is behind
//! [`Connector`]/[`Socket`] so tests can run without a network.
//!
//! Wire behaviour comes from the Zalo Web capture
//! `docs/re/capture-2026-12-06-web-1-ws.md`, `docs/re/pc-network.md` §3,
//! `docs/re/sync-v2-flow.md` (590/591/592) and `docs/re/prior-art.md` §4.
//! Which event shapes are verified by the capture and which still come from
//! zca-js is listed in [`event`].

mod client;
mod config;
mod delivery;
pub mod event;
mod queue;
mod socket;
mod supervisor;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tungstenite;

pub use client::{
    ConfigError, RealtimeClient, RealtimeHandle, RequestError, SendError, wraps_in_data,
};
pub use config::{DEFAULT_ORIGIN, DEFAULT_PING_INTERVAL, RealtimeConfig};
pub use delivery::{Checkpoint, EventReceiver};
pub use event::{
    AuthInfo, ChatMessage, ClearUnreadEvent, CloudEvent, ControlEvent, ControlKind, DeliveredEvent,
    DisconnectReason, E2eeSessionEvent, InteractiveFileEvent, OnlineStatusEvent, ParamsExt,
    QueueBatch, QueueStatus, ReactionEvent, ReactionTarget, RealtimeEvent, SeenEvent, Sync2Control,
    SyncScope, TerminalReason, ThreadKind, TransferMsg, TransferStatus, TypingActivity,
    TypingEvent, UndoEvent, UploadBatch, classify, decode_events,
};
pub use queue::{MemoryQueueStore, QueueStore};
pub use socket::{CloseFrame, ConnectRequest, Connector, Socket, SocketError, WsMessage};
pub use supervisor::{
    ConnectionStatus, ResumeDetector, RetryPolicy, SessionCheck, SessionVerdict, set_offline,
};
pub use tungstenite::{TungsteniteConnector, TungsteniteSocket};
pub use zalo_proto::Frame;
pub use zalo_proto::ws::QueueId;
