//! `RealBackend` against zalo-client's scripted transport and zalo-realtime's fake connector,
//! driven through the model the way the app drives it. No network.

use history::*;
use reactions::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use zalo_call_media::PcmQueue;

use serde_json::{Value, json};
use zalo_client::api::pins::{
    GetFriendPins, GetGroupPins, INVALID_BOARD_VERSION, PinGroupMessage, UnpinFriendTopics,
    UnpinGroupTopic,
};
use zalo_client::api::unverified::{GroupReact, React};
use zalo_client::api::{
    ApiCall, DecryptGlobalIds, GetFriends, GetGroupInfo, GetGroupList, GetGroupRecent, GetLastMsgs,
    GetMe, GetMiniProfiles, GetUnreadMarks, GroupDelivered, ListArchived, ListHidden, ListPinned,
    SendGroupText, SubtabSeen,
};
use zalo_client::http::{HttpRequest, HttpResponse};
use zalo_client::imei::{DeviceId, zalo_pc_user_agent};
use zalo_client::login::qr::QrOptions;
use zalo_client::roster::Remembered;
use zalo_client::sync2::{
    HistoryStore, IDENTITY_FILE, SyncResult, SyncedConversation, SyncedMessage,
};
use zalo_client::testing::{ScriptedTransport, TempDir};
use zalo_client::{CookieJar, DomainType, HostMap, Session, SessionCodec};
use zalo_realtime::testing::{FakeConnector, FakeServer, ServerConn, fake_connector};
use zalo_realtime::{MemoryQueueStore, QueueStore, RealtimeConfig, RetryPolicy};
use zalor_model::{
    ChatTab, ClientEvent, Command, ConnectionState, ConvId, ConversationKind, DeliveryStatus,
    ListEntry, ListEvent, MsgId, QrImage, Session as ModelSession, State, SyncPhase, Timestamp,
    UserId,
};
use zalor_ui::CommandSink as _;

use super::call::{AudioGuard, AudioIo, CpalIo};
use super::map::{GROUP_HISTORY_HIDDEN, ONE_TO_ONE_HISTORY, TAKEN_OVER};
use super::{Platform, RealBackend};
use crate::backend::{ClientThread, TokioCommandSink};

/// The scripted client's sound device: a microphone and a speaker that carry silence.
pub(super) struct TestAudio;

impl TestAudio {
    pub(super) fn instead_of(_system: CpalIo) -> Self {
        Self
    }
}

impl AudioIo for TestAudio {
    fn start(
        &mut self,
        _mic: PcmQueue,
        _speaker: PcmQueue,
        _errors: UnboundedSender<String>,
        _ask: bool,
    ) -> Box<dyn AudioGuard> {
        Box::new(())
    }
}

const ENK: &str = "AAECAwQFBgcICQoLDA0ODw==";
const UID: &str = "100";
const AUTH: &str = "https://wpa.zaloapp.com";
const SCAN: &str = "https://qr.test/scan?code=C1";
const CFIRM: &str = "https://qr.test/confirm?code=C1";
const WS: &str = "wss://ws1-msg.chat.zalo.me";
/// Far above what anything here takes: a stalled disk must not fail a test, only a real hang.
const WAIT: Duration = Duration::from_mins(1);

fn host(d: DomainType) -> String {
    format!("https://{}.test", d.service_key().replace('_', "-"))
}

fn url<C: ApiCall>() -> String {
    format!("{}{}", host(C::DOMAIN), C::PATH)
}

fn service_map() -> Value {
    DomainType::ALL
        .iter()
        .filter(|d| **d != DomainType::Auth)
        .map(|d| (d.service_key().to_owned(), json!([host(*d)])))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn ok(data: &Value) -> String {
    json!({"error_code": 0, "error_message": "", "data": data}).to_string()
}

fn cipher() -> SessionCodec {
    SessionCodec::from_enk(ENK).unwrap()
}

/// A session-encrypted envelope whose inner `data` is `data`.
fn encrypted(data: &Value) -> String {
    let inner = json!({"error_code": 0, "error_message": "", "data": data});
    ok(&json!(cipher().cipher().encrypt(&inner.to_string())))
}

fn reply(body: String) -> HttpResponse {
    HttpResponse { status: 200, body }
}

/// The decrypted `params` of a session call.
fn params(req: &HttpRequest) -> Value {
    let p = req
        .url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .chain(req.form.iter().flatten().cloned())
        .find(|(k, _)| k == "params")
        .map(|(_, v)| v)
        .expect("params");
    serde_json::from_str(&cipher().cipher().decrypt(&p).unwrap()).unwrap()
}

fn device() -> DeviceId {
    DeviceId::generate(&zalo_pc_user_agent("linux", 25, 698), "box").unwrap()
}

fn stored_session(device: &DeviceId) -> Session {
    let jar = CookieJar::new();
    jar.set_session_cookie("SEK");
    let mut hosts = HostMap::from_login(&json!({"zpw_service_map_v3": service_map()}));
    hosts.ws = vec![WS.into()];
    Session {
        uid: UID.into(),
        imei: device.imei.clone(),
        zpw_enk: ENK.into(),
        cookies: jar.snapshot(),
        refresh_token: None,
        hosts,
        created_at: 0,
        socket_settings: None,
        send2me_id: None,
        extra_ver: None,
        task_setting: Some(serde_json::json!({"enable_feature": 1})),
        important_msg_config: None,
        pin_limits: None,
    }
}

/// A file in the data directory naming the folder the user chose to save files to.
const SAVE_DIR_FILE: &str = "save-dir";

/// While this file is in the data directory, sign-out waits before the account's files.
const HOLD_FILE: &str = "hold-sign-out";

/// While this file is in the data directory, the stored session cannot be read (a locked
/// keyring, a key store that does not answer).
const BROKEN_SESSION_FILE: &str = "broken-session";

/// While this file is in the data directory, there is a keyring.
const KEYRING_FILE: &str = "has-keyring";

struct TestPlatform {
    keyring: zalo_client::testing::MemorySecrets,
    store: Arc<Mutex<Option<Session>>>,
    /// How often the stored session was cleared.
    cleared: Arc<std::sync::atomic::AtomicUsize>,
    device: DeviceId,
    http: Arc<ScriptedTransport>,
    connector: FakeConnector,
    queues: Arc<MemoryQueueStore>,
    sync_root: PathBuf,
    /// The accounts remembered beside the stored session.
    parked: Arc<Mutex<Parked>>,
    gates: Arc<Gates>,
}

/// Put in a test's data directory to make the wait for a disappearing time short.
const SHORT_TTL_WAIT: &str = "short-ttl-wait";

impl TestPlatform {
    fn ttl_waits(&self) -> super::vanish::Waits {
        let short = self.sync_root.join(SHORT_TTL_WAIT).exists();
        super::vanish::Waits {
            bound: Duration::from_millis(if short { 100 } else { 30_000 }),
            pause: Duration::from_secs(if short { 60 } else { 1 }),
        }
    }
}

/// Holds the next call of its name until the test lets it go.
#[derive(Default)]
struct Gates {
    save_session: Gate,
    remembered: Gate,
}

#[derive(Default)]
struct Gate(Mutex<Option<GateEnds>>);

type GateEnds = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

impl Gate {
    /// The next call reports on the first end and waits for the second.
    fn hold(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered, at_gate) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        *self.0.lock().unwrap() = Some((entered, released));
        (at_gate, release)
    }

    fn pass(&self) {
        let gate = self.0.lock().unwrap().take();
        if let Some((entered, released)) = gate {
            let _ = entered.send(());
            let _ = released.recv_timeout(WAIT);
        }
    }
}

type Parked = std::collections::BTreeMap<String, (Session, Remembered)>;

impl Platform for TestPlatform {
    type Transport = Arc<ScriptedTransport>;
    type Connector = FakeConnector;

    fn e2ee_keyring(&self) -> Option<Arc<dyn zalo_client::session::SecretBackend>> {
        let there = self.sync_root.join(KEYRING_FILE).exists();
        there.then(|| Arc::new(self.keyring.clone()) as _)
    }

    fn load_session(&self) -> zalo_client::Result<Option<Session>> {
        if self.sync_root.join(BROKEN_SESSION_FILE).exists() {
            return Err(zalo_client::Error::Storage("the keyring is locked".into()));
        }
        Ok(self.store.lock().unwrap().clone())
    }

    fn save_session(&self, session: &Session) -> zalo_client::Result<()> {
        self.gates.save_session.pass();
        *self.store.lock().unwrap() = Some(session.clone());
        Ok(())
    }

    fn clear_session(&self) -> zalo_client::Result<()> {
        self.cleared
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.store.lock().unwrap() = None;
        Ok(())
    }

    fn remembered(&self) -> Vec<Remembered> {
        self.gates.remembered.pass();
        let parked = self.parked.lock().unwrap();
        parked.values().map(|(_, label)| label.clone()).collect()
    }

    fn park_session(&self, label: &Remembered) -> zalo_client::Result<()> {
        if let Some(s) = self.store.lock().unwrap().clone() {
            let label = label.clone();
            self.parked
                .lock()
                .unwrap()
                .insert(s.uid.clone(), (s, label));
        }
        Ok(())
    }

    fn activate_session(&self, uid: &str) -> zalo_client::Result<()> {
        let current = self.store.lock().unwrap().clone();
        if current.as_ref().is_some_and(|s| s.uid == uid) {
            self.parked.lock().unwrap().remove(uid);
            return Ok(());
        }
        let next = self.parked.lock().unwrap().remove(uid);
        let Some((session, _)) = next else {
            return Err(zalo_client::Error::Storage("not remembered".into()));
        };
        if let Some(s) = current {
            let label = Remembered {
                uid: s.uid.clone(),
                name: String::new(),
                avatar_url: None,
            };
            self.parked
                .lock()
                .unwrap()
                .entry(s.uid.clone())
                .or_insert((s, label));
        }
        *self.store.lock().unwrap() = Some(session);
        Ok(())
    }

    fn unpark_session(&self, uid: &str) {
        let active = self.store.lock().unwrap().as_ref().map(|s| s.uid.clone());
        if active.as_deref() == Some(uid) {
            self.parked.lock().unwrap().remove(uid);
        }
    }

    fn forget_session(&self, uid: &str) -> zalo_client::Result<()> {
        self.parked.lock().unwrap().remove(uid);
        let mut store = self.store.lock().unwrap();
        if store.as_ref().is_some_and(|s| s.uid == uid) {
            *store = None;
        }
        Ok(())
    }

    fn login_device(&self) -> zalo_client::Result<DeviceId> {
        Ok(self.device.clone())
    }

    fn session_device(&self, session: &Session) -> DeviceId {
        DeviceId::for_session(Some(self.device.clone()), session)
    }

    fn save_device(&self, _: &DeviceId) -> zalo_client::Result<()> {
        Ok(())
    }

    fn transport(&self, _: &str, _: CookieJar) -> Result<Arc<ScriptedTransport>, String> {
        Ok(self.http.clone())
    }

    fn connector(&self) -> FakeConnector {
        self.connector.clone()
    }

    fn queue_store(&self, _: &str) -> Arc<dyn QueueStore> {
        self.queues.clone()
    }

    fn clear_queue_store(&self, uid: Option<&str>) {
        if let Some(uid) = uid {
            let _ = std::fs::remove_file(self.sync_root.join("queues").join(format!("{uid}.json")));
        }
    }

    fn cache_dir(&self) -> Option<PathBuf> {
        Some(self.sync_root.join("cache"))
    }

    fn handoff_dirs(&self) -> Vec<PathBuf> {
        // A test keeps the removal half way while this file exists.
        let deadline = Instant::now() + WAIT;
        while self.sync_root.join(HOLD_FILE).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        vec![self.sync_root.join("shared-out")]
    }

    fn reminder_dir(&self) -> Option<PathBuf> {
        Some(self.sync_root.join("runtime"))
    }

    fn sync_root(&self) -> zalo_client::Result<PathBuf> {
        Ok(self.sync_root.clone())
    }

    fn qr_options(&self, device: &DeviceId) -> QrOptions {
        QrOptions {
            poll_delay: Duration::from_millis(1),
            server_hints: device.server_hints,
            // Used only where the server turns device linking on.
            trust_store: Some(Arc::new(zalo_client::login::trust::TrustStore::open(
                self.sync_root.join("trust.json"),
            ))),
            ..QrOptions::default()
        }
    }

    fn upload_chunk(&self) -> Option<usize> {
        Some(zalo_client::api::upload::CHUNK_SIZE)
    }

    fn outbox_limits(&self) -> super::outbox::Limits {
        super::outbox::Limits {
            gap: Duration::ZERO,
            retry: vec![Duration::from_millis(10)],
            check_after: Duration::from_millis(10),
            ttl: self.ttl_waits(),
            ..super::outbox::Limits::default()
        }
    }

    fn tune_realtime(&self, config: &mut RealtimeConfig) {
        config.retry = RetryPolicy {
            steps: vec![Duration::from_millis(10)],
            noise_percent: 0,
            ..RetryPolicy::default()
        };
    }

    fn downloads_dir(&self) -> Option<PathBuf> {
        let chosen = std::fs::read_to_string(self.sync_root.join(SAVE_DIR_FILE));
        Some(
            self.sync_root
                .join(chosen.as_deref().unwrap_or("Downloads")),
        )
    }

    fn open_dir(&self) -> PathBuf {
        self.sync_root.join("open")
    }

    /// Nothing is launched in tests; the file in [`Self::open_dir`] is the evidence.
    fn open_path(&self, _: &std::path::Path) -> Result<(), String> {
        Ok(())
    }
}

struct Harness {
    keyring: zalo_client::testing::MemorySecrets,
    state: State,
    events: std::sync::mpsc::Receiver<ClientEvent>,
    seen: Vec<ClientEvent>,
    commands: TokioCommandSink,
    client: Option<ClientThread>,
    http: Arc<ScriptedTransport>,
    server: FakeServer,
    store: Arc<Mutex<Option<Session>>>,
    /// The other remembered accounts.
    parked: Arc<Mutex<Parked>>,
    gates: Arc<Gates>,
    cleared: Arc<std::sync::atomic::AtomicUsize>,
    rt: tokio::runtime::Runtime,
    /// The platform's data directory (sync key, synced history).
    dir: TempDir,
    /// What `board/pin/list` answers (`LoadPins` of a group); 1-1 boards answer empty.
    group_pins: Arc<Mutex<Value>>,
    /// What `convlabel/get` answers: the server's labels. The chat list's load reads them in
    /// the background, so they are served by URL, never from the ordered script.
    labels: Arc<Mutex<Value>>,
}

impl Harness {
    /// Starts the backend with `stored` in the session store. `script` fills the HTTP queue
    /// before anything runs.
    fn start(
        stored: Option<Session>,
        device: &DeviceId,
        script: impl FnOnce(&ScriptedTransport),
    ) -> Self {
        Self::start_with(stored, device, script, |_| {})
    }

    /// [`Self::start`], with `prepare` filling the data directory first.
    fn start_with(
        stored: Option<Session>,
        device: &DeviceId,
        script: impl FnOnce(&ScriptedTransport),
        prepare: impl FnOnce(&std::path::Path),
    ) -> Self {
        Self::start_over(
            Arc::new(MemoryQueueStore::new()),
            stored,
            device,
            script,
            prepare,
        )
    }

    /// [`Self::start_with`] over the queue cursors an earlier run left.
    fn start_over(
        queues: Arc<MemoryQueueStore>,
        stored: Option<Session>,
        device: &DeviceId,
        script: impl FnOnce(&ScriptedTransport),
        prepare: impl FnOnce(&std::path::Path),
    ) -> Self {
        let http = Arc::new(ScriptedTransport::new());
        // Opening a conversation loads its pin board; answered by route so the scripted queue
        // keeps its order.
        let group_pins = Arc::new(Mutex::new(
            json!({"items": [], "boardVersion": 0, "pinLimit": 10}),
        ));
        let pins = group_pins.clone();
        http.route(&url::<GetGroupPins>(), move |_| {
            let data = pins.lock().unwrap_or_else(PoisonError::into_inner).clone();
            // A test may set a whole refusal (`error_code`) instead of a board.
            if data.get("error_code").is_some() {
                return Ok(reply(data.to_string()));
            }
            Ok(reply(encrypted(&data)))
        });
        http.route(&url::<GetFriendPins>(), |_| {
            Ok(reply(encrypted(&json!({"data": [], "version": 0}))))
        });
        script(&http);
        // The reads that follow the chat list (labels, the server's mutes and nicknames) run in
        // the background, at times a test does not control. They are answered by URL (routes
        // are consulted before the ordered script), registered after the script's own routes
        // so a test can still answer them its way, and never take a reply the script queued.
        let labels = Arc::new(Mutex::new(
            json!({"labelData": "[]", "version": 0, "lastUpdateTime": 0}),
        ));
        let label_state = labels.clone();
        http.route(
            &url::<zalo_client::api::chat_actions::GetLabels>(),
            move |_| {
                let data = label_state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(reply(encrypted(&data)))
            },
        );
        http.route(&url::<zalo_client::api::GetMute>(), |_| {
            Ok(reply(encrypted(&json!({}))))
        });
        http.route(&url::<zalo_client::api::ListAliases>(), |_| {
            Ok(reply(encrypted(&json!({"items": []}))))
        });
        http.route(
            &url::<zalo_client::api::vanish::GetAutoDeleteConvers>(),
            |_| Ok(reply(encrypted(&json!({"convers": []})))),
        );
        http.route(
            &url::<zalo_client::api::block_sharing::GetBlockSharingConvers>(),
            |_| Ok(reply(encrypted(&json!({"convers": []})))),
        );
        let (connector, server) = fake_connector();
        let store = Arc::new(Mutex::new(stored));
        let dir = TempDir::new("zalor-desktop");
        prepare(dir.path());
        let cleared = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let keyring = zalo_client::testing::MemorySecrets::default();
        let parked: Arc<Mutex<Parked>> = Arc::default();
        let gates: Arc<Gates> = Arc::default();
        let platform = TestPlatform {
            keyring: keyring.clone(),
            parked: parked.clone(),
            gates: gates.clone(),
            store: store.clone(),
            cleared: cleared.clone(),
            device: device.clone(),
            http: http.clone(),
            connector,
            queues,
            sync_root: dir.path().to_owned(),
        };
        let (sink, events) = zalor_ui::event_channel();
        let (client, commands) = ClientThread::spawn(RealBackend::new(platform), sink).unwrap();
        Self {
            keyring,
            state: State::new(),
            events,
            seen: Vec::new(),
            commands,
            client: Some(client),
            http,
            server,
            store,
            parked,
            gates,
            cleared,
            rt: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            dir,
            group_pins,
            labels,
        }
    }

    fn send(&self, command: Command) {
        assert!(self.commands.send(command));
    }

    /// The labels the server holds from now on (`convlabel/get`).
    fn set_labels(&self, data: Value) {
        *self.labels.lock().unwrap_or_else(PoisonError::into_inner) = data;
    }

    /// Applies events (dispatching follow-ups, as the model thread does) until `done` holds.
    fn run_until(&mut self, what: &str, done: impl Fn(&State, &[ClientEvent]) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done(&self.state, &self.seen) {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = self.events.recv_timeout(left).unwrap_or_else(|_| {
                panic!(
                    "timed out waiting for {what}; events: {:#?}; requests: {:?}",
                    self.seen,
                    self.http
                        .requests()
                        .iter()
                        .map(|r| r.url.as_str().to_owned())
                        .collect::<Vec<_>>()
                )
            });
            self.seen.push(event.clone());
            for command in self.state.apply(event) {
                self.send(command);
            }
        }
    }

    /// Accepts the realtime connection and completes its handshake.
    fn accept(&mut self) -> ServerConn {
        let server = &mut self.server;
        self.rt
            .block_on(async { tokio::time::timeout(WAIT, server.connected()).await })
            .expect("no realtime connection")
            .expect("connector dropped")
    }

    /// Waits until `n` requests went to `prefix`, and returns them.
    fn requests_to(&self, prefix: &str, n: usize) -> Vec<HttpRequest> {
        let deadline = Instant::now() + WAIT;
        loop {
            let sent = self.http.requests_to(prefix);
            if sent.len() >= n {
                return sent;
            }
            assert!(
                Instant::now() < deadline,
                "expected {n} request(s) to {prefix}, got {}",
                sent.len()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The status of message `id` in `conv`.
    fn status(&self, conv: &ConvId, id: &str) -> Option<DeliveryStatus> {
        self.state
            .messages(conv)
            .and_then(|w| w.by_server_id(&MsgId::new(id)))
            .map(|m| m.status.clone())
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(client) = self.client.take() {
            client.join(Duration::from_secs(5));
        }
    }
}

fn me_reply(http: &ScriptedTransport) {
    http.push_ok(
        &url::<GetMe>(),
        200,
        &ok(&json!({"profile": {"userId": UID, "displayName": "Tôi", "phoneNumber": "84900"}})),
    );
}

/// The four calls of the chat list: group `g1` (2 unread), the 1-1 thread with friend `u3`.
fn chat_list_replies(http: &ScriptedTransport) {
    http.push_ok(
        &url::<ListHidden>(),
        200,
        &encrypted(&json!({"pin": null, "threads": []})),
    );
    chat_replies_after_hidden(http);
}

fn chat_replies_after_hidden(http: &ScriptedTransport) {
    http.push_ok(
        &url::<GetGroupList>(),
        200,
        &ok(&json!({"version": "1", "gridVerMap": {"g1": "3"}})),
    );
    http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &ok(&json!({"gridInfoMap": {"g1": {"groupId": "g1", "name": "Nhóm", "totalMember": 3}}})),
    );
    http.push_ok(
        &url::<GetLastMsgs>(),
        200,
        &ok(&json!({
            "groupMsgs": [{"msgId": "50", "cliMsgId": "1", "uidFrom": "u2", "idTo": "g1",
                "dName": "Bình", "msgType": "webchat", "content": "chào cả nhà",
                "ts": "1700000000050", "paramsExt": {"countUnread": 2}}],
            "msgs": [{"msgId": "60", "cliMsgId": "2", "uidFrom": "u3", "idTo": UID,
                "msgType": "webchat", "content": "hi", "ts": "1700000000060"}],
        })),
    );
    http.push_ok(
        &url::<GetFriends>(),
        200,
        &ok(&json!([{"userId": "u3", "displayName": "Ba"}])),
    );
}

fn g1() -> ConvId {
    ConvId::new("g:g1")
}

fn u3() -> ConvId {
    ConvId::new("u:u3")
}

/// A stored session, signed in, the chat list loaded and the realtime connection up.
fn restored() -> (Harness, ServerConn) {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        chat_list_replies(http);
        // Background calls whose timing the tests do not control.
        http.route(&url::<GroupDelivered>(), |_| Ok(reply(ok(&json!("")))));
        http.route(&url::<SubtabSeen>(), |_| {
            Ok(reply(ok(&json!({"status": 0}))))
        });
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    // The background reads that follow the chat list are done before the test goes on, so
    // none of their answers lands in the middle of what the test checks.
    h.run_until("the background reads", |_, seen| {
        let has = |f: fn(&ListEvent) -> bool| {
            seen.iter()
                .any(|e| matches!(e, ClientEvent::List(l) if f(l)))
        };
        has(|l| matches!(l, ListEvent::LabelsLoaded { .. }))
            && has(|l| matches!(l, ListEvent::MutesLoaded(_)))
            && has(|l| matches!(l, ListEvent::NicknamesLoaded(_)))
    });
    (h, conn)
}

/// A `groupMsgs[]` item with every key of a live `getrecentv2` response (values made up):
/// `content` a string (an object for photos), `propertyExt.ext` a JSON string, `uidFrom` "0" for
/// own messages, nulls for the unused parts.
/// A download still running at sign-out writes nothing afterwards.
#[test]
fn a_download_running_at_sign_out_writes_nothing() {
    let (mut h, _conn) = restored();
    let file = "https://file.test/held";
    let video = "https://video.test/held";
    let mut release_file = h.http.hold_bytes(file);
    let mut release_video = h.http.hold_bytes(video);
    h.http.serve_bytes(file, 200, b"old account".to_vec());
    h.http.serve_bytes(video, 200, b"old account".to_vec());
    let open = h.state.open_file(file, "a.pdf").expect("an open command");
    h.send(open);
    let fetch = h.state.request_video(video).expect("a fetch command");
    h.send(fetch);
    let deadline = Instant::now() + WAIT;
    while h.http.downloads().len() < 2 {
        assert!(Instant::now() < deadline, "the downloads did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    // Stopped: each download is dropped while it still waits for its bytes, so it can write
    // nothing. One left running would hold on and time this out.
    h.rt.block_on(async {
        tokio::time::timeout(WAIT, async {
            release_file.closed().await;
            release_video.closed().await;
        })
        .await
        .expect("a download was not stopped");
    });
    let root = h.dir.path();
    assert!(!root.join("media").join(UID).join("ZaloDownloads").exists());
    assert!(
        !root
            .join("download-index")
            .join(format!("{UID}.json"))
            .exists()
    );
    let videos = std::fs::read_dir(root.join("open").join("video"));
    assert_eq!(videos.map_or(0, Iterator::count), 0);
}

/// What a killed process left of its writes is removed at start, and nothing else.
#[test]
fn old_partial_downloads_are_swept_at_sign_in() {
    let device = device();
    let old = std::time::SystemTime::now() - Duration::from_hours(48);
    let folder = |root: &std::path::Path| root.join("media").join(UID).join("ZaloDownloads");
    let kept = [
        ".zalor-Ab12cd.part.pdf",
        ".zalor-mine.part",
        "a.part",
        "Ab12cd.part",
    ];
    let h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
        },
        |root| {
            std::fs::create_dir_all(folder(root)).unwrap();
            for name in kept
                .iter()
                .chain(&[".zalor-Ab12cd.part", ".zalor-Zz99yy.part"])
            {
                let file = std::fs::File::create(folder(root).join(name)).unwrap();
                if *name != ".zalor-Zz99yy.part" {
                    file.set_modified(old).unwrap();
                }
            }
        },
    );
    let gone = folder(h.dir.path()).join(".zalor-Ab12cd.part");
    let deadline = Instant::now() + WAIT;
    while gone.exists() {
        assert!(Instant::now() < deadline, "the old partial file stays");
        std::thread::sleep(Duration::from_millis(5));
    }
    for name in kept.iter().chain(&[".zalor-Zz99yy.part"]) {
        assert!(folder(h.dir.path()).join(name).exists(), "{name}");
    }
}

mod accounts;
mod all_at_once;
mod blocked_meanwhile;
mod catalog;
mod chat_list;
mod delivery;
mod e2ee;
mod e2ee_media;
mod e2ee_media_review;
mod e2ee_setup;
mod e2ee_trust;
mod expiry;
mod files;
mod gallery;
mod group_create;
mod group_invite;
mod history;
mod hostile;
mod list_cache;
mod local_ids;
mod media_rules;
mod message_actions;
mod outbox;
mod outbox_forced;
mod password_login;
mod profile_social;
mod quit_call;
mod reactions;
mod relink;
mod row_sync;
mod sign_out;
mod startup;
mod sync;
mod takeback;
mod todo_board;
mod ttl_random;
mod ttl_review;
mod two_copies;
mod unusable_session;
mod vanish_send;
mod versions;
