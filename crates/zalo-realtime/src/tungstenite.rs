//! [`Connector`] over tokio-tungstenite with rustls (ring, webpki roots).

use std::sync::Arc;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::CloseFrame as TCloseFrame;
use tokio_tungstenite::tungstenite::{Error as TError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::socket::{CloseFrame, ConnectRequest, Connector, Socket, SocketError, WsMessage};

/// Real network connector.
#[derive(Clone)]
pub struct TungsteniteConnector {
    tls: Arc<rustls::ClientConfig>,
}

impl std::fmt::Debug for TungsteniteConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TungsteniteConnector")
            .finish_non_exhaustive()
    }
}

impl Default for TungsteniteConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl TungsteniteConnector {
    /// rustls with the Mozilla (webpki) root store and the process-default
    /// crypto provider. If none is installed, rustls picks the one enabled by
    /// its crate features (this crate enables `ring`); if several are enabled
    /// and none is installed, rustls panics, so install one at startup or use
    /// [`Self::with_tls_config`].
    pub fn new() -> Self {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let tls = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        Self { tls: Arc::new(tls) }
    }

    /// Use a caller-built TLS config.
    pub fn with_tls_config(tls: Arc<rustls::ClientConfig>) -> Self {
        Self { tls }
    }
}

/// Socket returned by [`TungsteniteConnector`].
#[derive(Debug)]
pub struct TungsteniteSocket(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Connector for TungsteniteConnector {
    type Socket = TungsteniteSocket;

    async fn connect(&self, request: &ConnectRequest) -> Result<TungsteniteSocket, SocketError> {
        let mut req = request
            .url
            .as_str()
            .into_client_request()
            .map_err(SocketError::other)?;
        for (name, value) in &request.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(SocketError::other)?;
            let value = HeaderValue::from_str(value).map_err(SocketError::other)?;
            req.headers_mut().insert(name, value);
        }
        let connector = tokio_tungstenite::Connector::Rustls(self.tls.clone());
        match tokio_tungstenite::connect_async_tls_with_config(req, None, true, Some(connector))
            .await
        {
            Ok((ws, _resp)) => Ok(TungsteniteSocket(ws)),
            Err(TError::Http(resp)) => Err(SocketError::HttpStatus(resp.status().as_u16())),
            Err(e) => Err(SocketError::other(e)),
        }
    }
}

impl Socket for TungsteniteSocket {
    async fn send(&mut self, msg: WsMessage) -> Result<(), SocketError> {
        let msg = match msg {
            WsMessage::Binary(b) => Message::Binary(b.into()),
            WsMessage::Text(t) => Message::Text(t.into()),
            WsMessage::Close(c) => Message::Close(c.map(|c| TCloseFrame {
                code: c.code.into(),
                reason: c.reason.into(),
            })),
        };
        self.0.send(msg).await.map_err(SocketError::other)
    }

    async fn recv(&mut self) -> Option<Result<WsMessage, SocketError>> {
        loop {
            // `StreamExt::next` on a WebSocketStream is cancel-safe. Pings are
            // answered by tungstenite itself on the next read or write.
            let msg = match self.0.next().await? {
                Ok(m) => m,
                Err(TError::ConnectionClosed | TError::AlreadyClosed) => return None,
                Err(e) => return Some(Err(SocketError::other(e))),
            };
            return Some(Ok(match msg {
                Message::Binary(b) => WsMessage::Binary(b.into()),
                Message::Text(t) => WsMessage::Text(t.as_str().to_owned()),
                Message::Close(c) => WsMessage::Close(c.map(|c| CloseFrame {
                    code: c.code.into(),
                    reason: c.reason.as_str().to_owned(),
                })),
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            }));
        }
    }
}
