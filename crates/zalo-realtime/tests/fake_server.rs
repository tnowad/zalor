//! The client against an in-memory server, on tokio's paused clock.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;
use zalo_proto::Frame;
use zalo_proto::ws::{CipherKey, queue};
use zalo_realtime::{
    CloseFrame, ConnectRequest, Connector, ControlKind, DisconnectReason, MemoryQueueStore,
    QueueId, QueueStore, RealtimeClient, RealtimeConfig, RealtimeEvent, RequestError, RetryPolicy,
    SessionCheck, SessionVerdict, Socket, SocketError, Sync2Control, TerminalReason, ThreadKind,
    WsMessage,
};

// ---- fake transport -------------------------------------------------------

/// The server's end of one accepted connection.
struct ServerConn {
    request: ConnectRequest,
    to_client: mpsc::UnboundedSender<WsMessage>,
    from_client: mpsc::UnboundedReceiver<WsMessage>,
}

#[derive(Clone)]
struct FakeConnector {
    accepted: mpsc::UnboundedSender<ServerConn>,
    /// Scripted connect failures (HTTP status), consumed first; each refused
    /// request is logged in `refused`.
    refuse: Arc<Mutex<VecDeque<u16>>>,
    refused: mpsc::UnboundedSender<ConnectRequest>,
}

struct FakeSocket {
    tx: mpsc::UnboundedSender<WsMessage>,
    rx: mpsc::UnboundedReceiver<WsMessage>,
}

impl Connector for FakeConnector {
    type Socket = FakeSocket;

    async fn connect(&self, request: &ConnectRequest) -> Result<FakeSocket, SocketError> {
        let refusal = self.refuse.lock().unwrap().pop_front();
        if let Some(status) = refusal {
            self.refused.send(request.clone()).unwrap();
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
            .map_err(|_| SocketError::other("server gone"))?;
        Ok(FakeSocket {
            tx: c2s_tx,
            rx: s2c_rx,
        })
    }
}

impl Socket for FakeSocket {
    async fn send(&mut self, msg: WsMessage) -> Result<(), SocketError> {
        self.tx
            .send(msg)
            .map_err(|_| SocketError::other("peer closed"))
    }

    async fn recv(&mut self) -> Option<Result<WsMessage, SocketError>> {
        self.rx.recv().await.map(Ok)
    }
}

struct Harness {
    client: RealtimeClient,
    accepted: mpsc::UnboundedReceiver<ServerConn>,
    refused: mpsc::UnboundedReceiver<ConnectRequest>,
    refuse: Arc<Mutex<VecDeque<u16>>>,
}

const URLS: [&str; 2] = ["wss://ws1.test", "wss://ws2.test/"];

fn config() -> RealtimeConfig {
    let mut c = RealtimeConfig::new(
        URLS.iter().map(|s| (*s).to_owned()).collect(),
        "zpw_sek=SEK; _zlang=vi",
        "ZaloPC-linux-25v698",
        698,
        25,
    );
    c.ping_interval = Duration::from_secs(20);
    c.retry = RetryPolicy {
        noise_percent: 0,
        ..RetryPolicy::default()
    };
    c
}

fn start(cfg: RealtimeConfig) -> Harness {
    let (acc_tx, accepted) = mpsc::unbounded_channel();
    let (ref_tx, refused) = mpsc::unbounded_channel();
    let refuse = Arc::new(Mutex::new(VecDeque::new()));
    let connector = FakeConnector {
        accepted: acc_tx,
        refuse: refuse.clone(),
        refused: ref_tx,
    };
    let client = RealtimeClient::with_connector(cfg, connector).unwrap();
    Harness {
        client,
        accepted,
        refused,
        refuse,
    }
}

impl Harness {
    async fn event(&mut self) -> RealtimeEvent {
        self.client.recv().await.expect("event channel closed")
    }

    async fn accept(&mut self) -> ServerConn {
        self.accepted.recv().await.expect("no connection")
    }

    /// Accept, send a handshake without queues, consume `Connecting` +
    /// `Connected`, and answer the immediate first ping with a bare pong.
    async fn connected(&mut self, key: &[u8; 16]) -> ServerConn {
        self.connected_with(key, &auth_data(&[], &[])).await
    }

    async fn connected_with(&mut self, key: &[u8; 16], auth: &Value) -> ServerConn {
        assert!(matches!(
            self.event().await,
            RealtimeEvent::Connecting { .. }
        ));
        let mut conn = self.accept().await;
        conn.send(&handshake(key, auth));
        assert!(matches!(
            self.event().await,
            RealtimeEvent::Connected { .. }
        ));
        conn.answer_ping().await;
        conn
    }
}

impl ServerConn {
    fn send(&self, f: &Frame) {
        self.to_client.send(WsMessage::Binary(f.encode())).unwrap();
    }

    async fn next_frame(&mut self) -> Frame {
        match self.from_client.recv().await.expect("client hung up") {
            WsMessage::Binary(b) => Frame::decode(&b).unwrap(),
            other => panic!("expected a binary frame, got {other:?}"),
        }
    }

    /// Read the next frame as JSON.
    async fn next_json(&mut self) -> (Frame, Value) {
        let f = self.next_frame().await;
        let v = serde_json::from_slice(&f.payload).expect("client payload is JSON");
        (f, v)
    }

    /// Expect a cmd 2/1 ping and answer with the bare `{eventId}` (no envelope).
    async fn answer_ping(&mut self) -> Value {
        let (f, v) = self.next_json().await;
        assert_eq!((f.cmd, f.sub_cmd), (2, 1), "expected a ping, got {v}");
        assert_eq!(keys(&v), BTreeSet::from(["eventId"]));
        self.send(&Frame::json(2, 1, &v).unwrap());
        v
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

// ---- server-side payload builders -----------------------------------------

/// AES-128-GCM, like the capture's key.
const KEY: [u8; 16] = [7; 16];

fn keys(v: &Value) -> BTreeSet<&str> {
    v.as_object()
        .unwrap_or_else(|| panic!("not an object: {v}"))
        .keys()
        .map(String::as_str)
        .collect()
}

fn queue_list(qs: &[QueueId]) -> Value {
    qs.iter()
        .map(|q| json!({"cmd": q.cmd, "subCmd": q.sub_cmd, "queueName": format!("q{q}")}))
        .collect()
}

/// AUTHEN `data` in the captured shape.
fn auth_data(q: &[QueueId], ctrl: &[QueueId]) -> Value {
    let bk: Map<String, Value> = q
        .iter()
        .chain(ctrl)
        .map(|q| (q.to_string(), json!("b")))
        .collect();
    json!({"qCmds": queue_list(q), "ctrl_qCmds": queue_list(ctrl), "bk_cmds": bk})
}

/// cmd 1 as captured: `{key, encrypt: 2, data, error_message, error_code}`,
/// with `data` encrypted by the frame's own key.
fn handshake(key: &[u8; 16], auth: &Value) -> Frame {
    let mut f = push(1, 1, 2, auth, key);
    let mut v: Value = serde_json::from_slice(&f.payload).unwrap();
    v["key"] = json!(B64.encode(key));
    f.payload = serde_json::to_vec(&v).unwrap();
    f
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// `encodeURIComponent` of standard base64.
fn uri_b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D")
}

/// A server frame whose event `data` is `data`: wrapped in the inner envelope
/// `{error_code, error_message, data}`, then encoded per `encrypt` into the
/// outer envelope. encrypt 0 carries the inner envelope as a JSON string, as
/// captured; 1 and 2 use gzip (zlib is still accepted for 1).
fn push(cmd: u16, sub_cmd: u8, encrypt: u8, data: &Value, key: &[u8; 16]) -> Frame {
    inner_push(
        cmd,
        sub_cmd,
        encrypt,
        &json!({"error_code": 0, "error_message": "", "data": data}),
        key,
    )
}

fn inner_push(cmd: u16, sub_cmd: u8, encrypt: u8, inner: &Value, key: &[u8; 16]) -> Frame {
    let plain = inner.to_string().into_bytes();
    let k = CipherKey::from_bytes(key).unwrap();
    let iv = [cmd.to_le_bytes()[0] ^ sub_cmd; 16];
    let aad = [0xAA; 16];
    let data = match encrypt {
        0 => Value::String(inner.to_string()),
        1 if cmd.is_multiple_of(2) => Value::String(B64.encode(zlib(&plain))),
        1 => Value::String(B64.encode(gzip(&plain))),
        2 => Value::String(uri_b64(&k.encrypt(&iv, &aad, &gzip(&plain)))),
        3 => Value::String(uri_b64(&k.encrypt(&iv, &aad, &plain))),
        _ => unreachable!(),
    };
    Frame::json(
        cmd,
        sub_cmd,
        &json!({"error_code": 0, "error_message": "", "encrypt": encrypt, "data": data}),
    )
    .unwrap()
}

// ---- captured shapes ------------------------------------------------------

fn fixture(name: &str) -> Option<Vec<Value>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../zalo-proto/tests/fixtures/captured/web-1")
        .join(name);
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("skipping: captured fixture {} not found", path.display());
        return None;
    };
    Some(
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect(),
    )
}

/// Placeholder JSON for a `ws_shapes.jsonl` shape (see
/// `crates/zalo-proto/tests/captured.rs`): same structure, dummy values.
/// Redacted ids/names become `"x<n>"`, digit strings `"<n>"`.
fn synth(shape: &Value, n: &mut u64) -> Value {
    *n += 1;
    match shape {
        Value::String(s) => match s.as_str() {
            "int" => json!(0),
            "float" => json!(0.5),
            "bool" => json!(false),
            "null" => Value::Null,
            "digits" => json!(n.to_string()),
            _ => json!(format!("x{n}")),
        },
        Value::Array(items) => Value::Array(items.iter().take(1).map(|s| synth(s, n)).collect()),
        Value::Object(m) if m.len() == 1 && m.contains_key("$json") => {
            Value::String(synth(&m["$json"], n).to_string())
        }
        Value::Object(m) => {
            Value::Object(m.iter().map(|(k, v)| (k.clone(), synth(v, n))).collect())
        }
        other => panic!("bad shape {other}"),
    }
}

/// The capture redacted `act`/`act_type`; put back the bundle's values
/// (`docs/re/sync-v2-flow.md`) based on the data shape.
fn restore_acts(data: &mut Value) {
    for c in data
        .get_mut("controls")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let d: Value = serde_json::from_str(c["content"]["data"].as_str().unwrap()).unwrap();
        let (t, a) = if d.get("temp_key").is_some() {
            ("transfer_msg", "transfer_after_login")
        } else if d.get("msgUrl").is_some() {
            ("transfer_sync2", "upload_batch")
        } else {
            ("transfer_sync2", "transfer_status")
        };
        c["content"]["act_type"] = json!(t);
        c["content"]["act"] = json!(a);
    }
}

struct Capture {
    /// Inbound shape records, in capture order.
    inbound: Vec<Value>,
    /// Outbound shape records.
    outbound: Vec<Value>,
    /// frame number → encrypt (from `ws_headers.jsonl`).
    encrypt: BTreeMap<i64, Option<i64>>,
}

impl Capture {
    fn load() -> Option<Self> {
        let shapes = fixture("ws_shapes.jsonl")?;
        let heads = fixture("ws_headers.jsonl")?;
        let encrypt = heads
            .iter()
            .filter(|r| r["dir"] == "in")
            .map(|r| (r["frame"].as_i64().unwrap(), r["encrypt"].as_i64()))
            .collect();
        let (inbound, outbound) = shapes.into_iter().partition(|r| r["dir"] == "in");
        Some(Self {
            inbound,
            outbound,
            encrypt,
        })
    }

    fn first_in(&self, cmd: u16, sub_cmd: u8) -> &Value {
        self.inbound
            .iter()
            .find(|r| r["cmd"] == cmd && r["sub_cmd"] == sub_cmd)
            .unwrap_or_else(|| panic!("no inbound {cmd}/{sub_cmd}"))
    }

    fn encrypt_of(&self, rec: &Value) -> u8 {
        let e = self.encrypt[&rec["frame"].as_i64().unwrap()].expect("an envelope frame");
        u8::try_from(e).unwrap()
    }

    /// The inbound record as a frame with placeholder values; `patch` edits
    /// the event `data` first.
    fn frame(&self, rec: &Value, n: &mut u64, patch: impl FnOnce(&mut Value)) -> Frame {
        let cmd = u16::try_from(rec["cmd"].as_u64().unwrap()).unwrap();
        let sub = u8::try_from(rec["sub_cmd"].as_u64().unwrap()).unwrap();
        let mut data = match &rec["decoded"] {
            // encrypt 0: the inner envelope is in the payload's JSON string.
            Value::Null => synth(&rec["payload"]["data"]["$json"]["data"], n),
            d => synth(&d["data"], n),
        };
        restore_acts(&mut data);
        patch(&mut data);
        push(cmd, sub, self.encrypt_of(rec), &data, &KEY)
    }
}

// ---- tests ----------------------------------------------------------------

/// Replays the structure of capture web-1: AUTHEN with the real queue lists,
/// the immediate ping and its bare pong, the eight queue pulls and their
/// answers (cursor tracking), then every captured push type.
#[tokio::test(start_paused = true)]
async fn captured_session_replay() {
    let Some(cap) = Capture::load() else {
        return;
    };
    let mut seq = 0u64;
    let store = Arc::new(MemoryQueueStore::new());
    store.set_last_id(queue::MSG_GROUP, "77");
    let mut cfg = config();
    cfg.queue_store = store.clone();
    let mut harness = start(cfg);
    assert!(matches!(
        harness.event().await,
        RealtimeEvent::Connecting { .. }
    ));
    let mut conn = harness.accept().await;

    // AUTHEN, from the captured shape with the captured queue lists.
    let auth_rec = cap.first_in(1, 1);
    let mut auth = synth(&auth_rec["decoded"]["data"], &mut seq);
    let item = auth["qCmds"][0].clone();
    let list = |qs: &[QueueId]| -> Value {
        qs.iter()
            .map(|q| {
                let mut i = item.clone();
                i["cmd"] = json!(q.cmd);
                i["subCmd"] = json!(q.sub_cmd);
                i
            })
            .collect()
    };
    auth["qCmds"] = list(&[
        queue::Q515,
        queue::SESSION_OFFLINE_WEB,
        queue::OFFLINE_ACK_ONE_ONE,
        queue::MSG_1_1,
        queue::MSG_GROUP,
    ]);
    auth["ctrl_qCmds"] = list(&[queue::REACT, queue::REACT_BIG_GROUP, queue::CTRL]);
    assert_eq!(cap.encrypt_of(auth_rec), 2);
    conn.send(&handshake(&KEY, &auth));
    let RealtimeEvent::Connected { auth: got, .. } = harness.event().await else {
        panic!("expected Connected")
    };
    assert_eq!(got.as_ref(), Some(&auth));

    // First frame out: the ping, right away; the pong is the bare {eventId}.
    let ping_shape = &cap.outbound.iter().find(|r| r["cmd"] == 2).unwrap()["payload"];
    let ping = conn.answer_ping().await;
    assert_eq!(keys(&ping), keys(ping_shape));

    // Then one pull per AUTHEN queue, shaped like the captured pulls.
    let captured_pulls: Vec<&Value> = cap
        .outbound
        .iter()
        .filter(|r| r["payload"].get("preIds").is_some())
        .collect();
    let mut pulls = Vec::new();
    for _ in 0..captured_pulls.len() {
        let (f, v) = conn.next_json().await;
        let shape = captured_pulls
            .iter()
            .find(|r| r["cmd"] == f.cmd && r["sub_cmd"] == f.sub_cmd)
            .unwrap_or_else(|| panic!("pull {}/{} not in the capture", f.cmd, f.sub_cmd));
        assert_eq!(keys(&v), keys(&shape["payload"]));
        assert_eq!(v["first"], true);
        assert_eq!(v["preIds"], json!([]));
        let q = QueueId::new(f.cmd, f.sub_cmd);
        if q == queue::MSG_GROUP {
            assert_eq!(v["lastId"], "77", "stored cursor is sent");
        } else {
            assert_eq!(v["lastId"], 0);
        }
        pulls.push((q, v["reqId"].as_str().unwrap().to_owned()));
    }
    let pulled: BTreeSet<QueueId> = pulls.iter().map(|p| p.0).collect();
    assert_eq!(pulled, queue::CAPTURED.into_iter().collect());

    replay_pull_answers(&cap, &mut harness, &conn, &pulls, &mut seq).await;
    // Cursors from queueStatus, per queue (518 has none).
    let cursors: BTreeMap<QueueId, String> = store.snapshot().into_iter().collect();
    for q in queue::CAPTURED {
        if q == queue::OFFLINE_ACK_ONE_ONE {
            assert!(!cursors.contains_key(&q));
        } else {
            assert_eq!(cursors[&q], format!("1{}", q.cmd), "{q}");
        }
    }

    replay_pushes(&cap, &mut harness, &conn, &mut seq).await;
    // The 521 pushes moved the group queue cursors.
    assert_ne!(store.last_id(queue::MSG_GROUP).unwrap(), "1511");
    assert!(store.last_id(QueueId::new(511, 0)).is_some());
}

/// Answer each pull with its captured answer shape.
async fn replay_pull_answers(
    cap: &Capture,
    h: &mut Harness,
    conn: &ServerConn,
    pulls: &[(QueueId, String)],
    seq: &mut u64,
) {
    for (q, req_id) in pulls {
        let rec = cap.first_in(q.cmd, q.sub_cmd);
        conn.send(&cap.frame(rec, seq, |d| {
            d["reqId"] = json!(req_id);
            if let Some(st) = d.get_mut("queueStatus").and_then(Value::as_object_mut) {
                for v in st.values_mut() {
                    v["lastId"] = json!(format!("1{}", q.cmd));
                }
            }
        }));
        let RealtimeEvent::Batch(b) = h.event().await else {
            panic!("pull answer {q} should start with a Batch")
        };
        assert_eq!(b.req_id.as_deref(), Some(req_id.as_str()));
        assert_eq!((b.cmd, b.sub_cmd), (q.cmd, q.sub_cmd));
        assert!(!b.more);
        match *q {
            queue::SESSION_OFFLINE_WEB => {
                assert!(
                    matches!(h.event().await, RealtimeEvent::E2eeSession(e) if e.uid_from.is_some())
                );
            }
            queue::CTRL => {
                let RealtimeEvent::Control(c) = h.event().await else {
                    panic!()
                };
                assert!(matches!(&c.kind, ControlKind::TransferMsg(t) if !t.temp_key.is_empty()));
            }
            _ => {}
        }
    }
}

/// Every captured push type, in capture order, and the events it yields.
async fn replay_pushes(cap: &Capture, h: &mut Harness, conn: &ServerConn, seq: &mut u64) {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for rec in &cap.inbound {
        let c = rec["cmd"].as_u64().unwrap();
        if ![504, 521, 522, 537, 544, 601, 621].contains(&c) {
            continue;
        }
        conn.send(&cap.frame(rec, seq, |_| {}));
        let has_batch = c != 537 && c != 621;
        if has_batch {
            assert!(
                matches!(h.event().await, RealtimeEvent::Batch(b) if b.cmd == u16::try_from(c).unwrap())
            );
        }
        let ev = h.event().await;
        let name = match &ev {
            RealtimeEvent::Message(m) => {
                assert_eq!(m.thread, ThreadKind::Group);
                assert!(m.thread_id.starts_with('x') && !m.msg_id.is_empty());
                assert!(m.ts.is_some() && m.real_msg_id.is_some() && m.action_id.is_some());
                assert!(m.params_ext.unwrap().count_unread.is_some());
                assert!(m.property_ext.as_ref().unwrap()["ext"].is_object());
                assert!(m.text().is_some());
                "message"
            }
            RealtimeEvent::Delivered(d) => {
                assert_eq!(d.thread, ThreadKind::Group);
                assert_eq!(d.delivered_uids.len(), 1);
                "delivered"
            }
            RealtimeEvent::ClearUnread(u) => {
                assert!(u.thread_id.is_some() && u.last_msg_id.is_some());
                "clear_unread"
            }
            RealtimeEvent::E2eeSession(_) => "eesession",
            RealtimeEvent::Control(ctl) => match &ctl.kind {
                ControlKind::TransferSync2(Sync2Control::UploadBatch(u)) => {
                    assert!(u.msg_url.is_some() && !u.scopes.is_empty() && u.idx.is_some());
                    "upload_batch"
                }
                ControlKind::TransferSync2(Sync2Control::Status(s)) => {
                    assert!(s.status.is_some() && !s.sync_id.is_empty());
                    "transfer_status"
                }
                other => panic!("{other:?}"),
            },
            RealtimeEvent::InteractiveFile(f) => {
                assert!(f.thread_id.is_some());
                "interactive_file"
            }
            RealtimeEvent::CloudNeedVerify(c) => {
                assert!(c.data["mycloudMedia"].is_object());
                "cloud"
            }
            other => panic!("cmd {c}: {other:?}"),
        };
        *counts.entry(name).or_default() += 1;
    }
    assert_eq!(
        counts,
        BTreeMap::from([
            ("clear_unread", 2),
            ("cloud", 1),
            ("delivered", 6),
            ("eesession", 1),
            ("interactive_file", 1),
            ("message", 2),
            ("transfer_status", 3),
            ("upload_batch", 35),
        ])
    );
}

#[tokio::test(start_paused = true)]
async fn handshake_headers_and_pre_auth_queue() {
    let mut h = start(config());
    let handle = h.client.handle();
    // Sent before the handshake: must be held back until cmd 1.
    handle
        .send_json(603, 1, &json!({"first": true, "lastId": 1}))
        .unwrap();

    assert!(matches!(
        h.event().await,
        RealtimeEvent::Connecting { attempt: 1, .. }
    ));
    let mut conn = h.accept().await;
    assert!(
        conn.request
            .url
            .starts_with("wss://ws1.test/?zpw_ver=698&zpw_type=25&t="),
        "{}",
        conn.request.url
    );
    assert_eq!(conn.header("cookie"), Some("zpw_sek=SEK; _zlang=vi"));
    assert_eq!(conn.header("user-agent"), Some("ZaloPC-linux-25v698"));
    assert_eq!(conn.header("origin"), Some("https://chat.zalo.me"));
    assert!(conn.from_client.try_recv().is_err(), "nothing before auth");

    conn.send(&handshake(&KEY, &auth_data(&[], &[QueueId::new(603, 1)])));
    let RealtimeEvent::Connected { auth, .. } = h.event().await else {
        panic!("expected Connected")
    };
    // The inner envelope is stripped.
    assert_eq!(auth.unwrap()["ctrl_qCmds"][0]["cmd"], json!(603));
    conn.answer_ping().await;
    let queued = conn.next_frame().await;
    assert_eq!((queued.cmd, queued.sub_cmd), (603, 1));
    // Then the pull of the AUTHEN queue.
    let (pull, v) = conn.next_json().await;
    assert_eq!((pull.cmd, pull.sub_cmd), (603, 1));
    assert_eq!(v["first"], true);
    // Sent after the handshake: goes straight out. Keep-active is 4/1 {at, reqId}.
    handle.keep_active(5).unwrap();
    let (ka, v) = conn.next_json().await;
    assert_eq!((ka.cmd, ka.sub_cmd), (4, 1));
    assert_eq!(keys(&v), BTreeSet::from(["at", "reqId"]));
    // Its bare {} reply produces no event.
    conn.send(&Frame::new(4, 1, b"{}".to_vec()));
    conn.send(&push(999, 0, 0, &json!({"ok": true}), &KEY));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Unknown { cmd: 999, .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn all_encrypt_types_decode_to_typed_events() {
    let mut h = start(config());
    let conn = h.connected(&KEY).await;

    // encrypt 0 (data is a JSON string of the inner envelope): 1-1 message
    conn.send(&push(
        501,
        0,
        0,
        &json!({"msgs": [{"msgId": "11", "cliMsgId": "12", "msgType": "webchat",
            "uidFrom": "200", "idTo": "0", "dName": "Bob", "ts": "1700000000000", "content": "xin chào"}]}),
        &KEY,
    ));
    let RealtimeEvent::Message(msg) = h.event().await else {
        panic!()
    };
    assert_eq!(msg.thread, ThreadKind::User);
    assert_eq!(msg.thread_id, "200");
    assert_eq!(msg.text(), Some("xin chào"));
    assert_eq!(msg.display_name.as_deref(), Some("Bob"));

    // encrypt 1 (zlib here; gzip in the capture): group message + recall
    conn.send(&push(
        521,
        0,
        1,
        &json!({"groupMsgs": [
            {"msgId": "21", "uidFrom": "0", "idTo": "g9", "content": {"title": "photo"}, "msgType": "chat.photo"},
            {"msgId": "22", "uidFrom": "300", "idTo": "g9", "content": {"globalMsgId": "21", "cliMsgId": "5", "deleteMsg": 1}}
        ]}),
        &KEY,
    ));
    let RealtimeEvent::Message(group) = h.event().await else {
        panic!()
    };
    assert_eq!(
        (group.thread, group.thread_id.as_str(), group.is_self),
        (ThreadKind::Group, "g9", true)
    );
    let RealtimeEvent::Undo(undo) = h.event().await else {
        panic!()
    };
    assert_eq!(undo.target_msg_id.as_deref(), Some("21"));

    // encrypt 2 (AES-GCM + gzip): receipts
    conn.send(&push(
        502,
        0,
        2,
        &json!({"delivereds": [{"msgId": "11", "deliveredUids": ["200"], "seenUids": []}],
                "seens": [{"idTo": "200", "msgId": "11", "realMsgId": "0"}]}),
        &KEY,
    ));
    assert!(
        matches!(h.event().await, RealtimeEvent::Delivered(d) if d.thread_id.as_deref() == Some("200"))
    );
    assert!(matches!(h.event().await, RealtimeEvent::Seen(s) if s.msg_id.as_deref() == Some("11")));

    // encrypt 3 (AES-GCM, no inflate): reaction
    let content = json!({"rMsg": [{"gMsgID": "11", "cMsgID": "12", "msgType": 1}],
                         "rIcon": "/-heart", "rType": 5, "source": 6})
    .to_string();
    conn.send(&push(
        612,
        0,
        3,
        &json!({"reacts": [{"msgId": "31", "uidFrom": "200", "idTo": "0", "content": content}],
                "reactGroups": []}),
        &KEY,
    ));
    let RealtimeEvent::Reaction(react) = h.event().await else {
        panic!()
    };
    assert_eq!(
        (react.icon.as_str(), react.thread_id.as_str()),
        ("/-heart", "200")
    );

    // encrypt 2: control
    conn.send(&push(
        601,
        0,
        2,
        &json!({"controls": [{"content": {"act_type": "file_done", "act": "", "fileId": 1,
            "data": {"url": "https://f"}}}]}),
        &KEY,
    ));
    assert!(
        matches!(h.event().await, RealtimeEvent::Control(c) if c.act_type == "file_done" && c.data["url"] == "https://f")
    );

    // encrypt 3: typing
    conn.send(&push(
        602,
        0,
        3,
        &json!({"actions": [{"act_type": "typing", "act": "typing",
            "data": "\"uid\":\"200\",\"ts\":\"1\",\"isPC\":0"}]}),
        &KEY,
    ));
    assert!(matches!(h.event().await, RealtimeEvent::Typing(t) if t.thread_id == "200"));
}

#[tokio::test(start_paused = true)]
async fn unknown_and_undecodable_frames() {
    let mut h = start(config());
    let conn = h.connected(&KEY).await;
    // unknown cmd keeps the decoded JSON (inner envelope stripped)
    conn.send(&push(534, 0, 1, &json!({"x": 1}), &KEY));
    assert_eq!(
        h.event().await,
        RealtimeEvent::Unknown {
            cmd: 534,
            sub_cmd: 0,
            json: json!({"x": 1})
        }
    );

    // a frame encrypted with the wrong key is reported, the connection survives
    conn.send(&push(501, 0, 2, &json!({"msgs": []}), &[9; 16]));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::FrameError { cmd: Some(501), .. }
    ));
    // a non-zero inner error_code is reported
    conn.send(&inner_push(
        501,
        0,
        2,
        &json!({"error_code": 102, "error_message": "x", "data": {}}),
        &KEY,
    ));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::FrameError { cmd: Some(501), error, .. } if error.contains("102")
    ));
    // garbage header
    conn.to_client.send(WsMessage::Binary(vec![1, 2])).unwrap();
    assert!(matches!(
        h.event().await,
        RealtimeEvent::FrameError { cmd: None, .. }
    ));
    conn.send(&push(501, 0, 0, &json!({"msgs": []}), &KEY));
    conn.send(&push(999, 0, 0, &json!({"ok": true}), &KEY));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Unknown { cmd: 999, .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn keepalive_pong_and_ping_timeout() {
    let mut h = start(config());
    // `connected` already answered the ping sent right after AUTHEN.
    let mut conn = h.connected(&KEY).await;
    let t0 = Instant::now();

    // Two interval pings answered with the bare {eventId}.
    for n in 1..=2u32 {
        let ping = conn.answer_ping().await;
        assert_eq!(Instant::now() - t0, Duration::from_secs(20) * n);
        assert!(ping["eventId"].is_u64(), "{ping:?}");
    }

    // A pong carrying another eventId does not count.
    let (ping, v) = conn.next_json().await;
    assert_eq!(ping.cmd, 2);
    conn.send(
        &Frame::json(
            2,
            1,
            &json!({"eventId": v["eventId"].as_u64().unwrap() - 1}),
        )
        .unwrap(),
    );
    let sent = Instant::now();
    // Official: 5 more pings, each 1 s after the 5 s pong timeout.
    for n in 1..=5u32 {
        let (f, _) = conn.next_json().await;
        assert_eq!((f.cmd, f.sub_cmd), (2, 1));
        assert_eq!(Instant::now() - sent, Duration::from_secs(6) * n);
    }
    let RealtimeEvent::Disconnected {
        reason,
        retry_in,
        attempt,
    } = h.event().await
    else {
        panic!()
    };
    assert_eq!(reason, DisconnectReason::PingTimeout);
    assert_eq!(Instant::now() - sent, Duration::from_secs(35));
    assert_eq!((retry_in, attempt), (Duration::from_secs(2), 1));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Connecting { attempt: 2, .. }
    ));
    let conn2 = h.accept().await;
    assert!(conn2.request.url.starts_with("wss://ws1.test/?"));
}

#[tokio::test(start_paused = true)]
async fn ping_interval_from_authen_data() {
    let mut h = start(config());
    let mut auth = auth_data(&[], &[]);
    auth["ping_interval"] = json!(180_000);
    let mut conn = h.connected_with(&KEY, &auth).await;
    let t0 = Instant::now();
    conn.answer_ping().await;
    assert_eq!(Instant::now() - t0, Duration::from_mins(3));
}

/// cmd 590 goes out as `{data, reqId}` and resolves on the answer whose
/// decoded `data.reqId` matches; 592 is flat. Answers are not events.
#[tokio::test(start_paused = true)]
async fn request_response_by_req_id() {
    let mut h = start(config());
    let mut conn = h.connected(&KEY).await;
    let handle = h.client.handle();
    let body = json!({"syncId": "s1", "syncType": 1, "toDevice": 0, "ver": 1});
    let task = tokio::spawn({
        let handle = handle.clone();
        let body = body.clone();
        async move { handle.request(590, 0, body).await }
    });
    let (f, v) = conn.next_json().await;
    assert_eq!((f.cmd, f.sub_cmd), (590, 0));
    if let Some(cap) = Capture::load() {
        let shape = &cap.outbound.iter().find(|r| r["cmd"] == 590).unwrap()["payload"];
        assert_eq!(keys(&v), keys(shape));
    }
    assert_eq!(keys(&v), BTreeSet::from(["data", "reqId"]));
    assert_eq!(v["data"], body);
    let req_id = v["reqId"].as_str().unwrap().to_owned();

    // An answer with another reqId is just an event.
    conn.send(&push(
        590,
        0,
        2,
        &json!({"reqId": "other", "err": 0, "ts": 1}),
        &KEY,
    ));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Unknown { cmd: 590, .. }
    ));
    assert!(!task.is_finished());
    conn.send(&push(
        590,
        0,
        2,
        &json!({"reqId": req_id, "err": 0, "ts": 2}),
        &KEY,
    ));
    let answer = task.await.unwrap().unwrap();
    assert_eq!(answer, json!({"reqId": req_id, "err": 0, "ts": 2}));

    // 592: no data wrapper; an inner error_code fails the request.
    let task = tokio::spawn({
        let handle = handle.clone();
        async move {
            handle
                .request(592, 0, json!({"syncId": "s1", "toDevice": 0}))
                .await
        }
    });
    let (f, v) = conn.next_json().await;
    assert_eq!(f.cmd, 592);
    assert_eq!(keys(&v), BTreeSet::from(["reqId", "syncId", "toDevice"]));
    conn.send(&inner_push(
        592,
        0,
        2,
        &json!({"error_code": 211, "error_message": "no", "data": {"reqId": v["reqId"]}}),
        &KEY,
    ));
    assert!(matches!(
        task.await.unwrap(),
        Err(RequestError::Server { code: 211, .. })
    ));

    // Nothing was emitted for the matched answers.
    conn.send(&push(999, 0, 0, &json!({}), &KEY));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Unknown { cmd: 999, .. }
    ));

    // Timeout.
    let r = handle
        .request_with_timeout(591, 0, json!({"syncId": "s1"}), Duration::from_secs(3))
        .await;
    assert!(matches!(r, Err(RequestError::Timeout(_))));
}

#[tokio::test(start_paused = true)]
async fn pending_request_fails_when_socket_closes() {
    let mut h = start(config());
    let handle = h.client.handle();
    // Before the handshake: refused, as in the official client.
    assert!(matches!(
        handle.request(590, 0, json!({})).await,
        Err(RequestError::NotConnected)
    ));
    let mut conn = h.connected(&KEY).await;
    let task = tokio::spawn({
        let handle = handle.clone();
        async move { handle.request(590, 0, json!({"syncId": "s"})).await }
    });
    let (f, _) = conn.next_json().await;
    assert_eq!(f.cmd, 590);
    drop(conn);
    assert!(matches!(
        task.await.unwrap(),
        Err(RequestError::SocketClosed)
    ));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected {
            reason: DisconnectReason::Eof,
            ..
        }
    ));
    // Flat cmds need an object body.
    assert!(matches!(
        handle.request(592, 0, json!([1])).await,
        Err(RequestError::BodyNotObject(592))
    ));
}

/// The next event, which must be a checkpoint: commit it.
async fn commit(h: &mut Harness) {
    match h.event().await {
        RealtimeEvent::Checkpoint(c) => c.commit(),
        other => panic!("expected a checkpoint, got {other:?}"),
    }
}

/// A pull answer with `more` and a new cursor triggers a follow-up pull; the
/// cursor survives a reconnect through the store.
#[tokio::test(start_paused = true)]
async fn queue_pull_follow_up_and_cursor_persistence() {
    let store = Arc::new(MemoryQueueStore::new());
    let mut cfg = config();
    cfg.queue_store = store.clone();
    let mut h = start(cfg);
    let auth = auth_data(&[queue::MSG_GROUP], &[]);
    let mut conn = h.connected_with(&KEY, &auth).await;

    let (f, v) = conn.next_json().await;
    assert_eq!((f.cmd, f.sub_cmd), (511, 1));
    assert_eq!(
        (v["first"].clone(), v["lastId"].clone()),
        (json!(true), json!(0))
    );
    let answer = |req: &Value, more: u8, last: &str| {
        json!({"lastActionId": last, "more": more, "msgs": [], "groupMsgs": [], "pageMsgs": [],
            "clearUnreads": [], "delivereds": [], "seens": [], "groupSeens": [], "eesession": [],
            "queueStatus": {"511_1": {"ids": [], "lastId": last, "evict": 0}}, "reqId": req})
    };
    conn.send(&push(511, 1, 2, &answer(&v["reqId"], 1, "50"), &KEY));
    assert!(matches!(h.event().await, RealtimeEvent::Batch(b) if b.more));
    commit(&mut h).await;
    let (f, v2) = conn.next_json().await;
    assert_eq!(f.cmd, 511);
    assert_eq!(
        (v2["first"].clone(), v2["lastId"].clone()),
        (json!(false), json!("50"))
    );
    assert_ne!(v2["reqId"], v["reqId"]);
    conn.send(&push(511, 1, 2, &answer(&v2["reqId"], 0, "60"), &KEY));
    assert!(matches!(h.event().await, RealtimeEvent::Batch(b) if !b.more));
    // Saved when the consumer says so, not on receipt.
    assert_eq!(store.last_id(queue::MSG_GROUP).as_deref(), Some("50"));
    commit(&mut h).await;
    assert_eq!(store.last_id(queue::MSG_GROUP).as_deref(), Some("60"));

    // Reconnect: the first pull starts from the stored cursor.
    drop(conn);
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected { .. }
    ));
    let mut conn = h.connected_with(&KEY, &auth).await;
    let (_, v) = conn.next_json().await;
    assert_eq!(
        (v["first"].clone(), v["lastId"].clone()),
        (json!(true), json!("60"))
    );
}

#[tokio::test(start_paused = true)]
async fn takeover_is_terminal() {
    let mut h = start(config());
    let mut conn = h.connected(&KEY).await;
    conn.send(&push(3000, 0, 0, &json!({}), &KEY));
    assert_eq!(
        h.event().await,
        RealtimeEvent::Terminated(TerminalReason::SessionTakenOver)
    );
    assert!(h.client.recv().await.is_none());
    assert!(matches!(
        conn.from_client.recv().await,
        Some(WsMessage::Close(Some(CloseFrame { code: 1000, .. })))
    ));
    assert!(h.client.handle().is_closed());
    // No reconnect, not even when asked.
    h.client.handle().reconnect_now();
    assert!(h.accepted.recv().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn drop_reconnect_rotation_and_backoff() {
    let mut cfg = config();
    cfg.retry.reset_endpoint = Duration::from_mins(1);
    let mut h = start(cfg);
    let disconnected = |reason, secs, attempt| RealtimeEvent::Disconnected {
        reason,
        retry_in: Duration::from_secs(secs),
        attempt,
    };

    // Dropped before the handshake: retry on ws1 after 2 s (official round one).
    assert!(matches!(h.event().await, RealtimeEvent::Connecting { .. }));
    drop(h.accept().await);
    let t = Instant::now();
    assert_eq!(h.event().await, disconnected(DisconnectReason::Eof, 2, 1));

    // Two refused upgrades. The second endpoint failure in a row on ws1
    // moves to ws2; the delays follow 2, 3, 5 s.
    h.refuse.lock().unwrap().extend([503, 503]);
    assert!(
        matches!(h.event().await, RealtimeEvent::Connecting { attempt: 2, url } if url.starts_with("wss://ws1.test/?"))
    );
    assert_eq!(Instant::now() - t, Duration::from_secs(2));
    assert_eq!(
        h.event().await,
        disconnected(DisconnectReason::HttpStatus(503), 3, 2)
    );
    assert!(
        h.refused
            .recv()
            .await
            .unwrap()
            .url
            .starts_with("wss://ws1.test/?")
    );
    assert!(
        matches!(h.event().await, RealtimeEvent::Connecting { attempt: 3, url } if url.starts_with("wss://ws2.test/?"))
    );
    assert_eq!(Instant::now() - t, Duration::from_secs(5));
    assert_eq!(
        h.event().await,
        disconnected(DisconnectReason::HttpStatus(503), 5, 3)
    );
    assert!(
        h.refused
            .recv()
            .await
            .unwrap()
            .url
            .starts_with("wss://ws2.test/?")
    );

    // ws2 accepts, then drops: the backoff restarts and the host is kept.
    let conn = h.connected(&KEY).await;
    assert_eq!(Instant::now() - t, Duration::from_secs(10));
    assert!(conn.request.url.starts_with("wss://ws2.test/?"));
    drop(conn);
    assert_eq!(h.event().await, disconnected(DisconnectReason::Eof, 2, 1));
    let mut conn = h.connected(&KEY).await;
    assert!(conn.request.url.starts_with("wss://ws2.test/?"));

    // A minute after moving away, the next connect goes back to ws1.
    for _ in 0..3 {
        conn.answer_ping().await;
    }
    drop(conn);
    assert_eq!(h.event().await, disconnected(DisconnectReason::Eof, 2, 1));
    let conn = h.connected(&KEY).await;
    assert!(conn.request.url.starts_with("wss://ws1.test/?"));
}

/// Past round one (8 retries) the delays are Fibonacci multiples of 2 s,
/// capped at 60 s.
#[tokio::test(start_paused = true)]
async fn round_two_backoff() {
    let mut h = start(config());
    h.refuse.lock().unwrap().extend([503; 14]);
    let mut delays = Vec::new();
    for _ in 0..14 {
        assert!(matches!(h.event().await, RealtimeEvent::Connecting { .. }));
        let RealtimeEvent::Disconnected { retry_in, .. } = h.event().await else {
            panic!()
        };
        delays.push(retry_in.as_secs());
    }
    assert_eq!(delays, [2, 3, 5, 8, 8, 8, 8, 8, 2, 4, 6, 10, 16, 26]);
}

/// The server stops answering pings: a missed pong is retried, a late answer
/// keeps the connection.
#[tokio::test(start_paused = true)]
async fn missed_pong_then_answer_keeps_the_connection() {
    let mut h = start(config());
    let mut conn = h.connected(&KEY).await;
    let t0 = Instant::now();
    // The interval ping goes unanswered ...
    let (f, _) = conn.next_json().await;
    assert_eq!(f.cmd, 2);
    assert_eq!(Instant::now() - t0, Duration::from_secs(20));
    // ... the re-ping 6 s later is answered.
    conn.answer_ping().await;
    assert_eq!(Instant::now() - t0, Duration::from_secs(26));
    // The next ping is the regular one, on the interval.
    conn.answer_ping().await;
    assert_eq!(Instant::now() - t0, Duration::from_secs(40));
    assert!(h.accepted.try_recv().is_err(), "no reconnect");
}

/// Close codes: 3000 (`NOT_AUTHENTICATED`) and 3003 (`KICK_CONNECTION`) are
/// retried as in the official client, 3003 after 60 s; a configured
/// terminal code ends the client.
#[tokio::test(start_paused = true)]
async fn close_codes() {
    let close = |conn: &ServerConn, code: u16| {
        conn.to_client
            .send(WsMessage::Close(Some(CloseFrame {
                code,
                reason: "r".into(),
            })))
            .unwrap();
    };
    let closed = |code| DisconnectReason::Closed {
        code: Some(code),
        reason: "r".into(),
    };
    let mut cfg = config();
    cfg.terminal_close_codes = vec![4999];
    let mut h = start(cfg);
    let conn = h.connected(&KEY).await;
    close(&conn, 3000);
    let t = Instant::now();
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected { reason, retry_in, attempt: 1 }
            if reason == closed(3000) && retry_in == Duration::from_secs(2)
    ));
    let conn = h.connected(&KEY).await;
    assert_eq!(Instant::now() - t, Duration::from_secs(2));
    assert!(conn.request.url.starts_with("wss://ws1.test/?"));
    close(&conn, 3003);
    let t = Instant::now();
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected { reason, retry_in, .. }
            if reason == closed(3003) && retry_in == Duration::from_mins(1)
    ));
    let conn = h.connected(&KEY).await;
    assert_eq!(Instant::now() - t, Duration::from_mins(1));
    close(&conn, 1001);
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected { reason, .. } if reason == closed(1001)
    ));
    let conn = h.connected(&KEY).await;
    close(&conn, 4999);
    assert_eq!(
        h.event().await,
        RealtimeEvent::Terminated(TerminalReason::ServerClosed {
            code: 4999,
            reason: "r".into()
        })
    );
    assert!(h.client.recv().await.is_none());
}

/// AUTHEN with a non-zero `error_code` (and refused upgrades) are retried on
/// the schedule, without moving to another endpoint for a bad handshake.
#[tokio::test(start_paused = true)]
async fn rejected_auth_is_retried() {
    let mut h = start(config());
    let t = Instant::now();
    for (n, secs) in [(1u32, 2u64), (2, 3), (3, 5)] {
        assert!(
            matches!(h.event().await, RealtimeEvent::Connecting { url, .. } if url.starts_with("wss://ws1.test/?"))
        );
        let conn = h.accept().await;
        let mut f = inner_push(
            1,
            1,
            2,
            &json!({"error_code": 102, "error_message": "auth", "data": {}}),
            &KEY,
        );
        let mut v: Value = serde_json::from_slice(&f.payload).unwrap();
        v["key"] = json!(B64.encode(KEY));
        f.payload = serde_json::to_vec(&v).unwrap();
        conn.send(&f);
        assert!(matches!(
            h.event().await,
            RealtimeEvent::Disconnected {
                reason: DisconnectReason::Handshake(_),
                retry_in,
                attempt,
            } if retry_in == Duration::from_secs(secs) && attempt == n
        ));
    }
    assert_eq!(Instant::now() - t, Duration::from_secs(5));
    // A 401 on the upgrade is retried too.
    h.refuse.lock().unwrap().push_back(401);
    assert!(matches!(h.event().await, RealtimeEvent::Connecting { .. }));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected {
            reason: DisconnectReason::HttpStatus(401),
            attempt: 4,
            ..
        }
    ));
    let _conn = h.connected(&KEY).await;
}

/// `reconnect_now` skips the wait while disconnected and drops a live
/// socket; queues resume from their stored `lastId` either way.
#[tokio::test(start_paused = true)]
async fn reconnect_now_resumes_queues() {
    let store = Arc::new(MemoryQueueStore::new());
    let mut cfg = config();
    cfg.queue_store = store.clone();
    let mut h = start(cfg);
    let handle = h.client.handle();
    let auth = auth_data(&[queue::MSG_GROUP], &[]);
    let mut conn = h.connected_with(&KEY, &auth).await;
    let (_, v) = conn.next_json().await;
    assert_eq!(v["lastId"], json!(0));
    conn.send(&push(
        511,
        1,
        2,
        &json!({"more": 0, "groupMsgs": [], "reqId": v["reqId"],
            "queueStatus": {"511_1": {"ids": [], "lastId": "60", "evict": 0}}}),
        &KEY,
    ));
    assert!(matches!(h.event().await, RealtimeEvent::Batch(_)));
    commit(&mut h).await;

    // Dropped: the retry would wait 2 s; reconnect_now starts it at once.
    drop(conn);
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected { attempt: 1, .. }
    ));
    let t = Instant::now();
    handle.reconnect_now();
    let mut conn = h.connected_with(&KEY, &auth).await;
    assert_eq!(Instant::now(), t);
    let (f, v) = conn.next_json().await;
    assert_eq!((f.cmd, v["first"].clone()), (511, json!(true)));
    assert_eq!(v["lastId"], json!("60"));

    // While connected: close with 1000 and reconnect without a delay.
    handle.reconnect_now();
    assert!(matches!(
        conn.from_client.recv().await,
        Some(WsMessage::Close(Some(CloseFrame { code: 1000, .. })))
    ));
    assert_eq!(
        h.event().await,
        RealtimeEvent::Disconnected {
            reason: DisconnectReason::Requested,
            retry_in: Duration::ZERO,
            attempt: 0,
        }
    );
    let mut conn = h.connected_with(&KEY, &auth).await;
    assert_eq!(Instant::now(), t);
    let (_, v) = conn.next_json().await;
    assert_eq!(v["lastId"], json!("60"));
}

#[tokio::test(start_paused = true)]
async fn establish_timeout_and_retries_exhausted() {
    let mut cfg = config();
    cfg.max_retries = Some(1);
    let mut h = start(cfg);
    assert!(matches!(h.event().await, RealtimeEvent::Connecting { .. }));
    let _silent = h.accept().await; // never sends cmd 1
    let t = Instant::now();
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected {
            reason: DisconnectReason::EstablishTimeout,
            ..
        }
    ));
    assert_eq!(Instant::now() - t, Duration::from_secs(15));
    assert!(matches!(h.event().await, RealtimeEvent::Connecting { .. }));
    let _silent2 = h.accept().await;
    assert_eq!(
        h.event().await,
        RealtimeEvent::Terminated(TerminalReason::RetriesExhausted {
            last: DisconnectReason::EstablishTimeout
        })
    );
    assert!(h.client.recv().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn handshake_without_key_is_retried() {
    let mut h = start(config());
    assert!(matches!(h.event().await, RealtimeEvent::Connecting { .. }));
    let conn = h.accept().await;
    conn.send(&push(1, 1, 0, &json!({}), &KEY));
    assert!(matches!(
        h.event().await,
        RealtimeEvent::Disconnected {
            reason: DisconnectReason::Handshake(_),
            ..
        }
    ));
}

#[tokio::test(start_paused = true)]
async fn shutdown_closes_the_socket() {
    let mut h = start(config());
    let mut conn = h.connected(&KEY).await;
    h.client.handle().shutdown();
    assert_eq!(
        h.event().await,
        RealtimeEvent::Terminated(TerminalReason::Shutdown)
    );
    assert!(matches!(
        conn.from_client.recv().await,
        Some(WsMessage::Close(Some(CloseFrame { code: 1000, .. })))
    ));
    assert!(h.client.recv().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn dropping_the_client_stops_the_task() {
    let mut h = start(config());
    let mut conn = h.connected(&KEY).await;
    let Harness {
        client,
        mut accepted,
        ..
    } = h;
    drop(client);
    assert!(matches!(
        conn.from_client.recv().await,
        Some(WsMessage::Close(_))
    ));
    assert!(accepted.recv().await.is_none());
}

// ---- session expiry --------------------------------------------------------

/// A scripted [`SessionCheck`]: answers from a list and counts the calls.
struct ScriptedCheck {
    verdicts: Mutex<VecDeque<SessionVerdict>>,
    calls: std::sync::atomic::AtomicU32,
}

impl ScriptedCheck {
    fn new(v: impl IntoIterator<Item = SessionVerdict>) -> Arc<Self> {
        Arc::new(Self {
            verdicts: Mutex::new(v.into_iter().collect()),
            calls: std::sync::atomic::AtomicU32::new(0),
        })
    }

    fn calls(&self) -> u32 {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl SessionCheck for ScriptedCheck {
    fn check(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SessionVerdict> + Send + '_>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let v = self
            .verdicts
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(SessionVerdict::Valid);
        Box::pin(async move { v })
    }
}

async fn next_disconnect(h: &mut Harness) -> DisconnectReason {
    loop {
        if let RealtimeEvent::Disconnected { reason, .. } = h.event().await {
            return reason;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn repeated_rejections_with_an_expired_session_stop_the_client() {
    let check = ScriptedCheck::new([SessionVerdict::Expired]);
    let mut cfg = config();
    cfg.session_check = Some(check.clone());
    cfg.auth_rejections_before_check = 3;
    let mut h = start(cfg);
    h.refuse.lock().unwrap().extend([401; 3]);
    for _ in 0..2 {
        assert_eq!(
            next_disconnect(&mut h).await,
            DisconnectReason::HttpStatus(401)
        );
        assert_eq!(check.calls(), 0, "not before the third rejection");
    }
    loop {
        match h.event().await {
            RealtimeEvent::Terminated(reason) => {
                assert_eq!(reason, TerminalReason::SessionExpired);
                break;
            }
            RealtimeEvent::Disconnected { .. } => panic!("must not retry after expiry"),
            _ => {}
        }
    }
    assert_eq!(check.calls(), 1);
    assert!(h.client.recv().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_valid_session_keeps_retrying_after_the_check() {
    // A transient glitch: the check succeeds, so the client keeps going and
    // connects once the server accepts again.
    let check = ScriptedCheck::new([SessionVerdict::Valid]);
    let mut cfg = config();
    cfg.session_check = Some(check.clone());
    cfg.auth_rejections_before_check = 3;
    let mut h = start(cfg);
    h.refuse.lock().unwrap().extend([403; 3]);
    for _ in 0..3 {
        assert!(matches!(
            next_disconnect(&mut h).await,
            DisconnectReason::HttpStatus(403)
        ));
    }
    assert_eq!(check.calls(), 1);
    let _conn = h.connected(&KEY).await;
    assert_eq!(check.calls(), 1);
}

#[tokio::test(start_paused = true)]
async fn rejections_do_not_add_up_across_a_good_connection() {
    let check = ScriptedCheck::new([SessionVerdict::Expired]);
    let mut cfg = config();
    cfg.session_check = Some(check.clone());
    cfg.auth_rejections_before_check = 3;
    let mut h = start(cfg);
    h.refuse.lock().unwrap().extend([401; 2]);
    next_disconnect(&mut h).await;
    next_disconnect(&mut h).await;
    let conn = h.connected(&KEY).await;
    drop(conn);
    // Two more rejections: with the earlier two that would make four, but the
    // good connection reset the count.
    h.refuse.lock().unwrap().extend([401; 2]);
    next_disconnect(&mut h).await;
    next_disconnect(&mut h).await;
    assert_eq!(check.calls(), 0);
}

#[tokio::test(start_paused = true)]
async fn rejections_without_a_check_are_retried_forever() {
    let mut h = start(config());
    h.refuse.lock().unwrap().extend([401; 6]);
    for _ in 0..6 {
        assert_eq!(
            next_disconnect(&mut h).await,
            DisconnectReason::HttpStatus(401)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn other_failures_do_not_trigger_the_check() {
    let check = ScriptedCheck::new([SessionVerdict::Expired]);
    let mut cfg = config();
    cfg.session_check = Some(check.clone());
    cfg.auth_rejections_before_check = 2;
    let mut h = start(cfg);
    h.refuse.lock().unwrap().extend([503; 5]);
    for _ in 0..5 {
        next_disconnect(&mut h).await;
    }
    assert_eq!(check.calls(), 0);
}

// ---- delivery: nothing is lost between receiving and handling --------------

/// A server queue that serves what is newer than the pull's `lastId`, the worst
/// case: nothing older than the client's cursor ever comes back.
async fn serve_pull(conn: &mut ServerConn, held: &[u64]) {
    let (f, v) = conn.next_json().await;
    assert_eq!(
        (f.cmd, f.sub_cmd),
        (511, 1),
        "expected the group pull, got {v}"
    );
    let from: u64 = match &v["lastId"] {
        Value::String(s) => s.parse().unwrap(),
        other => other.as_u64().unwrap(),
    };
    let newer: Vec<u64> = held.iter().copied().filter(|&id| id > from).collect();
    let last = newer.last().copied().unwrap_or(from);
    conn.send(&push(
        511,
        1,
        2,
        &queue_data(&newer, last, 0, Some(&v["reqId"])),
        &KEY,
    ));
}

/// A queue answer (or push, without `req`) holding group messages `ids`.
fn queue_data(ids: &[u64], last: u64, more: u8, req: Option<&Value>) -> Value {
    let msgs: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({"msgId": id.to_string(), "cliMsgId": "1", "uidFrom": "9", "idTo": "g",
                "msgType": "webchat", "content": format!("m{id}"), "ts": "5"})
        })
        .collect();
    let mut data = json!({"lastActionId": last.to_string(), "more": more, "groupMsgs": msgs,
        "queueStatus": {"511_1": {"ids": [], "lastId": last.to_string()}}});
    if let Some(req) = req {
        data["reqId"] = req.clone();
    }
    data
}

async fn next_message(h: &mut Harness) -> String {
    loop {
        if let RealtimeEvent::Message(m) = h.event().await {
            return m.msg_id.clone();
        }
    }
}

/// The consumer takes a message out of the client and the process dies before
/// handling it: after the restart the message comes again.
#[tokio::test(start_paused = true)]
async fn a_message_received_but_not_handled_comes_again_after_a_restart() {
    let store = Arc::new(MemoryQueueStore::new());
    let auth = auth_data(&[queue::MSG_GROUP], &[]);
    let mut cfg = config();
    cfg.queue_store = store.clone();

    let mut h = start(cfg.clone());
    let mut conn = h.connected_with(&KEY, &auth).await;
    serve_pull(&mut conn, &[]).await;
    conn.send(&push(521, 0, 2, &queue_data(&[101], 101, 0, None), &KEY));
    assert_eq!(next_message(&mut h).await, "101");
    drop((h, conn)); // killed here

    let mut h = start(cfg);
    let mut conn = h.connected_with(&KEY, &auth).await;
    serve_pull(&mut conn, &[101]).await;
    let again = tokio::time::timeout(Duration::from_secs(5), next_message(&mut h)).await;
    assert_eq!(again.as_deref(), Ok("101"), "message 101 is lost");
}

/// Nothing is ready: the client has stopped reading or there is nothing to read.
async fn assert_quiet(h: &mut Harness) {
    let next = tokio::time::timeout(Duration::from_secs(1), h.client.recv()).await;
    assert!(next.is_err(), "unexpected event: {next:?}");
}

/// A frame's batch, message and checkpoint.
async fn frame(h: &mut Harness) -> (String, zalo_realtime::Checkpoint) {
    assert!(matches!(h.event().await, RealtimeEvent::Batch(_)));
    let id = match h.event().await {
        RealtimeEvent::Message(m) => m.msg_id.clone(),
        other => panic!("{other:?}"),
    };
    match h.event().await {
        RealtimeEvent::Checkpoint(c) => (id, c),
        other => panic!("{other:?}"),
    }
}

/// A push that arrives while the backlog is being pulled does not move the
/// saved cursor past what is still to be pulled.
#[tokio::test(start_paused = true)]
async fn a_push_during_the_backlog_does_not_skip_it() {
    let store = Arc::new(MemoryQueueStore::new());
    let mut cfg = config();
    cfg.queue_store = store.clone();
    let mut h = start(cfg);
    let mut conn = h
        .connected_with(&KEY, &auth_data(&[queue::MSG_GROUP], &[]))
        .await;
    let (_, v) = conn.next_json().await;
    conn.send(&push(521, 0, 2, &queue_data(&[900], 900, 0, None), &KEY));
    conn.send(&push(
        511,
        1,
        2,
        &queue_data(&[10], 10, 1, Some(&v["reqId"])),
        &KEY,
    ));
    let (id, first) = frame(&mut h).await;
    assert_eq!((id.as_str(), first.cursors().len()), ("900", 0));
    first.commit();
    assert_eq!(store.last_id(queue::MSG_GROUP), None);
    let (id, second) = frame(&mut h).await;
    second.commit();
    assert_eq!(id, "10");
    // Killed here, the next run pulls from 10 and gets the rest.
    assert_eq!(store.last_id(queue::MSG_GROUP).as_deref(), Some("10"));
    let (_, v) = conn.next_json().await;
    assert_eq!(v["lastId"], json!("10"), "the follow-up pull");
    conn.send(&push(
        511,
        1,
        2,
        &queue_data(&[20], 20, 0, Some(&v["reqId"])),
        &KEY,
    ));
    let (_, last) = frame(&mut h).await;
    last.commit();
    // The backlog is in: the push's cursor counts now.
    assert_eq!(store.last_id(queue::MSG_GROUP).as_deref(), Some("900"));
}

/// Committing an older checkpoint after a newer one does not move a cursor back.
#[tokio::test(start_paused = true)]
async fn an_older_checkpoint_does_not_move_a_cursor_back() {
    let store = Arc::new(MemoryQueueStore::new());
    let mut cfg = config();
    cfg.queue_store = store.clone();
    let mut h = start(cfg);
    let conn = h.connected(&KEY).await;
    conn.send(&push(521, 0, 2, &queue_data(&[1], 1, 0, None), &KEY));
    conn.send(&push(521, 0, 2, &queue_data(&[2], 2, 0, None), &KEY));
    let (_, first) = frame(&mut h).await;
    let (_, second) = frame(&mut h).await;
    second.commit();
    first.commit();
    assert_eq!(store.last_id(queue::MSG_GROUP).as_deref(), Some("2"));
}

fn bounded(events: usize, bytes: usize) -> (RealtimeConfig, Arc<MemoryQueueStore>) {
    let store = Arc::new(MemoryQueueStore::new());
    let mut cfg = config();
    cfg.queue_store = store.clone();
    cfg.max_pending_events = events;
    cfg.max_pending_bytes = bytes;
    (cfg, store)
}

/// At the bound the socket is not read; releasing reads on. Nothing is dropped,
/// and the pings not read meanwhile are not missed ones.
#[tokio::test(start_paused = true)]
async fn a_full_client_stops_reading_until_the_consumer_catches_up() {
    for (events, bytes) in [(2, 1 << 30), (1000, 1)] {
        let (cfg, _) = bounded(events, bytes);
        let mut h = start(cfg);
        let conn = h.connected(&KEY).await;
        for id in 1..=4 {
            conn.send(&push(521, 0, 2, &queue_data(&[id], id, 0, None), &KEY));
        }
        for id in 1..=4 {
            let (got, checkpoint) = frame(&mut h).await;
            assert_eq!(got, id.to_string());
            assert_quiet(&mut h).await;
            // Longer than every keepalive timeout.
            tokio::time::sleep(Duration::from_secs(600)).await;
            assert_quiet(&mut h).await;
            checkpoint.release();
        }
    }
}

/// A consumer that awaits a request in its event loop, with the client full,
/// gets the answer.
#[tokio::test(start_paused = true)]
async fn a_full_client_still_reads_the_answer_to_a_request() {
    let (cfg, _) = bounded(2, 1 << 30);
    let mut h = start(cfg);
    let mut conn = h.connected(&KEY).await;
    conn.send(&push(521, 0, 2, &queue_data(&[1], 1, 0, None), &KEY));
    let (_, first) = frame(&mut h).await;
    let handle = h.client.handle();
    let answered = tokio::spawn(async move { handle.request(590, 0, json!({})).await });
    let (f, v) = conn.next_json().await;
    assert_eq!(f.cmd, 590);
    conn.send(&push(
        590,
        0,
        2,
        &json!({"reqId": v["reqId"], "err": 0}),
        &KEY,
    ));
    assert!(answered.await.unwrap().is_ok());
    drop(first);
}

/// Past twice the bound the waiting request is given up: the client reconnects
/// once the consumer has caught up, and pulls from the saved cursor.
#[tokio::test(start_paused = true)]
async fn an_overrun_reconnects_from_the_saved_cursor() {
    let (cfg, store) = bounded(2, 1 << 30);
    let mut h = start(cfg);
    let auth = auth_data(&[queue::MSG_GROUP], &[]);
    let mut conn = h.connected_with(&KEY, &auth).await;
    serve_pull(&mut conn, &[1]).await;
    let (_, first) = frame(&mut h).await;
    first.commit();
    let handle = h.client.handle();
    let answered = tokio::spawn(async move { handle.request(590, 0, json!({})).await });
    assert_eq!(conn.next_frame().await.cmd, 590);
    for id in 2..=9 {
        conn.send(&push(521, 0, 2, &queue_data(&[id], id, 0, None), &KEY));
    }
    assert!(matches!(
        answered.await.unwrap(),
        Err(RequestError::SocketClosed)
    ));
    // What was read is delivered; then the disconnect.
    let mut held = Vec::new();
    let reason = loop {
        match h.event().await {
            RealtimeEvent::Checkpoint(c) => held.push(c),
            RealtimeEvent::Disconnected { reason, .. } => break reason,
            _ => {}
        }
    };
    assert_eq!(reason, DisconnectReason::Backlog);
    assert!(held.len() < 8, "the whole burst was read");
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(h.accepted.try_recv().is_err(), "reconnected while full");
    // Killed now, or caught up: the cursor is still the committed one.
    assert_eq!(store.last_id(queue::MSG_GROUP).as_deref(), Some("1"));
    for c in held {
        c.release();
    }
    let mut conn = h.connected_with(&KEY, &auth).await;
    let (_, v) = conn.next_json().await;
    assert_eq!(v["lastId"], json!("1"));
}

/// Sleep and wake, or a network change: reconnecting before the consumer has
/// saved pulls from the last saved cursor, so nothing it may still lose is
/// behind it.
#[tokio::test(start_paused = true)]
async fn reconnect_now_before_the_save_pulls_again() {
    let (cfg, _) = bounded(1000, 1 << 30);
    let mut h = start(cfg);
    let auth = auth_data(&[queue::MSG_GROUP], &[]);
    let mut conn = h.connected_with(&KEY, &auth).await;
    serve_pull(&mut conn, &[]).await;
    conn.send(&push(521, 0, 2, &queue_data(&[101], 101, 0, None), &KEY));
    assert_eq!(next_message(&mut h).await, "101");
    h.client.handle().reconnect_now();
    while !matches!(h.event().await, RealtimeEvent::Disconnected { .. }) {}
    let mut conn = h.connected_with(&KEY, &auth).await;
    serve_pull(&mut conn, &[101]).await;
    assert_eq!(next_message(&mut h).await, "101");
}

/// A long backlog drains on one connection: the pulls do not stop after some pages.
#[tokio::test(start_paused = true)]
async fn a_long_backlog_drains_on_one_connection() {
    let (cfg, store) = bounded(100_000, 1 << 30);
    let mut h = start(cfg);
    let auth = auth_data(&[queue::MSG_GROUP], &[]);
    let mut conn = h.connected_with(&KEY, &auth).await;
    for page in 1..=300 {
        let (f, v) = conn.next_json().await;
        assert_eq!(f.cmd, 511);
        let data = queue_data(&[page], page, u8::from(page < 300), Some(&v["reqId"]));
        conn.send(&push(511, 1, 2, &data, &KEY));
        let (id, checkpoint) = frame(&mut h).await;
        assert_eq!(id, page.to_string());
        checkpoint.commit();
    }
    assert_eq!(store.last_id(queue::MSG_GROUP).as_deref(), Some("300"));
}
