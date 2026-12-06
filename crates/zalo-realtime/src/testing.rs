//! An in-memory [`Connector`] and server-side frame builders, so code built on
//! [`crate::RealtimeClient`] can be tested without a network (feature
//! `testing`).
//!
//! [`fake_connector`] returns a connector to hand to
//! [`crate::RealtimeClient::with_connector`] and a [`FakeServer`] that
//! receives each connection as a [`ServerConn`]. Server frames use encrypt 0
//! (the inner envelope as a JSON string, as captured), so no compression or
//! cipher is involved; the handshake carries a fixed key.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::sync::mpsc;
use zalo_proto::Frame;

use crate::socket::{CloseFrame, ConnectRequest, Connector, Socket, SocketError, WsMessage};

/// base64 of 16 bytes of `7`: the AES-GCM key the fake handshake hands out.
pub const TEST_KEY_B64: &str = "BwcHBwcHBwcHBwcHBwcHBw==";

/// The client end: opens sockets that the [`FakeServer`] accepts.
#[derive(Clone)]
pub struct FakeConnector {
    accepted: mpsc::UnboundedSender<ServerConn>,
    /// HTTP statuses to refuse the next connects with, consumed first.
    refuse: Arc<Mutex<Vec<u16>>>,
}

/// The server end: one [`ServerConn`] per accepted connection.
pub struct FakeServer {
    accepted: mpsc::UnboundedReceiver<ServerConn>,
    refuse: Arc<Mutex<Vec<u16>>>,
}

/// A connected pair.
pub fn fake_connector() -> (FakeConnector, FakeServer) {
    let (tx, rx) = mpsc::unbounded_channel();
    let refuse = Arc::new(Mutex::new(Vec::new()));
    (
        FakeConnector {
            accepted: tx,
            refuse: refuse.clone(),
        },
        FakeServer {
            accepted: rx,
            refuse,
        },
    )
}

impl FakeServer {
    /// The next accepted connection; `None` once every connector is dropped.
    pub async fn accept(&mut self) -> Option<ServerConn> {
        self.accepted.recv().await
    }

    /// Refuse the next connect attempt with HTTP `status`.
    pub fn refuse_next(&self, status: u16) {
        self.refuse
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(status);
    }

    /// Accept a connection, send a handshake listing no queues and answer the
    /// client's first ping.
    pub async fn connected(&mut self) -> Option<ServerConn> {
        let mut conn = self.accept().await?;
        conn.send(&handshake(
            &json!({"qCmds": [], "ctrl_qCmds": [], "bk_cmds": {}}),
        ));
        conn.answer_ping().await?;
        Some(conn)
    }
}

/// The server's end of one connection.
pub struct ServerConn {
    request: ConnectRequest,
    to_client: mpsc::UnboundedSender<WsMessage>,
    from_client: mpsc::UnboundedReceiver<WsMessage>,
}

impl ServerConn {
    /// What the client asked to open (URL and headers).
    pub fn request(&self) -> &ConnectRequest {
        &self.request
    }

    /// A handshake header, case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Send a frame. Returns `false` if the client is gone.
    pub fn send(&self, frame: &Frame) -> bool {
        self.to_client
            .send(WsMessage::Binary(frame.encode()))
            .is_ok()
    }

    /// Push `data` as the inner envelope's `data` of a `(cmd, sub_cmd)` frame.
    pub fn push(&self, cmd: u16, sub_cmd: u8, data: &Value) -> bool {
        self.send(&push(cmd, sub_cmd, data))
    }

    /// cmd 3000: another session took over.
    pub fn take_over(&self) -> bool {
        self.push(zalo_proto::ws::cmd::MAX_CONNECTION, 0, &json!({}))
    }

    /// Close the socket with `code`.
    pub fn close(&self, code: u16, reason: &str) -> bool {
        self.to_client
            .send(WsMessage::Close(Some(CloseFrame {
                code,
                reason: reason.to_owned(),
            })))
            .is_ok()
    }

    /// The next binary frame from the client; `None` when it hung up.
    pub async fn next_frame(&mut self) -> Option<Frame> {
        loop {
            match self.from_client.recv().await? {
                WsMessage::Binary(b) => return Frame::decode(&b).ok(),
                WsMessage::Close(_) => return None,
                WsMessage::Text(_) => {}
            }
        }
    }

    /// Read frames until a cmd 2 ping and answer it with the bare
    /// `{eventId}`; other frames are returned so callers can inspect them.
    pub async fn answer_ping(&mut self) -> Option<Vec<Frame>> {
        let mut others = Vec::new();
        loop {
            let f = self.next_frame().await?;
            if f.cmd == zalo_proto::ws::cmd::PING {
                self.send(&Frame::new(f.cmd, f.sub_cmd, f.payload.clone()));
                return Some(others);
            }
            others.push(f);
        }
    }
}

impl Connector for FakeConnector {
    type Socket = FakeSocket;

    async fn connect(&self, request: &ConnectRequest) -> Result<FakeSocket, SocketError> {
        let refusal = {
            let mut r = self.refuse.lock().unwrap_or_else(PoisonError::into_inner);
            (!r.is_empty()).then(|| r.remove(0))
        };
        if let Some(status) = refusal {
            return Err(SocketError::HttpStatus(status));
        }
        let (c2s_tx, c2s_rx) = mpsc::unbounded_channel();
        let (s2c_tx, s2c_rx) = mpsc::unbounded_channel();
        self.accepted
            .send(ServerConn {
                request: request.clone(),
                to_client: s2c_tx,
                from_client: c2s_rx,
            })
            .map_err(|_| SocketError::other("fake server gone"))?;
        Ok(FakeSocket {
            tx: c2s_tx,
            rx: s2c_rx,
        })
    }
}

/// The client's socket.
pub struct FakeSocket {
    tx: mpsc::UnboundedSender<WsMessage>,
    rx: mpsc::UnboundedReceiver<WsMessage>,
}

impl Socket for FakeSocket {
    async fn send(&mut self, msg: WsMessage) -> Result<(), SocketError> {
        self.tx
            .send(msg)
            .map_err(|_| SocketError::other("fake server closed"))
    }

    async fn recv(&mut self) -> Option<Result<WsMessage, SocketError>> {
        self.rx.recv().await.map(Ok)
    }
}

/// A server frame whose decoded `data` is `data`: the inner envelope
/// `{error_code, error_message, data}` as a JSON string in an encrypt-0
/// outer envelope.
pub fn push(cmd: u16, sub_cmd: u8, data: &Value) -> Frame {
    let inner = json!({"error_code": 0, "error_message": "", "data": data});
    Frame::json(
        cmd,
        sub_cmd,
        &json!({"error_code": 0, "error_message": "", "encrypt": 0, "data": inner.to_string()}),
    )
    .unwrap_or_else(|_| Frame::new(cmd, sub_cmd, Vec::new()))
}

/// cmd 1 (AUTHEN) carrying [`TEST_KEY_B64`] and `auth` as its `data`.
pub fn handshake(auth: &Value) -> Frame {
    let inner = json!({"error_code": 0, "error_message": "", "data": auth});
    Frame::json(
        zalo_proto::ws::cmd::AUTHEN,
        1,
        &json!({
            "key": TEST_KEY_B64,
            "encrypt": 0,
            "data": inner.to_string(),
            "error_message": "",
            "error_code": 0,
        }),
    )
    .unwrap_or_else(|_| Frame::new(1, 1, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RealtimeClient, RealtimeConfig, RealtimeEvent, TerminalReason, ThreadKind};

    #[tokio::test]
    async fn fake_server_round_trip() {
        let (connector, mut server) = fake_connector();
        let cfg = RealtimeConfig::new(vec!["wss://ws.test".into()], "zpw_sek=S", "ua", 698, 25);
        let mut client = RealtimeClient::with_connector(cfg, connector).unwrap();
        assert!(matches!(
            client.recv().await,
            Some(RealtimeEvent::Connecting { .. })
        ));
        let conn = server.connected().await.unwrap();
        assert_eq!(conn.header("cookie"), Some("zpw_sek=S"));
        assert!(matches!(
            client.recv().await,
            Some(RealtimeEvent::Connected { .. })
        ));
        conn.push(
            521,
            0,
            &json!({"groupMsgs": [{"msgId": "1", "cliMsgId": "2", "uidFrom": "9", "idTo": "g",
                "msgType": "webchat", "content": "hi", "ts": "5"}]}),
        );
        match client.recv().await {
            Some(RealtimeEvent::Message(m)) => {
                assert_eq!(m.thread, ThreadKind::Group);
                assert_eq!(m.text(), Some("hi"));
            }
            other => panic!("{other:?}"),
        }
        conn.take_over();
        assert_eq!(
            client.recv().await,
            Some(RealtimeEvent::Terminated(TerminalReason::SessionTakenOver))
        );
    }
}
