//! Zalo realtime websocket (`zpw_ws`) client.
//!
//! [`RealtimeClient`] opens `zpw_ws[i]?zpw_ver=..&zpw_type=..&t=<ms>` with the
//! session cookie, waits for the cmd 1 (`AUTHEN`) frame and keeps its AES-GCM
//! key, pings with cmd 2/1 right away and then every `ping_interval`, pulls
//! the message and control queues that AUTHEN lists (tracking each queue's
//! `lastId` in a [`QueueStore`]), and reconnects (with backoff and host
//! rotation) when a pong does not come back within 5 s or the socket drops.
//! cmd 3000 (another session took over) ends it. Frames are decoded with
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
pub mod event;
mod queue;
mod socket;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod tungstenite;

pub use client::{
    ConfigError, RealtimeClient, RealtimeHandle, RequestError, SendError, wraps_in_data,
};
pub use config::{Backoff, DEFAULT_ORIGIN, DEFAULT_PING_INTERVAL, RealtimeConfig};
pub use event::{
    AuthInfo, ChatMessage, ClearUnreadEvent, CloudEvent, ControlEvent, ControlKind, DeliveredEvent,
    DisconnectReason, E2eeSessionEvent, InteractiveFileEvent, ParamsExt, QueueBatch, QueueStatus,
    ReactionEvent, ReactionTarget, RealtimeEvent, SeenEvent, Sync2Control, SyncScope,
    TerminalReason, ThreadKind, TransferMsg, TransferStatus, TypingEvent, UndoEvent, UploadBatch,
    classify, decode_events,
};
pub use queue::{MemoryQueueStore, QueueStore};
pub use socket::{CloseFrame, ConnectRequest, Connector, Socket, SocketError, WsMessage};
pub use tungstenite::{TungsteniteConnector, TungsteniteSocket};
pub use zalo_proto::Frame;
pub use zalo_proto::ws::QueueId;
