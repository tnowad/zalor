//! The connection task: connect, handshake, keepalive, reconnect.
//!
//! The loop follows the official socket class (`docs/re/pc-network.md` §3.1)
//! and, for structure, zca-js@7d514b9c1b761521d5763a391858efe64b291430
//! `src/apis/listen.ts` (MIT, Copyright (c) 2024 - 2025 RFS-ADRENO,
//! truong9c2208, `JustKemForFun`) and rs-ctdozlite@67fda61ecee3e02009c70bc9716c8a2736b1a7ae
//! `src/socket.rs` `run_once` (MIT OR Apache-2.0, used under MIT,
//! Copyright (c) 2026 ctdoteam1110 / thanhdo1110).

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, Interval, MissedTickBehavior, sleep_until, timeout_at};
use zalo_proto::Frame;
use zalo_proto::ws::{self, CipherKey, Inbound, QueueId, WsError, cmd};

use crate::config::RealtimeConfig;
use crate::delivery::{self, Budget, Cursors, EventReceiver, Permit, Queued};
use crate::event::{self, AuthInfo, Body, DisconnectReason, RealtimeEvent, TerminalReason};
use crate::queue::{LastId, PullBody};
use crate::socket::{CloseFrame, ConnectRequest, Connector, Socket, SocketError, WsMessage};
use crate::supervisor::{RetryPolicy, SessionVerdict};
use crate::tungstenite::TungsteniteConnector;

/// Errors from [`RealtimeClient::connect`] / [`RealtimeClient::with_connector`].
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("no zpw_ws URLs")]
    NoUrls,
}

/// Errors from [`RealtimeHandle`].
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("the realtime client has stopped")]
    Closed,
    #[error("payload serialization failed: {0}")]
    Json(#[from] serde_json::Error),
}

/// Errors from [`RealtimeHandle::request`].
#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    /// The client task has ended.
    #[error("the realtime client has stopped")]
    Closed,
    /// Not authenticated right now (connecting or reconnecting). The official
    /// client also refuses requests unless the socket is open.
    #[error("the realtime socket is not connected")]
    NotConnected,
    /// The socket closed while the request was pending (official
    /// `RequestSocketClosed`, 1800, for 590).
    #[error("the realtime socket closed while the request was pending")]
    SocketClosed,
    #[error("no answer within {0:?}")]
    Timeout(Duration),
    /// The answer's outer or inner `error_code` was non-zero.
    #[error("server error {code}: {message}")]
    Server { code: i64, message: String },
    /// A flat request (see [`wraps_in_data`]) needs a JSON object body.
    #[error("cmd {0} takes a JSON object body")]
    BodyNotObject(u16),
    #[error("payload serialization failed: {0}")]
    Json(#[from] serde_json::Error),
}

type Reply = oneshot::Sender<Result<Value, RequestError>>;

enum Command {
    Send(Frame),
    Request {
        frame: Frame,
        req_id: String,
        reply: Reply,
    },
    Reconnect,
    Shutdown,
}

/// `reqId` source shared by the handles and the connection task. Ids are
/// unique for the client's lifetime, so a late answer from an old
/// connection cannot match a new request.
struct ReqIds {
    prefix: String,
    next: AtomicU64,
}

zalo_redact::redacted_debug!(
    struct ReqIds {}
);

impl ReqIds {
    fn new(seed: u64) -> Self {
        const ALPHA: &[u8; 26] = b"abcdefghijklmnopqrstuvwxyz";
        let prefix = [seed % 26, (seed / 26) % 26]
            .iter()
            .map(|i| char::from(ALPHA[*i as usize]))
            .collect();
        Self {
            prefix,
            next: AtomicU64::new(1),
        }
    }

    fn next(&self) -> String {
        format!(
            "{}{}",
            self.prefix,
            self.next.fetch_add(1, Ordering::Relaxed)
        )
    }
}

/// Cloneable sender into a running client.
#[derive(Debug, Clone)]
pub struct RealtimeHandle {
    tx: mpsc::UnboundedSender<Command>,
    req_ids: Arc<ReqIds>,
    request_timeout: Duration,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Send(fr) => write!(f, "Send(cmd {} sub {})", fr.cmd, fr.sub_cmd),
            Self::Request { frame, req_id, .. } => write!(
                f,
                "Request(cmd {} sub {} reqId {req_id})",
                frame.cmd, frame.sub_cmd
            ),
            Self::Reconnect => f.write_str("Reconnect"),
            Self::Shutdown => f.write_str("Shutdown"),
        }
    }
}

/// Whether a request body goes under `data` (`{data: body, reqId}`) or gets
/// `reqId` added next to its own fields.
///
/// Wrapped: 590 and 591 (`docs/re/sync-v2-flow.md` §1.1) and every E2EE
/// request in capture web-1 (540, 541, 543, 545, 563), and by default any
/// other cmd. Flat: 592 (sync-v2-flow), 537, the queue pulls (510, 511, 515,
/// 517, 518, 603, 604, 610, 611) and 4, as captured.
pub fn wraps_in_data(cmd: u16) -> bool {
    !matches!(
        cmd,
        cmd::SYNC_MESSAGE_REQUEST_MOBILE_WAKE_UP
            | cmd::PULL_LIST_INTERACTIVE_FILE
            | cmd::PULL_MSG_1_1
            | cmd::PULL_MSG_GROUP
            | cmd::PULL_QUEUE_515
            | cmd::signal::SESSION_OFFLINE_WEB
            | cmd::signal::OFFLINE_ACK_ONE_ONE
            | cmd::CTRL_PULL_CTRL
            | cmd::CTRL_PULL_VOIP
            | cmd::CTRL_PULL_REACT
            | cmd::CTRL_PULL_REACT_BIG_GR
            | cmd::PING_ACTIVE
    )
}

/// The request frame for `body`, wrapped per [`wraps_in_data`].
fn request_frame(cmd: u16, sub_cmd: u8, body: Value, req_id: &str) -> Result<Frame, RequestError> {
    #[derive(Serialize)]
    struct Wrapped<'a> {
        data: Value,
        #[serde(rename = "reqId")]
        req_id: &'a str,
    }
    if wraps_in_data(cmd) {
        return Ok(Frame::json(cmd, sub_cmd, &Wrapped { data: body, req_id })?);
    }
    let Value::Object(mut o) = body else {
        return Err(RequestError::BodyNotObject(cmd));
    };
    o.insert("reqId".to_owned(), Value::String(req_id.to_owned()));
    Ok(Frame::json(cmd, sub_cmd, &o)?)
}

impl RealtimeHandle {
    /// Send a frame. While not authenticated (connecting, reconnecting, or
    /// before cmd 1) frames are queued, like the official client, up to
    /// `max_pending_frames`. A frame handed to a socket that then fails is
    /// lost; there is no delivery acknowledgement at this layer.
    pub fn send(&self, frame: Frame) -> Result<(), SendError> {
        self.tx
            .send(Command::Send(frame))
            .map_err(|_| SendError::Closed)
    }

    /// Send `JSON.stringify(data)` as a version-1 frame.
    pub fn send_json<T: Serialize + ?Sized>(
        &self,
        cmd: u16,
        sub_cmd: u8,
        data: &T,
    ) -> Result<(), SendError> {
        self.send(Frame::json(cmd, sub_cmd, data)?)
    }

    /// Send a request and wait for the frame whose decoded `data.reqId`
    /// matches, up to `request_timeout` from the config. The body is wrapped
    /// per [`wraps_in_data`] (590/591: `{data, reqId}`; 592: flat).
    ///
    /// Returns the answer's `data` with both envelopes stripped (for 590/591:
    /// `{reqId, err, ts}`; `err` is left to the caller). Answers to requests
    /// are not emitted as events.
    pub async fn request(&self, cmd: u16, sub_cmd: u8, body: Value) -> Result<Value, RequestError> {
        self.request_with_timeout(cmd, sub_cmd, body, self.request_timeout)
            .await
    }

    /// [`Self::request`] with an explicit timeout.
    pub async fn request_with_timeout(
        &self,
        cmd: u16,
        sub_cmd: u8,
        body: Value,
        timeout: Duration,
    ) -> Result<Value, RequestError> {
        let req_id = self.next_req_id();
        let frame = request_frame(cmd, sub_cmd, body, &req_id)?;
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Request {
                frame,
                req_id,
                reply,
            })
            .map_err(|_| RequestError::Closed)?;
        match tokio::time::timeout(timeout, rx).await {
            Err(_) => Err(RequestError::Timeout(timeout)),
            // The task dropped the request without answering: its socket went away.
            Ok(Err(_)) => Err(if self.is_closed() {
                RequestError::Closed
            } else {
                RequestError::SocketClosed
            }),
            Ok(Ok(r)) => r,
        }
    }

    /// A fresh `reqId` (unique for this client).
    pub fn next_req_id(&self) -> String {
        self.req_ids.next()
    }

    /// cmd 4 keep-active `{at, reqId}` (subCmd 1). The official client sends
    /// it on user activity; the bare `{}` reply is consumed by the client.
    pub fn keep_active(&self, at: i64) -> Result<(), SendError> {
        self.send(Frame::keep_active(at, &self.next_req_id()))
    }

    /// Reconnect now: while waiting to retry, skip the rest of the delay;
    /// while connected, close the socket (code 1000) and open a new one
    /// right away ([`DisconnectReason::Requested`], not counted as a
    /// failure). Ignored while a connect is in progress. Use it after a
    /// system resume or network change, or for a "Reconnect now" button.
    pub fn reconnect_now(&self) {
        let _ = self.tx.send(Command::Reconnect);
    }

    /// Close the socket (code 1000) and stop. The last event is
    /// [`TerminalReason::Shutdown`].
    pub fn shutdown(&self) {
        let _ = self.tx.send(Command::Shutdown);
    }

    /// The client task has ended.
    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

/// A running realtime connection. Events arrive in order through
/// [`Self::recv`] or the [`futures_util::Stream`] impl. What waits for the
/// consumer is bounded, and queue cursors are saved only when the consumer
/// commits them: see [`EventReceiver`] and [`crate::Checkpoint`].
/// Dropping the client (or the receiver from [`Self::into_parts`]) stops the
/// task.
#[derive(Debug)]
pub struct RealtimeClient {
    handle: RealtimeHandle,
    events: EventReceiver,
}

impl RealtimeClient {
    /// Connect over the network (tokio-tungstenite + rustls). Must be called
    /// inside a tokio runtime; the connection runs in a spawned task.
    pub fn connect(config: RealtimeConfig) -> Result<Self, ConfigError> {
        Self::with_connector(config, TungsteniteConnector::new())
    }

    /// Run over any [`Connector`] (tests use an in-memory one).
    pub fn with_connector<C: Connector>(
        config: RealtimeConfig,
        connector: C,
    ) -> Result<Self, ConfigError> {
        if config.ws_urls.is_empty() {
            return Err(ConfigError::NoUrls);
        }
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let req_ids = Arc::new(ReqIds::new(seed >> 7));
        let request_timeout = config.request_timeout;
        let driver = Driver {
            req_ids: req_ids.clone(),
            budget: Budget::new(config.max_pending_events, config.max_pending_bytes),
            cursors: Cursors::new(config.queue_store.clone()),
            undecodable: 0,
            cfg: config,
            connector,
            events: ev_tx,
            cmds: cmd_rx,
            cmds_open: true,
            pending: VecDeque::new(),
            host: 0,
            rng: seed | 1,
            last_event_id: 0,
        };
        tokio::spawn(driver.run());
        Ok(Self {
            handle: RealtimeHandle {
                tx: cmd_tx,
                req_ids,
                request_timeout,
            },
            events: EventReceiver { rx: ev_rx },
        })
    }

    /// Next event; `None` after [`RealtimeEvent::Terminated`].
    pub async fn recv(&mut self) -> Option<RealtimeEvent> {
        self.events.recv().await
    }

    pub fn handle(&self) -> RealtimeHandle {
        self.handle.clone()
    }

    pub fn into_parts(self) -> (RealtimeHandle, EventReceiver) {
        (self.handle, self.events)
    }
}

impl futures_util::Stream for RealtimeClient {
    type Item = RealtimeEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<RealtimeEvent>> {
        self.get_mut().events.poll_recv(cx)
    }
}

/// How one connection attempt ended.
enum End {
    Retry {
        reason: DisconnectReason,
        authenticated: bool,
    },
    Terminal(TerminalReason),
    /// Nobody is listening any more.
    Gone,
}

/// One wake-up of the session loop.
enum Step {
    Gone,
    EstablishTimeout,
    PongMissed,
    Ping,
    Reping,
    Cmd(Command),
    Msg(Option<Result<WsMessage, SocketError>>),
    /// The consumer caught up after the client stopped reading.
    Room,
}

struct Driver<C> {
    cfg: RealtimeConfig,
    connector: C,
    events: mpsc::UnboundedSender<Queued>,
    budget: Arc<Budget>,
    cursors: Arc<Cursors>,
    /// Frames that could not be decoded, so far.
    undecodable: u64,
    cmds: mpsc::UnboundedReceiver<Command>,
    cmds_open: bool,
    /// Frames waiting for authentication.
    pending: VecDeque<Frame>,
    host: usize,
    rng: u64,
    last_event_id: u64,
    req_ids: Arc<ReqIds>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Next command, or never once every handle is gone.
async fn next_cmd(cmds: &mut mpsc::UnboundedReceiver<Command>, open: &mut bool) -> Command {
    if *open {
        if let Some(c) = cmds.recv().await {
            return c;
        }
        *open = false;
    }
    std::future::pending().await
}

async fn tick(ping: &mut Option<Interval>) {
    match ping {
        Some(i) => {
            i.tick().await;
        }
        None => std::future::pending().await,
    }
}

fn queue(pending: &mut VecDeque<Frame>, max: usize, frame: Frame) {
    if pending.len() < max {
        pending.push_back(frame);
    } else {
        log::warn!(
            "realtime: dropping cmd {} frame, pre-auth queue full",
            frame.cmd
        );
    }
}

fn close_msg(code: u16) -> WsMessage {
    WsMessage::Close(Some(CloseFrame {
        code,
        reason: String::new(),
    }))
}

impl<C: Connector> Driver<C> {
    async fn run(mut self) {
        // Consecutive failures since the last authenticated connection.
        let mut failures = 0u32;
        // Connection attempts since start.
        let mut attempt = 0u32;
        // Consecutive endpoint failures on the current host.
        let mut host_failures = 0u32;
        // When the client moved away from the first host.
        let mut rotated_at: Option<Instant> = None;
        // Consecutive connections the server refused to authenticate.
        let mut rejections = 0u32;
        loop {
            if rotated_at.is_some_and(|t| t.elapsed() >= self.cfg.retry.reset_endpoint) {
                log::info!("realtime: going back to the first endpoint");
                self.host = 0;
                rotated_at = None;
                host_failures = 0;
            }
            // Connecting would only bring more: wait for the consumer first.
            match self.idle(None).await {
                None => {}
                Some(End::Terminal(r)) => {
                    self.emit(RealtimeEvent::Terminated(r));
                    return;
                }
                Some(_) => return,
            }
            attempt = attempt.saturating_add(1);
            let Some(url) = self.cfg.url_for(self.host, now_ms()) else {
                return; // unreachable: ws_urls is non-empty and host < len
            };
            if !self.emit(RealtimeEvent::Connecting {
                url: url.clone(),
                attempt,
            }) {
                return;
            }
            let (reason, authenticated) = match self.session(url).await {
                End::Gone => return,
                End::Terminal(r) => {
                    self.emit(RealtimeEvent::Terminated(r));
                    return;
                }
                End::Retry {
                    reason,
                    authenticated,
                } => (reason, authenticated),
            };
            if authenticated {
                failures = 0;
                host_failures = 0;
                rejections = 0;
            }
            match self.after_rejections(&reason, &mut rejections).await {
                Some(true) => {
                    self.emit(RealtimeEvent::Terminated(TerminalReason::SessionExpired));
                    return;
                }
                Some(false) => {}
                None => return,
            }
            if RetryPolicy::counts_for_rotation(&reason) {
                host_failures = host_failures.saturating_add(1);
                let hosts = self.cfg.ws_urls.len();
                if hosts > 1 && host_failures >= self.cfg.retry.rotate_after.max(1) {
                    self.host = (self.host + 1) % hosts;
                    host_failures = 0;
                    rotated_at = match (self.host, rotated_at) {
                        (0, _) => None,
                        (_, None) => Some(Instant::now()),
                        (_, at) => at,
                    };
                    log::info!("realtime: moving to endpoint {}", self.host);
                }
            }
            if RetryPolicy::is_failure(&reason) {
                failures = failures.saturating_add(1);
                if self.cfg.max_retries.is_some_and(|m| failures > m) {
                    self.emit(RealtimeEvent::Terminated(
                        TerminalReason::RetriesExhausted { last: reason },
                    ));
                    return;
                }
            }
            let rand = self.next_rand();
            let delay = self.cfg.retry.delay(&reason, failures, rand);
            log::info!("realtime: disconnected ({reason:?}), retry {failures} in {delay:?}");
            if !self.emit(RealtimeEvent::Disconnected {
                reason,
                retry_in: delay,
                attempt: failures,
            }) {
                return;
            }
            match self.idle(Some(delay)).await {
                None => {}
                Some(End::Terminal(r)) => {
                    self.emit(RealtimeEvent::Terminated(r));
                    return;
                }
                Some(_) => return,
            }
        }
    }

    /// Counts consecutive authentication rejections and, after
    /// `auth_rejections_before_check` of them, asks the configured
    /// [`crate::SessionCheck`]. `Some(true)`: the session is expired, stop.
    /// `None`: the client was dropped while asking.
    async fn after_rejections(
        &self,
        reason: &DisconnectReason,
        rejections: &mut u32,
    ) -> Option<bool> {
        if !reason.is_auth_rejection() {
            if !matches!(reason, DisconnectReason::Requested) {
                *rejections = 0;
            }
            return Some(false);
        }
        *rejections = rejections.saturating_add(1);
        let check = self
            .cfg
            .session_check
            .clone()
            .filter(|_| *rejections >= self.cfg.auth_rejections_before_check.max(1));
        let Some(check) = check else {
            return Some(false);
        };
        log::warn!(
            "realtime: {rejections} authentication rejections ({reason:?}); checking the session"
        );
        // Ask again only after another run of rejections.
        *rejections = 0;
        let verdict = tokio::select! {
            v = check.check() => v,
            () = self.events.closed() => return None,
        };
        log::info!("realtime: session check says {verdict:?}");
        Some(verdict == SessionVerdict::Expired)
    }

    fn emit(&self, event: RealtimeEvent) -> bool {
        let permit = self.budget.charge(1, size_of::<RealtimeEvent>());
        self.queue_event(event, Some(permit))
    }

    fn queue_event(&self, event: RealtimeEvent, permit: Option<Permit>) -> bool {
        self.events.send(Queued { event, permit }).is_ok()
    }

    /// The events of one frame. With `cursors` (an empty list: the frame had
    /// cursors that are held back), a checkpoint follows them and holds their
    /// share of the budget.
    fn emit_frame(
        &self,
        events: Vec<RealtimeEvent>,
        bytes: usize,
        cursors: Option<Vec<(QueueId, String)>>,
    ) -> bool {
        let count = events.len();
        let bytes = bytes.saturating_add(count * size_of::<RealtimeEvent>());
        let Some(cursors) = cursors else {
            return events.into_iter().all(|event| {
                let permit = self.budget.charge(1, bytes / count);
                self.queue_event(event, Some(permit))
            });
        };
        let permit = self.budget.charge(count, bytes);
        if !events.into_iter().all(|e| self.queue_event(e, None)) {
            return false;
        }
        let checkpoint = self.cursors.checkpoint(cursors, permit);
        self.queue_event(RealtimeEvent::Checkpoint(checkpoint), None)
    }

    fn next_rand(&mut self) -> u64 {
        // xorshift64; only used for backoff jitter.
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    /// Between connections, still accepting commands: sleeps for `delay`, or
    /// without one waits until the consumer has caught up.
    async fn idle(&mut self, delay: Option<Duration>) -> Option<End> {
        if delay.is_none() && !self.budget.full() {
            return None;
        }
        let until = delay.map(|d| Instant::now() + d);
        let budget = self.budget.clone();
        loop {
            let step = tokio::select! {
                () = sleep_until(until.unwrap_or_else(Instant::now)), if until.is_some() => {
                    return None;
                }
                () = budget.room(), if until.is_none() => return None,
                () = self.events.closed() => Step::Gone,
                c = next_cmd(&mut self.cmds, &mut self.cmds_open) => Step::Cmd(c),
            };
            match step {
                Step::Cmd(Command::Send(f)) => {
                    queue(&mut self.pending, self.cfg.max_pending_frames, f);
                }
                Step::Cmd(Command::Request { reply, .. }) => {
                    let _ = reply.send(Err(RequestError::NotConnected));
                }
                // Skips a retry delay; no reason to overrun the bound.
                Step::Cmd(Command::Reconnect) if until.is_some() => return None,
                Step::Cmd(Command::Reconnect) => {}
                Step::Cmd(Command::Shutdown) => {
                    return Some(End::Terminal(TerminalReason::Shutdown));
                }
                _ => return Some(End::Gone),
            }
        }
    }

    async fn session(&mut self, url: String) -> End {
        let request = ConnectRequest {
            url,
            headers: self.cfg.headers(),
        };
        let deadline = Instant::now() + self.cfg.establish_timeout;
        let sock = match self.open(&request, deadline).await {
            Ok(s) => s,
            Err(end) => return end,
        };
        let mut conn = Conn {
            sock,
            url: request.url,
            key: None,
            authed: false,
            ping: None,
            pong_deadline: None,
            unanswered_since: None,
            misses: 0,
            reping_at: None,
            last_pong_wall: SystemTime::now(),
            requests: HashMap::new(),
            pulls: HashMap::new(),
            backlog: HashMap::new(),
            paused: false,
        };
        let end = self.session_loop(&mut conn, deadline).await;
        // Every request still waiting on this socket fails now.
        for (_, reply) in conn.requests.drain() {
            let _ = reply.send(Err(RequestError::SocketClosed));
        }
        end
    }

    async fn session_loop(&mut self, conn: &mut Conn<C::Socket>, deadline: Instant) -> End {
        let budget = self.budget.clone();
        loop {
            // Stop reading at the bound, unless an answer is waited for.
            let paused = budget.full() && {
                conn.requests.retain(|_, r| !r.is_closed());
                conn.requests.is_empty()
            };
            if conn.paused && !paused {
                conn.resume_keepalive();
            }
            conn.paused = paused;
            let pong_deadline = conn.pong_deadline.filter(|_| !paused);
            let reping_at = conn.reping_at.filter(|_| !paused);
            let step = tokio::select! {
                () = self.events.closed() => Step::Gone,
                () = sleep_until(deadline), if !conn.authed => Step::EstablishTimeout,
                () = sleep_until(pong_deadline.unwrap_or(deadline)), if pong_deadline.is_some() => {
                    Step::PongMissed
                }
                () = sleep_until(reping_at.unwrap_or(deadline)), if reping_at.is_some() => {
                    Step::Reping
                }
                () = tick(&mut conn.ping), if !paused => Step::Ping,
                c = next_cmd(&mut self.cmds, &mut self.cmds_open) => Step::Cmd(c),
                () = budget.room(), if paused => Step::Room,
                m = conn.sock.recv(), if !paused => Step::Msg(m),
            };
            if let Some(end) = self.step(conn, step).await {
                return end;
            }
        }
    }

    /// Connect before `deadline`, still answering commands.
    async fn open(
        &mut self,
        request: &ConnectRequest,
        deadline: Instant,
    ) -> Result<C::Socket, End> {
        let fut = timeout_at(deadline, self.connector.connect(request));
        tokio::pin!(fut);
        loop {
            let step = tokio::select! {
                r = &mut fut => {
                    return r.take_ok().map_err(|reason| End::Retry {
                        reason,
                        authenticated: false,
                    });
                }
                () = self.events.closed() => Step::Gone,
                c = next_cmd(&mut self.cmds, &mut self.cmds_open) => Step::Cmd(c),
            };
            match step {
                Step::Cmd(Command::Send(f)) => {
                    queue(&mut self.pending, self.cfg.max_pending_frames, f);
                }
                Step::Cmd(Command::Request { reply, .. }) => {
                    let _ = reply.send(Err(RequestError::NotConnected));
                }
                Step::Cmd(Command::Reconnect) => {
                    log::debug!("realtime: already connecting");
                }
                Step::Cmd(Command::Shutdown) => {
                    return Err(End::Terminal(TerminalReason::Shutdown));
                }
                _ => return Err(End::Gone),
            }
        }
    }

    /// Handle one wake-up; `Some` ends the connection.
    async fn step(&mut self, conn: &mut Conn<C::Socket>, step: Step) -> Option<End> {
        let authed = conn.authed;
        let retry = |reason| {
            Some(End::Retry {
                reason,
                authenticated: authed,
            })
        };
        match step {
            Step::Gone => {
                let _ = conn.sock.send(close_msg(1000)).await;
                Some(End::Gone)
            }
            Step::Room => None,
            Step::EstablishTimeout => retry(DisconnectReason::EstablishTimeout),
            Step::PongMissed => {
                conn.pong_deadline = None;
                if conn.misses >= self.cfg.pong_retries {
                    return retry(DisconnectReason::PingTimeout);
                }
                conn.misses += 1;
                log::info!(
                    "realtime: no pong, pinging again ({}/{})",
                    conn.misses,
                    self.cfg.pong_retries
                );
                conn.reping_at = Some(Instant::now() + self.cfg.reping_delay);
                None
            }
            Step::Reping => {
                conn.reping_at = None;
                self.ping(conn).await.err().and_then(retry)
            }
            Step::Ping => {
                // One ping in flight at a time, as in the official client.
                if conn.pong_deadline.is_some() || conn.reping_at.is_some() {
                    return None;
                }
                let since_pong = SystemTime::now()
                    .duration_since(conn.last_pong_wall)
                    .unwrap_or_default();
                if self
                    .cfg
                    .ping_max_timeout
                    .is_some_and(|max| since_pong > max)
                {
                    log::info!("realtime: last pong {since_pong:?} ago, reconnecting");
                    let _ = conn.sock.send(close_msg(1000)).await;
                    return retry(DisconnectReason::StalePong);
                }
                self.ping(conn).await.err().and_then(retry)
            }
            Step::Cmd(Command::Reconnect) => {
                let _ = conn.sock.send(close_msg(1000)).await;
                retry(DisconnectReason::Requested)
            }
            Step::Cmd(Command::Shutdown) => {
                let _ = conn.sock.send(close_msg(1000)).await;
                Some(End::Terminal(TerminalReason::Shutdown))
            }
            Step::Cmd(Command::Send(f)) => {
                if !authed {
                    queue(&mut self.pending, self.cfg.max_pending_frames, f);
                    return None;
                }
                conn.send(&f).await.err().and_then(retry)
            }
            Step::Cmd(Command::Request {
                frame,
                req_id,
                reply,
            }) => {
                if !authed {
                    let _ = reply.send(Err(RequestError::NotConnected));
                    return None;
                }
                // Drop entries whose caller gave up (timed out).
                conn.requests.retain(|_, r| !r.is_closed());
                if let Err(e) = conn.send(&frame).await {
                    let _ = reply.send(Err(RequestError::SocketClosed));
                    return retry(e);
                }
                conn.requests.insert(req_id, reply);
                None
            }
            Step::Msg(None) => retry(DisconnectReason::Eof),
            Step::Msg(Some(Err(e))) => retry(DisconnectReason::Io(e.to_string())),
            Step::Msg(Some(Ok(WsMessage::Text(t)))) => {
                log::debug!("realtime: ignoring text message ({} bytes)", t.len());
                None
            }
            Step::Msg(Some(Ok(WsMessage::Close(c)))) => {
                let (code, reason) = c.map_or((None, String::new()), |c| (Some(c.code), c.reason));
                if let Some(code) = code.filter(|c| self.cfg.terminal_close_codes.contains(c)) {
                    return Some(End::Terminal(TerminalReason::ServerClosed { code, reason }));
                }
                retry(DisconnectReason::Closed { code, reason })
            }
            Step::Msg(Some(Ok(WsMessage::Binary(bytes)))) => self.on_frame(conn, &bytes).await,
        }
    }

    /// A binary frame, and the reconnect when it took a full client past twice the bound.
    async fn on_frame(&mut self, conn: &mut Conn<C::Socket>, bytes: &[u8]) -> Option<End> {
        // Only a waiting request keeps a full client reading.
        let was_full = self.budget.full();
        let end = self.on_binary(conn, bytes).await;
        if end.is_none() && was_full && self.budget.overrun() {
            log::warn!("realtime: the consumer is too far behind; reconnecting");
            let _ = conn.sock.send(close_msg(1000)).await;
            return Some(End::Retry {
                reason: DisconnectReason::Backlog,
                authenticated: conn.authed,
            });
        }
        end
    }

    async fn on_binary(&mut self, conn: &mut Conn<C::Socket>, bytes: &[u8]) -> Option<End> {
        let retry = |reason| {
            Some(End::Retry {
                reason,
                authenticated: conn.authed,
            })
        };
        let decoded = event::guarded(|| Frame::decode(bytes)).unwrap_or(Err(WsError::Unreadable));
        let frame = match decoded {
            Ok(f) => f,
            Err(e) => {
                self.note_undecodable(None, bytes.len());
                self.emit(RealtimeEvent::FrameError {
                    cmd: None,
                    sub_cmd: None,
                    error: e.to_string(),
                });
                return None;
            }
        };
        match frame.cmd {
            cmd::AUTHEN => {
                let (key, auth) = match handshake(&frame) {
                    Ok(v) => v,
                    Err(e) => return retry(DisconnectReason::Handshake(e)),
                };
                conn.key = Some(key);
                if conn.authed {
                    return None; // a repeated cmd 1 only refreshes the key
                }
                conn.authed = true;
                let info = auth.as_ref().map(AuthInfo::parse).unwrap_or_default();
                if !self.emit(RealtimeEvent::Connected {
                    url: conn.url.clone(),
                    auth,
                }) {
                    return Some(End::Gone);
                }
                let fail = |reason| {
                    Some(End::Retry {
                        reason,
                        authenticated: true,
                    })
                };
                // The official client pings right after AUTHEN (capture web-1: +6 ms).
                if let Err(e) = self.ping(conn).await {
                    return fail(e);
                }
                while let Some(f) = self.pending.pop_front() {
                    if let Err(e) = conn.send(&f).await {
                        return fail(e);
                    }
                }
                if self.cfg.pull_queues {
                    for q in info.queues {
                        // Until its backlog is in, a push cursor of the queue
                        // would skip what is still to be pulled.
                        conn.backlog.insert(q, None);
                        let from = self.cfg.queue_store.last_id(q);
                        if let Err(e) = self.pull(conn, q, true, 0, from).await {
                            return fail(e);
                        }
                    }
                }
                let period = info.ping_interval.unwrap_or(self.cfg.ping_interval);
                let mut i = tokio::time::interval_at(Instant::now() + period, period);
                i.set_missed_tick_behavior(MissedTickBehavior::Delay);
                conn.ping = Some(i);
                None
            }
            cmd::PING => {
                // The pong echoes the ping's eventId. A pong for any ping of
                // the current unanswered run counts; one without an id is
                // taken as an answer too.
                let id = event::guarded(|| pong_event_id(&frame, conn.key.as_ref())).flatten();
                let answers = match (id, conn.unanswered_since) {
                    (_, None) => false,
                    (None, Some(_)) => true,
                    (Some(id), Some(first)) => id >= first,
                };
                if answers {
                    conn.pong_deadline = None;
                    conn.unanswered_since = None;
                    conn.reping_at = None;
                    conn.misses = 0;
                    conn.last_pong_wall = SystemTime::now();
                }
                None
            }
            cmd::PING_ACTIVE => {
                // Bare `{}` reply to a keep-active; nothing to correlate.
                log::trace!("realtime: keep-active reply");
                None
            }
            cmd::MAX_CONNECTION => {
                let _ = conn.sock.send(close_msg(1000)).await;
                Some(End::Terminal(TerminalReason::SessionTakenOver))
            }
            _ => self.on_data(conn, &frame).await,
        }
    }

    /// A non-control frame: answer a pending request, continue pulls, emit
    /// events and the cursors they end at.
    async fn on_data(&mut self, conn: &mut Conn<C::Socket>, frame: &Frame) -> Option<End> {
        let error = |e: &WsError| RealtimeEvent::FrameError {
            cmd: Some(frame.cmd),
            sub_cmd: Some(frame.sub_cmd),
            error: e.to_string(),
        };
        let (req_id, data) = match event::decode_body(frame, conn.key.as_ref()) {
            Ok(Body::Bare(v)) => (None, Ok(v)),
            Ok(Body::Data { req_id, data }) => (req_id, data),
            Err(e) => {
                self.note_undecodable(Some((frame.cmd, frame.sub_cmd)), frame.payload.len());
                return (!self.emit(error(&e))).then_some(End::Gone);
            }
        };
        if let Some(reply) = req_id.as_ref().and_then(|r| conn.requests.remove(r)) {
            let _ = reply.send(data.map_err(|e| match e {
                WsError::Server { code, message } => RequestError::Server { code, message },
                other => RequestError::Server {
                    code: -1,
                    message: other.to_string(),
                },
            }));
            return None;
        }
        let data = match data {
            Ok(d) => d,
            Err(e) => {
                // A server error answer is decoded well enough.
                if !matches!(e, WsError::Server { .. }) {
                    self.note_undecodable(Some((frame.cmd, frame.sub_cmd)), frame.payload.len());
                }
                return (!self.emit(error(&e))).then_some(End::Gone);
            }
        };
        for queue in event::evicted_queues(&data) {
            log::warn!("realtime: the server dropped items of queue {queue} (it was full)");
        }
        let mut cursors = event::queue_cursors(&data);
        let has_cursors = !cursors.is_empty();
        let pull = req_id.as_ref().and_then(|r| conn.pulls.remove(r));
        let pulled = pull.as_ref().map(|p| p.queue);
        cursors.retain(|(queue, last_id)| match conn.backlog.get_mut(queue) {
            Some(held) if pulled != Some(*queue) => {
                *held = Some(last_id.clone());
                false
            }
            _ => true,
        });
        let mut finished = false;
        if let Some(pull) = pull {
            match self.continue_pull(conn, pull, &data).await {
                Ok(done) => {
                    if let Some(queue) = done
                        && let Some(held) = conn.backlog.remove(&queue)
                    {
                        finished = true;
                        cursors.extend(held.map(|last_id| (queue, last_id)));
                    }
                }
                Err(e) => {
                    return Some(End::Retry {
                        reason: e,
                        authenticated: true,
                    });
                }
            }
        }
        let cursors = (has_cursors || finished).then_some(cursors);
        let bytes = delivery::weight(&data).saturating_mul(2);
        let events = event::classify(frame.cmd, frame.sub_cmd, data);
        (!self.emit_frame(events, bytes, cursors)).then_some(End::Gone)
    }

    /// A frame that is passed over: a later frame's cursor goes past what it held. Nothing
    /// of its content is logged.
    fn note_undecodable(&mut self, cmd: Option<(u16, u8)>, len: usize) {
        self.undecodable += 1;
        let cmd = cmd.map_or_else(|| "?".to_owned(), |(c, s)| format!("{c}/{s}"));
        log::warn!(
            "realtime: a frame could not be decoded (cmd {cmd}, {len} bytes); {} so far",
            self.undecodable
        );
    }

    async fn ping(&mut self, conn: &mut Conn<C::Socket>) -> Result<(), DisconnectReason> {
        let id = now_ms().max(self.last_event_id + 1);
        self.last_event_id = id;
        conn.send(&Frame::ping(id)).await?;
        conn.unanswered_since.get_or_insert(id);
        conn.pong_deadline = Some(Instant::now() + self.cfg.pong_timeout);
        Ok(())
    }

    /// Send `{first, reqId, lastId, preIds}` on the queue's own cmd/subCmd.
    async fn pull(
        &mut self,
        conn: &mut Conn<C::Socket>,
        queue: QueueId,
        first: bool,
        round: u32,
        last_id: Option<String>,
    ) -> Result<(), DisconnectReason> {
        let req_id = self.req_ids.next();
        let body = PullBody {
            first,
            req_id: &req_id,
            last_id: LastId::from_store(last_id.clone()),
            pre_ids: [],
        };
        let frame = Frame::json(queue.cmd, queue.sub_cmd, &body)
            .map_err(|e| DisconnectReason::Io(e.to_string()))?;
        conn.send(&frame).await?;
        conn.pulls.insert(
            req_id,
            Pull {
                queue,
                round,
                sent_last_id: last_id,
            },
        );
        Ok(())
    }

    /// Pull again while the answer says `more` and the cursor moved, from the
    /// cursor of the answer (Zalo PC does not wait to have saved it either).
    /// `Some(queue)` once the queue's backlog is in.
    async fn continue_pull(
        &mut self,
        conn: &mut Conn<C::Socket>,
        pull: Pull,
        data: &Value,
    ) -> Result<Option<QueueId>, DisconnectReason> {
        if !event::flag(data.get("more")) {
            return Ok(Some(pull.queue));
        }
        let now = event::queue_cursors(data)
            .into_iter()
            .find_map(|(q, last_id)| (q == pull.queue).then_some(last_id));
        if pull.round >= self.cfg.max_pull_rounds || now.is_none() || now == pull.sent_last_id {
            log::debug!(
                "realtime: queue {} has more that is not pulled now",
                pull.queue
            );
            return Ok(None);
        }
        self.pull(conn, pull.queue, false, pull.round + 1, now)
            .await?;
        Ok(None)
    }
}

/// An outstanding queue pull.
struct Pull {
    queue: QueueId,
    round: u32,
    sent_last_id: Option<String>,
}

/// State of one open socket.
struct Conn<S> {
    sock: S,
    url: String,
    key: Option<CipherKey>,
    /// cmd 1 seen.
    authed: bool,
    /// Started after authentication.
    ping: Option<Interval>,
    /// When the pong of the ping in flight is due.
    pong_deadline: Option<Instant>,
    /// eventId of the first ping not answered yet.
    unanswered_since: Option<u64>,
    /// Missed pongs in a row (re-pings sent).
    misses: u32,
    /// When to ping again after a missed pong.
    reping_at: Option<Instant>,
    /// Wall-clock time of the last pong (or of the connect).
    last_pong_wall: SystemTime,
    /// Pending [`RealtimeHandle::request`]s by `reqId`.
    requests: HashMap<String, Reply>,
    /// Pending queue pulls by `reqId`.
    pulls: HashMap<String, Pull>,
    /// Queues whose backlog is not all pulled yet, with the newest cursor a
    /// push gave meanwhile.
    backlog: HashMap<QueueId, Option<String>>,
    /// Not reading: the consumer is at the bound.
    paused: bool,
}

impl<S: Socket> Conn<S> {
    /// Pongs were not read while paused: none of them is overdue.
    fn resume_keepalive(&mut self) {
        self.pong_deadline = None;
        self.unanswered_since = None;
        self.reping_at = None;
        self.misses = 0;
        self.last_pong_wall = SystemTime::now();
    }

    async fn send(&mut self, frame: &Frame) -> Result<(), DisconnectReason> {
        self.sock
            .send(WsMessage::Binary(frame.encode()))
            .await
            .map_err(|e| DisconnectReason::Io(e.to_string()))
    }
}

/// `Result` of `timeout_at(connect)` flattened into a disconnect reason.
trait TakeOk<S> {
    fn take_ok(self) -> Result<S, DisconnectReason>;
}

impl<S> TakeOk<S> for Result<Result<S, SocketError>, tokio::time::error::Elapsed> {
    fn take_ok(self) -> Result<S, DisconnectReason> {
        match self {
            Ok(Ok(s)) => Ok(s),
            Ok(Err(SocketError::HttpStatus(s))) => Err(DisconnectReason::HttpStatus(s)),
            Ok(Err(e)) => Err(DisconnectReason::Connect(e.to_string())),
            Err(_) => Err(DisconnectReason::EstablishTimeout),
        }
    }
}

/// cmd 1: the key is required; the decoded `data` (inner envelope stripped)
/// is best effort, except that a non-zero `error_code` (outer or inner) fails
/// the handshake.
fn handshake(frame: &Frame) -> Result<(CipherKey, Option<Value>), String> {
    event::guarded(|| read_handshake(frame)).unwrap_or_else(|| Err(WsError::Unreadable.to_string()))
}

fn read_handshake(frame: &Frame) -> Result<(CipherKey, Option<Value>), String> {
    let key = ws::cipher_key_from_auth(frame).map_err(|e| e.to_string())?;
    let auth = match ws::decode_inbound(frame, Some(&key)) {
        Ok(Inbound::Data(v)) => Some(v),
        Ok(Inbound::Bare(_)) => None,
        Err(e @ WsError::Server { .. }) => return Err(e.to_string()),
        Err(e) => {
            log::warn!(
                "realtime: handshake data did not decode: {}",
                zalo_redact::scrub(&e.to_string())
            );
            None
        }
    };
    Ok((key, auth))
}

/// The pong's `eventId`. On the wire the pong is the bare `{eventId}` that
/// was sent (capture web-1); an envelope with `eventId` in `data` (zca-js's
/// assumption) is accepted too. `None` if absent.
fn pong_event_id(frame: &Frame, key: Option<&CipherKey>) -> Option<u64> {
    fn find(v: &Value) -> Option<u64> {
        let id = |v: &Value| match v {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        };
        v.get("eventId")
            .and_then(id)
            .or_else(|| v.get("data").and_then(|d| d.get("eventId")).and_then(id))
    }
    match ws::decode_inbound(frame, key).ok()? {
        Inbound::Bare(v) | Inbound::Data(v) => find(&v),
    }
}
