//! Transport abstraction, so the event loop can run against a real websocket
//! ([`crate::TungsteniteConnector`]) or an in-memory fake in tests.

use std::future::Future;

/// A websocket message as the event loop sees it. Transport-level ping/pong
/// is handled inside the [`Socket`] implementation.
#[derive(Clone, PartialEq, Eq)]
pub enum WsMessage {
    Binary(Vec<u8>),
    Text(String),
    Close(Option<CloseFrame>),
}

zalo_redact::redacted_debug!(
    enum WsMessage {
        Binary,
        Text,
        Close,
    }
);

/// Websocket close code and reason.
#[derive(Clone, PartialEq, Eq)]
pub struct CloseFrame {
    pub code: u16,
    pub reason: String,
}

zalo_redact::redacted_debug!(
    struct CloseFrame {}
);

/// What the client asks a [`Connector`] to open.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectRequest {
    /// Full URL including `zpw_ver`, `zpw_type` and `t`.
    pub url: String,
    /// Extra handshake headers (`Cookie`, `User-Agent`, `Origin`).
    pub headers: Vec<(String, String)>,
}

zalo_redact::redacted_debug!(
    struct ConnectRequest {}
);

/// Transport failure.
#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    /// The HTTP upgrade was answered with a non-101 status.
    #[error("websocket handshake rejected with HTTP {0}")]
    HttpStatus(u16),
    #[error(transparent)]
    Other(Box<dyn std::error::Error + Send + Sync>),
}

impl SocketError {
    pub fn other(err: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Other(err.into())
    }
}

/// Opens sockets.
pub trait Connector: Send + Sync + 'static {
    type Socket: Socket;

    fn connect(
        &self,
        request: &ConnectRequest,
    ) -> impl Future<Output = Result<Self::Socket, SocketError>> + Send;
}

/// One open websocket.
pub trait Socket: Send + 'static {
    fn send(&mut self, msg: WsMessage) -> impl Future<Output = Result<(), SocketError>> + Send;

    /// Next message; `None` when the stream has ended. Must be cancel-safe:
    /// the event loop polls it inside `tokio::select!`.
    fn recv(&mut self) -> impl Future<Output = Option<Result<WsMessage, SocketError>>> + Send;
}
