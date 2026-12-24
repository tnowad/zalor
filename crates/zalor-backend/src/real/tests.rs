//! `RealBackend` against zalo-client's scripted transport and zalo-realtime's fake connector,
//! driven through the model the way the app drives it. No network.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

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

use super::map::{GROUP_HISTORY_HIDDEN, ONE_TO_ONE_HISTORY, TAKEN_OVER};
use super::{Platform, RealBackend};
use crate::backend::{ClientThread, TokioCommandSink};

const ENK: &str = "AAECAwQFBgcICQoLDA0ODw==";
const UID: &str = "100";
const AUTH: &str = "https://wpa.zaloapp.com";
const SCAN: &str = "https://qr.test/scan?code=C1";
const CFIRM: &str = "https://qr.test/confirm?code=C1";
const WS: &str = "wss://ws1-msg.chat.zalo.me";
const WAIT: Duration = Duration::from_secs(10);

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

struct TestPlatform {
    store: Arc<Mutex<Option<Session>>>,
    /// How often the stored session was cleared.
    cleared: Arc<std::sync::atomic::AtomicUsize>,
    device: DeviceId,
    http: Arc<ScriptedTransport>,
    connector: FakeConnector,
    queues: Arc<MemoryQueueStore>,
    sync_root: PathBuf,
}

impl Platform for TestPlatform {
    type Transport = Arc<ScriptedTransport>;
    type Connector = FakeConnector;

    fn load_session(&self) -> zalo_client::Result<Option<Session>> {
        Ok(self.store.lock().unwrap().clone())
    }

    fn save_session(&self, session: &Session) -> zalo_client::Result<()> {
        *self.store.lock().unwrap() = Some(session.clone());
        Ok(())
    }

    fn clear_session(&self) -> zalo_client::Result<()> {
        self.cleared
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.store.lock().unwrap() = None;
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

    fn clear_queue_store(&self) {}

    fn sync_root(&self) -> zalo_client::Result<PathBuf> {
        Ok(self.sync_root.clone())
    }

    fn qr_options(&self, device: &DeviceId) -> QrOptions {
        QrOptions {
            poll_delay: Duration::from_millis(1),
            server_hints: device.server_hints,
            ..QrOptions::default()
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
        Some(self.sync_root.join("Downloads"))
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
    state: State,
    events: std::sync::mpsc::Receiver<ClientEvent>,
    seen: Vec<ClientEvent>,
    commands: TokioCommandSink,
    client: Option<ClientThread>,
    http: Arc<ScriptedTransport>,
    server: FakeServer,
    store: Arc<Mutex<Option<Session>>>,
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
        let http = Arc::new(ScriptedTransport::new());
        // Opening a conversation loads its pin board; answered by route so the scripted queue
        // keeps its order.
        let group_pins = Arc::new(Mutex::new(
            json!({"items": [], "boardVersion": 0, "pinLimit": 10}),
        ));
        let pins = group_pins.clone();
        http.route(&url::<GetGroupPins>(), move |_| {
            let data = pins.lock().unwrap_or_else(PoisonError::into_inner).clone();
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
        let platform = TestPlatform {
            store: store.clone(),
            cleared: cleared.clone(),
            device: device.clone(),
            http: http.clone(),
            connector,
            queues: Arc::new(MemoryQueueStore::new()),
            sync_root: dir.path().to_owned(),
        };
        let (sink, events) = zalor_ui::event_channel();
        let (client, commands) = ClientThread::spawn(RealBackend::new(platform), sink).unwrap();
        Self {
            state: State::new(),
            events,
            seen: Vec::new(),
            commands,
            client: Some(client),
            http,
            server,
            store,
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

/// The chat list as the PC client builds it: only conversations with a message (the group
/// `g2` without one gets no row), "My Documents", pins, the Other tab, hidden chats and
/// strangers folded into one line.
#[test]
fn chat_list_follows_the_pc_rules() {
    let device = device();
    let mut session = stored_session(&device);
    session.send2me_id = Some("cloud1".into());
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        http.push_ok(
            &url::<GetGroupList>(),
            200,
            &ok(&json!({"version": "1", "gridVerMap": {"g1": "3", "g2": "1"}})),
        );
        http.push_ok(
            &url::<GetGroupInfo>(),
            200,
            &ok(&json!({"gridInfoMap": {
                "g1": {"groupId": "g1", "name": "Nhóm", "totalMember": 3},
                "g2": {"groupId": "g2", "name": "Im lặng", "totalMember": 9}}})),
        );
        http.push_ok(
            &url::<GetLastMsgs>(),
            200,
            &ok(&json!({
                "groupMsgs": [
                    {"msgId": "50", "uidFrom": "u2", "idTo": "g1", "dName": "Bình",
                     "msgType": "chat.photo", "content": {"href": "https://p"},
                     "ts": "1700000000050"},
                    {"msgId": "51", "uidFrom": "u2", "idTo": "g-left", "msgType": "webchat",
                     "content": "outdated", "ts": "1700000000090"}],
                "msgs": [
                    {"msgId": "60", "uidFrom": "u3", "idTo": UID, "msgType": "webchat",
                     "content": "hi", "ts": "1700000000060"},
                    {"msgId": "70", "uidFrom": "u9", "idTo": UID, "msgType": "webchat",
                     "content": "mua không", "ts": "1700000000070"},
                    {"msgId": "80", "uidFrom": "u8", "idTo": UID, "msgType": "webchat",
                     "content": "bí mật", "ts": "1700000000080"}],
            })),
        );
        http.push_ok(
            &url::<GetFriends>(),
            200,
            &ok(&json!([{"userId": "u3", "displayName": "Ba"},
                        {"userId": "u8", "displayName": "Tám"}])),
        );
        http.push_ok(
            &url::<ListPinned>(),
            200,
            &ok(&json!({"conversations": ["gg1", "m1"], "otherTabConvs": [], "version": 1})),
        );
        http.push_ok(
            &url::<ListHidden>(),
            200,
            &ok(&json!({"pin": "x", "threads": [{"thread_id": "u8", "is_group": 0}]})),
        );
        http.push_ok(
            &url::<ListArchived>(),
            200,
            &ok(&json!({"items": [{"id": "u3", "type": 0}], "version": 2})),
        );
        http.push_ok(
            &url::<GetUnreadMarks>(),
            200,
            &ok(&json!({"data": "{\"convsGroup\":[],\"convsUser\":[]}", "status": 0})),
        );
        http.push_ok(
            &url::<GetMiniProfiles>(),
            200,
            &ok(&json!({"u9": {"userId": "u9", "zaloName": "Chín", "type": 0}})),
        );
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 4);
    let focused: Vec<String> = h
        .state
        .chat_list(ChatTab::Focused)
        .iter()
        .map(|e| match e {
            ListEntry::Conversation(c) => c.id.as_str().to_owned(),
            ListEntry::Strangers { count, newest, .. } => {
                format!("strangers {count} {}", newest.name)
            }
        })
        .collect();
    assert_eq!(focused, ["g:g1", "strangers 1 Chín", "u:cloud1"]);
    let group = h.state.conversation(&g1()).unwrap();
    assert!(group.is_pinned());
    assert_eq!(group.last_message.as_ref().unwrap().text, "[Image]");
    let cloud = h.state.conversation(&ConvId::new("u:cloud1")).unwrap();
    assert_eq!(cloud.name, "My Documents");
    assert_eq!(cloud.last_message, None);
    let other = h.state.chat_list(ChatTab::Other);
    assert!(matches!(other.as_slice(), [ListEntry::Conversation(c)] if c.id == u3()));
    assert!(h.state.conversation(&ConvId::new("g:g2")).is_none());
    assert!(
        h.state.conversation(&ConvId::new("u:u8")).is_none(),
        "hidden"
    );
}

#[test]
fn qr_login_reaches_the_chat_list() {
    let device = device();
    let mut h = Harness::start(None, &device, |http| {
        http.push_ok(
            &format!("{AUTH}/api/login/getServerInfo"),
            200,
            &ok(&json!({"zpw_service_map_v3": service_map()})),
        );
        http.push_ok(
            &format!("{AUTH}/api/login/reqqr"),
            200,
            &ok(&json!({"chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM,
                "base64_qr": "iVBORw0KGgo=", "qr_timeout": 120, "qr_retry": 3,
                "token_id": "zaloqr:v2_X"})),
        );
        http.push_ok(
            SCAN,
            200,
            &ok(&json!({"display_name": "Lan", "avatar": ""})),
        );
        http.push_with_cookies(
            CFIRM,
            200,
            &ok(&json!({"uid": UID, "zpw_sek": "SEK", "zpw_kt": "KT"})),
            &[],
        );
        http.push_ok(
            &format!("{AUTH}/api/login/getLoginInfo"),
            200,
            &ok(
                &json!({"uid": UID, "zpw_enk": ENK, "zpw_service_map_v3": service_map(),
                "zpw_ws": [WS], "settings": {"features": {"socket": {"ping_interval": 60000}, "task_setting": {"enable_feature": 1}}}}),
            ),
        );
        me_reply(http);
        chat_list_replies(http);
    });

    h.run_until("the QR code", |s, _| {
        matches!(s.session(), ModelSession::QrLogin(_))
    });
    match h.state.session() {
        ModelSession::QrLogin(q) => {
            assert_eq!(q.image, Some(QrImage::Png(b"\x89PNG\r\n\x1a\n".to_vec())));
        }
        other => panic!("{other:?}"),
    }
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert!(h.seen.iter().any(
        |e| matches!(e, ClientEvent::QrScanned { display_name, .. } if display_name == "Lan")
    ));
    let account = h.state.account().expect("signed in");
    assert_eq!(account.user_id, UserId::new(UID));
    assert_eq!(account.display_name, "Tôi");

    // The session was saved before signing in, with the confirm's zpw_sek.
    let saved = h.store.lock().unwrap().clone().expect("session saved");
    assert_eq!(saved.uid, UID);
    assert_eq!(saved.imei, device.imei);
    assert!(
        saved
            .cookies
            .iter()
            .any(|c| c.name == "zpw_sek" && c.value == "SEK")
    );
    assert_eq!(saved.socket_settings, Some(json!({"ping_interval": 60000})));

    let group = h.state.conversation(&g1()).unwrap();
    assert_eq!(group.name, "Nhóm");
    assert_eq!(group.unread, 2);
    assert_eq!(group.kind, ConversationKind::Group { member_count: 3 });
    assert_eq!(group.last_message.as_ref().unwrap().text, "chào cả nhà");
    assert_eq!(h.state.display_name(&UserId::new("u2")), "Bình");
    let direct = h.state.conversation(&u3()).unwrap();
    assert_eq!(direct.name, "Ba");
    assert_eq!(
        direct.kind,
        ConversationKind::Direct {
            peer: UserId::new("u3")
        }
    );

    // Realtime comes up with the new session's cookie and the device's user agent.
    let conn = h.accept();
    assert_eq!(conn.header("user-agent"), Some(device.user_agent.as_str()));
    assert!(conn.header("cookie").unwrap().contains("zpw_sek=SEK"));
    assert!(
        conn.request()
            .url
            .starts_with(&format!("{WS}/?zpw_ver=698&zpw_type=25&t="))
    );
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    assert_eq!(h.http.remaining(), 0);
}

#[test]
fn stored_session_signs_in_without_qr_and_loads_history() {
    let (mut h, _conn) = restored();
    assert!(h.http.requests_to(AUTH).is_empty(), "no login calls");
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::QrReady { .. }))
    );
    assert_eq!(h.state.account().unwrap().display_name, "Tôi");
    assert_eq!(h.state.account().unwrap().phone.as_deref(), Some("84900"));

    // Group history over getrecentv2 (a JSON document in a string, session-encrypted).
    let page = json!({"hasMore": 1, "groupMsgs": [
        {"msgId": "49", "cliMsgId": "7", "uidFrom": UID, "idTo": "g1", "msgType": "webchat",
         "content": "mine", "ts": "1700000000049"},
        {"msgId": "48", "cliMsgId": "6", "uidFrom": "u2", "idTo": "g1", "dName": "Bình",
         "msgType": "webchat", "content": "older", "ts": "1700000000048"},
    ]});
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &encrypted(&json!(page.to_string())),
    );
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("group history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 2)
    });
    let window = h.state.messages(&g1()).unwrap();
    assert!(window.has_older());
    let texts: Vec<_> = window
        .iter()
        .map(|m| (m.body.preview_text(), m.outgoing))
        .collect();
    assert_eq!(
        texts,
        [("older".to_owned(), false), ("mine".to_owned(), true)]
    );
    let sent = h.requests_to(&url::<GetGroupRecent>(), 1);
    assert_eq!(params(&sent[0])["groupId"], "g1");

    // 1-1 history is a placeholder, not an error.
    for command in h.state.open_conversation(&u3()) {
        h.send(command);
    }
    h.run_until("the 1-1 placeholder", |s, _| {
        s.messages(&u3()).is_some_and(|w| w.notice().is_some())
    });
    assert_eq!(
        h.state.messages(&u3()).unwrap().notice(),
        Some(ONE_TO_ONE_HISTORY)
    );
    assert!(h.state.last_error().is_none());
}

#[test]
fn group_send_is_reconciled_by_the_echo_and_the_ack() {
    let (mut h, conn) = restored();
    // The optimistic row first; the command is dispatched after the echo arrived, so the echo
    // (not the ack) is what reconciles it.
    let command = h
        .state
        .send_text(&g1(), "xin chào", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    conn.push(
        521,
        0,
        &json!({"lastActionId": "9", "groupMsgs": [{"msgId": "900",
            "cliMsgId": local_id.0.to_string(), "uidFrom": "0", "idTo": "g1",
            "msgType": "webchat", "content": "xin chào", "ts": "1800000000100",
            "cmd": 521, "st": 3, "at": 5}]}),
    );
    h.run_until("the echo", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| m.server_id == Some(MsgId::new("900")))
    });
    assert_eq!(h.status(&g1(), "900"), Some(DeliveryStatus::Sent));
    assert_eq!(
        h.state.messages(&g1()).unwrap().len(),
        1,
        "no duplicate row"
    );

    h.http
        .push_ok(&url::<SendGroupText>(), 200, &ok(&json!({"msgId": "900"})));
    h.send(command);
    h.run_until("the ack", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SendAcked { server_id, .. } if server_id.as_str() == "900"))
    });
    assert_eq!(h.state.messages(&g1()).unwrap().len(), 1);
    let sent = h.requests_to(&url::<SendGroupText>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["clientId"], json!(local_id.0));
    assert_eq!(p["grid"], "g1");
    assert_eq!(p["message"], "xin chào");

    // The echo is acknowledged with deliveredv2, as the web does.
    let receipts = h.requests_to(&url::<GroupDelivered>(), 1);
    let infos: Value =
        serde_json::from_str(params(&receipts[0])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["grid"], "g1");
    assert_eq!(infos["data"][0]["gmi"], "900");
    assert_eq!(infos["data"][0]["cmi"], local_id.0.to_string());

    // Receipts from the other members.
    conn.push(
        522,
        0,
        &json!({"delivereds": [{"msgId": "900", "seen": 0, "deliveredUids": ["u2"],
            "seenUids": [], "groupId": "g1", "mSTs": 1}]}),
    );
    h.run_until("delivered", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("900")))
            .is_some_and(|m| m.status == DeliveryStatus::Delivered)
    });
    conn.push(
        522,
        0,
        &json!({"delivereds": [{"msgId": "900", "seen": 1, "deliveredUids": [],
            "seenUids": ["u2"], "groupId": "g1", "mSTs": 2}]}),
    );
    h.run_until("seen", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("900")))
            .is_some_and(|m| m.status == DeliveryStatus::Seen)
    });
}

#[test]
fn incoming_realtime_messages_become_model_events() {
    let (mut h, conn) = restored();
    h.http.route(&url::<GetMiniProfiles>(), |req| {
        assert!(params(req)["friend_ids"].to_string().contains("u6"));
        Ok(reply(ok(
            &json!({"u6": {"userId": "u6", "zaloName": "Sáu"}}),
        )))
    });
    let unread_before = h.state.conversation(&g1()).unwrap().unread;
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1", "uidFrom": "u5", "idTo": "g1", "dName": "Năm",
             "msgType": "webchat", "content": "hello", "ts": "1800000000070"},
            {"msgId": "71", "cliMsgId": "2", "uidFrom": "u6", "idTo": "g1",
             "msgType": "chat.sticker", "content": {"title": ""}, "ts": "1800000000071"},
        ]}),
    );
    // 1-1 (unverified shape) is passed through too.
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "0",
            "msgType": "webchat", "content": "tin riêng", "ts": "1800000000080"}]}),
    );
    h.run_until("three messages", |_, seen| {
        seen.iter()
            .filter(|e| matches!(e, ClientEvent::MessageReceived { .. }))
            .count()
            == 3
    });
    assert_eq!(
        h.state.conversation(&g1()).unwrap().unread,
        unread_before + 2
    );
    assert_eq!(h.state.display_name(&UserId::new("u5")), "Năm");
    let preview = h
        .state
        .conversation(&g1())
        .unwrap()
        .last_message
        .clone()
        .unwrap();
    assert_eq!(preview.text, "[Sticker]", "a label, not the raw msgType");
    assert_eq!(preview.sender, UserId::new("u6"));
    let direct = h.state.conversation(&u3()).unwrap();
    assert_eq!(direct.last_message.as_ref().unwrap().text, "tin riêng");
    assert_eq!(direct.unread, 1);
    // The sender without a dName is looked up with getminiprofiles.
    h.run_until("the looked-up name", |s, _| {
        s.display_name(&UserId::new("u6")) == "Sáu"
    });
    // Both group messages get one batched delivery receipt.
    let receipts = h.requests_to(&url::<GroupDelivered>(), 1);
    let infos: Value =
        serde_json::from_str(params(&receipts[0])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["data"].as_array().unwrap().len(), 2);

    // Read on another device.
    conn.push(
        504,
        0,
        &json!({"clearUnreads": [{"idTo": "g1", "lastMsgId": "71", "lastCliMsgId": "2",
            "isGroup": 1, "type": 0, "sct": 0, "ts": "1800000000090"}]}),
    );
    h.run_until("unread cleared", |s, _| {
        s.conversation(&g1()).is_some_and(|c| c.unread == 0)
    });
    assert_eq!(h.state.conversation(&u3()).unwrap().unread, 1);

    // Opening the group marks it read: deliveredv2 with seen 1 for the newest message, and
    // subtab/seen.
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &encrypted(&json!(json!({"hasMore": 0, "groupMsgs": []}).to_string())),
    );
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| !w.is_loading_older())
    });
    h.send(Command::MarkRead {
        conv: g1(),
        up_to: MsgId::new("71"),
    });
    let seen = h.requests_to(&url::<SubtabSeen>(), 1);
    assert!(
        params(&seen[0])["msgInfos"]
            .as_str()
            .unwrap()
            .contains("\"71\"")
    );
    let receipts = h.requests_to(&url::<GroupDelivered>(), 2);
    let infos: Value =
        serde_json::from_str(params(&receipts[1])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["seen"], 1);
    assert_eq!(infos["data"][0]["gmi"], "71");
}

#[test]
fn session_taken_over_is_a_terminal_error() {
    let (mut h, conn) = restored();
    conn.take_over();
    h.run_until("terminated", |s, _| s.terminated().is_some());
    assert_eq!(h.state.terminated(), Some(TAKEN_OVER));
    assert_eq!(h.state.last_error(), Some(TAKEN_OVER));
    assert_eq!(h.state.connection(), ConnectionState::Offline);
    assert!(h.state.account().is_some(), "still signed in");
    assert!(!h.state.session_expired(), "a takeover is not an expiry");
    // No reconnect after a takeover.
    let mut server = std::mem::replace(&mut h.server, fake_connector().1);
    let again = h.rt.block_on(async {
        tokio::time::timeout(Duration::from_millis(300), server.accept()).await
    });
    assert!(again.is_err(), "the client reconnected after cmd 3000");
}

#[test]
fn media_is_downloaded_with_the_session_transport() {
    let (mut h, _conn) = restored();
    let ok_url = "https://ava.test/a.jpg";
    let missing = "https://ava.test/missing.jpg";
    h.http.serve_bytes(ok_url, 200, vec![0xff, 0xd8, 0xff]);
    h.http.serve_bytes(missing, 404, Vec::new());
    for url in [ok_url, missing, "file:///etc/passwd"] {
        let command = h.state.request_media(url).expect("a fetch command");
        h.send(command);
    }
    h.run_until("media answered", |s, _| {
        [ok_url, missing, "file:///etc/passwd"]
            .iter()
            .all(|u| !matches!(s.media(u), Some(zalor_model::Media::Pending)))
    });
    assert_eq!(
        h.state.take_media(ok_url).as_deref(),
        Some(&[0xff, 0xd8, 0xff][..])
    );
    assert_eq!(h.state.media(missing), Some(&zalor_model::Media::Failed));
    assert_eq!(
        h.state.media("file:///etc/passwd"),
        Some(&zalor_model::Media::Failed)
    );
    assert!(!h.http.downloads().iter().any(|u| u.starts_with("file:")));
}

/// A photo stored as JPEG XL on Zalo's CDN is fetched as JPEG: history in the live shape gives
/// an image body whose URL the fake transport serves as JPEG bytes.
#[test]
fn jxl_photos_are_fetched_as_jpeg() {
    let (mut h, _conn) = restored();
    let jpeg = "https://photo.test/gr/jpg/a/p.jpg";
    h.http.serve_bytes(jpeg, 200, vec![0xff, 0xd8, 0xff, 0xe0]);
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(
            &[live_shaped_item(
                "5003",
                "u2",
                &json!({"title": "", "href": "https://photo.test/gr/jxl/a/p.jxl",
                        "thumb": "https://photo.test/gr/jxl/a/p.jxl",
                        "params": "{\"width\":640,\"height\":480,\"convertible\":\"jxl\"}"}),
                "chat.photo",
            )],
            0,
            0,
            "5003",
        ),
    );
    open(&mut h, &g1());
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 1)
    });
    let window = h.state.messages(&g1()).unwrap();
    let zalor_model::MessageBody::Attachment(a) = &window.last().unwrap().body else {
        panic!("the photo is an attachment")
    };
    assert_eq!(
        a.kind,
        zalor_model::AttachmentKind::Image {
            width: 640,
            height: 480
        }
    );
    let preview = a.preview_url().unwrap().to_owned();
    assert_eq!(preview, jpeg);
    let command = h.state.request_media(&preview).expect("a fetch command");
    h.send(command);
    h.run_until("photo loaded", |s, _| {
        matches!(s.media(jpeg), Some(zalor_model::Media::Loaded(_)))
    });
    assert!(h.http.downloads().iter().all(|u| !u.contains(".jxl")));
}

/// Open downloads into the open folder (and would hand the file to the system); Save into the
/// downloads folder under a unique, safe name; failures become errors.
#[test]
fn files_are_opened_and_saved() {
    let (mut h, _conn) = restored();
    let video = "https://video.test/no/a/b";
    let gone = "https://file.test/gone";
    h.http.serve_bytes(video, 200, b"mp4 bytes".to_vec());
    h.http.serve_bytes(gone, 404, Vec::new());
    let open = h
        .state
        .open_file(video, "video.mp4")
        .expect("an open command");
    assert_eq!(
        h.state.open_file(video, "video.mp4"),
        None,
        "one download at a time"
    );
    assert!(h.state.is_downloading(video));
    h.send(open);
    h.run_until("opened", |s, _| !s.is_downloading(video));
    let opened = h
        .dir
        .path()
        .join("media")
        .join(UID)
        .join("ZaloDownloads")
        .join("video.mp4");
    assert_eq!(std::fs::read(&opened).unwrap(), b"mp4 bytes");
    assert_eq!(h.state.info(), None, "opening says nothing");

    let save = h
        .state
        .save_file(video, "../báo cáo.mp4")
        .expect("a save command");
    h.send(save);
    h.run_until("saved", |s, _| !s.is_downloading(video));
    let saved = h.dir.path().join("Downloads").join("_báo cáo.mp4");
    assert_eq!(std::fs::read(&saved).unwrap(), b"mp4 bytes");
    assert!(h.state.info().is_some_and(|i| i.contains("báo cáo.mp4")));

    let failing = h.state.save_file(gone, "x.pdf").expect("a save command");
    h.send(failing);
    h.run_until("failed", |s, _| !s.is_downloading(gone));
    assert!(
        h.state
            .last_error()
            .is_some_and(|e| e.contains("no longer on Zalo"))
    );
}

/// The in-app player's download lands in a temp file of its own with progress; a missing video
/// fails with a reason; the file is the caller's to delete.
#[test]
fn videos_download_to_a_temp_file_for_the_player() {
    let (mut h, _conn) = restored();
    let video = "https://video.test/no/clip";
    let gone = "https://video.test/gone";
    h.http.serve_bytes(video, 200, b"mp4 bytes".to_vec());
    h.http.serve_bytes(gone, 404, Vec::new());
    let command = h.state.request_video(video).expect("a fetch command");
    h.send(command);
    h.run_until("video ready", |s, _| {
        matches!(s.video(video), Some(zalor_model::VideoLoad::Ready(_)))
    });
    assert!(
        h.seen.iter().any(|e| matches!(
            e,
            ClientEvent::VideoProgress {
                done: 9,
                total: Some(9),
                ..
            }
        )),
        "a final progress report"
    );
    let Some(zalor_model::VideoLoad::Ready(path)) = h.state.video(video).cloned() else {
        panic!("ready")
    };
    assert!(path.starts_with(h.dir.path().join("open").join("video").to_str().unwrap()));
    assert_eq!(std::fs::read(&path).unwrap(), b"mp4 bytes");
    assert_eq!(h.state.forget_video(video).as_deref(), Some(path.as_str()));

    let command = h.state.request_video(gone).expect("a fetch command");
    h.send(command);
    h.run_until("video failed", |s, _| {
        matches!(s.video(gone), Some(zalor_model::VideoLoad::Failed(_)))
    });
    let Some(zalor_model::VideoLoad::Failed(reason)) = h.state.video(gone) else {
        panic!("failed")
    };
    assert!(reason.contains("no longer on Zalo"), "{reason}");
}

#[test]
fn e2ee_videos_are_fetched_without_their_key_and_decrypted() {
    let (mut h, _conn) = restored();
    let bare = "https://video.test/e2ee/clip";
    let (sealed, key) = zalo_e2ee::media::encrypt(&mut rand_core::OsRng, b"plain mp4");
    let video = zalo_e2ee::media::url_with_key(bare, &key);
    h.http.serve_bytes(bare, 200, sealed);
    let command = h.state.request_video(&video).expect("a fetch command");
    h.send(command);
    h.run_until("video ready", |s, _| {
        matches!(s.video(&video), Some(zalor_model::VideoLoad::Ready(_)))
    });
    let Some(zalor_model::VideoLoad::Ready(path)) = h.state.video(&video).cloned() else {
        panic!("ready")
    };
    assert_eq!(std::fs::read(&path).unwrap(), b"plain mp4");
    assert!(h.http.downloads().iter().all(|u| !u.contains("e2esession")));
}

#[test]
fn logout_forgets_the_session_locally() {
    let (mut h, _conn) = restored();
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    assert!(
        h.store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    );
    assert!(
        h.state
            .last_error()
            .is_some_and(|e| e.contains("not revoked"))
    );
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
    let release_file = h.http.hold_bytes(file);
    let release_video = h.http.hold_bytes(video);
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
    let _ = release_file.send(());
    let _ = release_video.send(());
    // Long enough for a download that was not stopped to write what it has.
    std::thread::sleep(Duration::from_millis(300));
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

/// The files of the account under the data folder, but for the E2EE keys, which stay.
fn account_files(dir: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "e2ee" {
            continue;
        }
        if entry.path().is_dir() {
            found.extend(account_files(&entry.path()));
        } else if name.contains(UID) {
            found.push(entry.path().display().to_string());
        }
    }
    found.sort();
    found
}

/// Loads the stickers of a pack and the to-do board, holding both answers until `meanwhile` is
/// done.
fn answered_late(meanwhile: impl FnOnce(&mut Harness)) -> Harness {
    use zalo_client::api::composer::GetPackStickers;
    use zalo_client::api::todo::VerifyTodos;

    let (mut h, _conn) = restored();
    h.http.route(&url::<GetPackStickers>(), |_| {
        Ok(reply(encrypted(&json!([]))))
    });
    h.http.route(&url::<VerifyTodos>(), |_| {
        Ok(reply(encrypted(&json!({"scrollId": "", "data": []}))))
    });
    let stickers = h.http.hold(&url::<GetPackStickers>());
    let todos = h.http.hold(&url::<VerifyTodos>());
    h.send(Command::LoadStickers { pack: 7 });
    h.send(Command::Todo(zalor_model::TodoCommand::Load));
    let deadline = Instant::now() + WAIT;
    while h.http.requests_to(&url::<GetPackStickers>()).is_empty()
        || h.http.requests_to(&url::<VerifyTodos>()).is_empty()
    {
        assert!(Instant::now() < deadline, "the calls did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    meanwhile(&mut h);
    let _ = stickers.send(());
    let _ = todos.send(());
    h
}

/// Answers that arrive after sign-out are not written down.
#[test]
fn a_late_answer_after_sign_out_writes_nothing() {
    // The control: signed in, these answers are written.
    let h = answered_late(|_| {});
    let deadline = Instant::now() + WAIT;
    while account_files(h.dir.path())
        .iter()
        .filter(|f| f.contains("sticker") || f.contains("todo"))
        .count()
        < 2
    {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            account_files(h.dir.path())
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let h = answered_late(|h| {
        h.send(Command::Logout);
        h.run_until("signed out", |s, _| {
            matches!(s.session(), ModelSession::SignedOut)
        });
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(account_files(h.dir.path()), Vec::<String>::new());
    // Nor does the model, forgetting the account, hear of them.
    while let Ok(event) = h.events.try_recv() {
        assert!(
            !matches!(
                event,
                ClientEvent::StickersLoaded { .. } | ClientEvent::Todo(_)
            ),
            "a late event"
        );
    }
}

/// The session is saved again when a setting it lacks arrives: not after sign-out.
#[test]
fn a_late_setting_does_not_bring_the_session_back() {
    let device = device();
    let mut session = stored_session(&device);
    session.task_setting = None;
    let server_info = format!("{AUTH}/api/login/getServerInfo");
    let mut release = None;
    let mut h = Harness::start(Some(session), &device, |http| {
        release = Some(http.hold(&server_info));
        http.route(&server_info, |_| {
            Ok(reply(ok(&json!({
                "zpw_service_map_v3": service_map(),
                "setttings": {"features": {"task_setting": {"enable_feature": 1}}},
            }))))
        });
        me_reply(http);
        chat_list_replies(http);
    });
    let deadline = Instant::now() + WAIT;
    while h.http.requests_to(&server_info).is_empty() {
        assert!(Instant::now() < deadline, "the setting was not asked for");
        std::thread::sleep(Duration::from_millis(5));
    }
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| {
        matches!(s.session(), ModelSession::SignedOut)
    });
    let _ = release.expect("held").send(());
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        h.store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    );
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

/// The sweep does not follow links out of zalor's folders.
#[cfg(unix)]
#[test]
fn the_sweep_does_not_follow_links() {
    let dir = TempDir::new("zalor-sweep-links");
    let outside = dir.path().join("outside");
    let old = std::time::SystemTime::now() - Duration::from_hours(48);
    let part = outside.join("ZaloDownloads").join(".zalor-Ab12cd.part");
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::File::create(&part)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let media = dir.path().join("root").join("media");
    std::fs::create_dir_all(media.join("2")).unwrap();
    // An account folder, a downloads folder and a file that are links.
    std::os::unix::fs::symlink(&outside, media.join("1")).unwrap();
    std::os::unix::fs::symlink(part.parent().unwrap(), media.join("2/ZaloDownloads")).unwrap();
    std::fs::create_dir_all(media.join("3/ZaloDownloads")).unwrap();
    let link = media.join("3/ZaloDownloads/.zalor-Zz99yy.part");
    std::os::unix::fs::symlink(&part, &link).unwrap();
    super::files::sweep_partial(&dir.path().join("root"));
    assert!(part.exists());
    assert!(link.symlink_metadata().is_ok());
}

fn live_shaped_item(msg_id: &str, from: &str, content: &Value, msg_type: &str) -> Value {
    json!({
        "at": 0, "cliMsgId": format!("17000000{msg_id}"), "cmd": 521, "content": content,
        "dName": "Bình", "footer": null, "footerv2": null, "idTo": "g1", "mentions": null,
        "msgId": msg_id, "msgType": msg_type, "property": null,
        "propertyExt": {"color": 0, "ext": "{\"shouldParseLinkOrContact\":0}", "size": 0,
            "subType": 0, "type": 0},
        "quote": null, "reference": null, "specialMsgType": 0, "st": 3, "status": 1,
        "topOut": "0", "topOutImprTimeOut": "0", "topOutTimeOut": "0",
        "ts": format!("17960000{msg_id}"), "ttl": 0, "uidFrom": from, "uin": "0", "userId": "0",
    })
}

/// The `getrecentv2` page keys of a live response, with `groupMsgs` and the flags given.
fn live_shaped_page(msgs: &[Value], has_more: i64, is_filtered: i64, last: &str) -> String {
    let page = json!({
        "error": 0, "groupMsgs": msgs, "hasMore": has_more, "isFiltered": is_filtered,
        "isFilteredByPhase": 0, "isFilteredByTimeJoin": 0, "isOld": 0, "isRootDel": 0,
        "lastMsgId": last, "maxMsgId": "1796000099999", "minMsgId": last, "msgJumpId": "0",
        "rootMsgId": null, "tsJoinGroup": null,
    });
    encrypted(&json!(page.to_string()))
}

fn open(h: &mut Harness, conv: &ConvId) {
    for command in h.state.open_conversation(conv) {
        h.send(command);
    }
}

/// History in the live response shape lands in the window of the conversation the UI selected.
#[test]
fn live_shaped_history_lands_in_the_selected_conversation() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(
            &[
                live_shaped_item("5001", "u2", &json!("chào"), "webchat"),
                live_shaped_item("5002", "0", &json!("của tôi"), "webchat"),
                live_shaped_item(
                    "5003",
                    "u2",
                    &json!({"title": "", "href": "https://example.invalid/p.jpg"}),
                    "chat.photo",
                ),
            ],
            0,
            0,
            "5001",
        ),
    );
    open(&mut h, &g1());
    assert_eq!(h.state.active(), Some(&g1()));
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 3)
    });
    let window = h.state.messages(&g1()).unwrap();
    let rows: Vec<_> = window
        .iter()
        .map(|m| (m.body.preview_text(), m.outgoing))
        .collect();
    assert_eq!(
        rows,
        [
            ("chào".to_owned(), false),
            ("của tôi".to_owned(), true),
            ("[Image]".to_owned(), false),
        ]
    );
    assert!(!window.has_older());
    assert!(window.notice().is_none());
}

/// An empty, filtered newest page (most groups of the test account) says why instead of
/// leaving a blank log that still claims older history.
#[test]
fn filtered_empty_history_shows_a_notice() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&[], 1, 1, "4000"),
    );
    open(&mut h, &g1());
    h.run_until("the notice", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.notice().is_some())
    });
    let window = h.state.messages(&g1()).unwrap();
    assert_eq!(window.notice(), Some(GROUP_HISTORY_HIDDEN));
    assert!(!window.has_older() && !window.is_loading_older());
    // isFiltered 1 is final, as in the PC client: one request only.
    assert_eq!(h.http.requests_to(&url::<GetGroupRecent>()).len(), 1);
    assert_eq!(h.state.request_older(&g1()), None);
}

/// An empty unfiltered page with `hasMore` is followed by the page before its `lastMsgId`.
#[test]
fn empty_history_page_with_more_is_followed() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&[], 1, 0, "4000"),
    );
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(
            &[live_shaped_item("3999", "u2", &json!("cũ"), "webchat")],
            1,
            0,
            "3999",
        ),
    );
    open(&mut h, &g1());
    h.run_until("the second page", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 1)
    });
    let sent = h.requests_to(&url::<GetGroupRecent>(), 2);
    assert_eq!(params(&sent[1])["globalMsgId"], "4000");
    assert!(h.state.messages(&g1()).unwrap().has_older());
}

/// Live messages (group 521 in the live item shape, 1-1 501) land in the open conversation's
/// window and in a new 1-1 conversation.
#[test]
fn live_messages_land_in_the_open_conversation() {
    let (mut h, conn) = restored();
    h.http
        .route(&url::<GetMiniProfiles>(), |_| Ok(reply(ok(&json!({})))));
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&[], 0, 1, "1"),
    );
    open(&mut h, &g1());
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.notice().is_some())
    });
    let mut item = live_shaped_item("6001", "u2", &json!("mới"), "webchat");
    item["paramsExt"] = json!({"countUnread": 1, "containType": 0, "platformType": 1});
    conn.push(
        521,
        0,
        &json!({"lastActionId": "11", "more": 0, "msgs": [], "pageMsgs": [],
            "groupMsgs": [item]}),
    );
    conn.push(
        501,
        0,
        &json!({"lastActionId": "12", "more": 0, "groupMsgs": [],
            "msgs": [{"msgId": "6002", "cliMsgId": "1", "uidFrom": "u9", "idTo": "0",
            "dName": "Chín", "msgType": "webchat", "content": "riêng", "ts": "1796000006002"}]}),
    );
    h.run_until("both messages", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 1)
            && s.messages(&ConvId::new("u:u9"))
                .is_some_and(|w| w.len() == 1)
    });
    assert_eq!(
        h.state
            .messages(&g1())
            .unwrap()
            .last()
            .unwrap()
            .body
            .preview_text(),
        "mới"
    );
    // Read while open: no unread.
    assert_eq!(h.state.conversation(&g1()).unwrap().unread, 0);
    assert!(h.state.conversation(&ConvId::new("u:u9")).is_some());
}

// ---- sync from phone ---------------------------------------------------------------------------

mod phone {
    //! The phone side of Sync V2: encrypts to the `ik`/`ek` of a 590 body with zalo-sync's own
    //! sender path and serves the batch files over the scripted transport.

    use base64::Engine as _;
    use rand_core::OsRng;
    use serde_json::{Value, json};
    use zalo_client::testing::ScriptedTransport;
    use zalo_realtime::testing::ServerConn;
    use zalo_sync::history::{self, ConvType, Conversation, ConversationChunk, MessageChunk};
    use zalo_sync::keys::{KeyPair, PublicKey};
    use zalo_sync::sync::{create_metadata_cipher, encrypt_message};

    fn key(body: &Value, k: &str) -> PublicKey {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(body[k].as_str().unwrap())
            .unwrap();
        PublicKey::from_bytes(&raw).unwrap()
    }

    fn frame(chunk: &[u8]) -> Vec<u8> {
        let mut out = (chunk.len() as u32).to_le_bytes().to_vec();
        out.extend(chunk);
        out
    }

    fn control(conn: &ServerConn, act: &str, data: &Value) {
        assert!(conn.push(
            601,
            0,
            &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
                "content": {"act_type": "transfer_sync2", "act": act, "data": data.to_string()}}]}),
        ));
    }

    pub fn conversations() -> Vec<u8> {
        history::encode_chunk(&ConversationChunk {
            platform: 1,
            conversations: vec![
                Conversation {
                    conv_id: "GPEER".into(),
                    conv_type: ConvType::OneOne as i32,
                    last_ts: 1_700_000_000_900,
                    ..Conversation::default()
                },
                Conversation {
                    conv_id: "GG1".into(),
                    conv_type: ConvType::Group as i32,
                    last_ts: 1_700_000_000_800,
                    ..Conversation::default()
                },
            ],
        })
    }

    pub fn messages() -> Vec<u8> {
        let msg = |sender: &str, id: i64, ts: u64, text: &str| history::Message {
            sender_id: sender.into(),
            client_id: u64::try_from(id).unwrap() + 1000,
            msg_status: 3,
            msg_type: 1,
            timestamp: ts,
            global_id: id,
            content: text.into(),
            meta: None,
        };
        history::encode_chunk(&MessageChunk {
            platform: 1,
            partitions: vec![
                history::Partition {
                    id: "oneone/GPEER".into(),
                    messages: vec![
                        msg("GPEER", 701, 1_700_000_000_700, "từ điện thoại"),
                        msg("GSELF", 702, 1_700_000_000_900, "trả lời"),
                    ],
                },
                history::Partition {
                    id: "group/GG1".into(),
                    messages: vec![msg("GPEER", 801, 1_700_000_000_800, "nhóm cũ")],
                },
            ],
        })
    }

    /// Answers a 590 body like a confirming phone: prompt, confirm, then the metadata and the
    /// message batch carrying `payload`.
    pub fn answer(conn: &ServerConn, http: &ScriptedTransport, body: &Value, payload: &[u8]) {
        let phone = KeyPair::generate(&mut OsRng);
        let sync_id = body["syncId"].as_str().unwrap();
        let meta =
            create_metadata_cipher(&mut OsRng, &[], &phone, &key(body, "ik"), &key(body, "ek"));
        let url = |i: u32| format!("https://transfersync.test/api/{sync_id}/{i}/download?sig=x");
        http.serve_bytes(&url(0), 200, frame(&meta.ciphertext));
        http.serve_bytes(
            &url(1),
            200,
            frame(&encrypt_message(&mut OsRng, &meta.session, payload)),
        );
        control(
            conn,
            "transfer_status",
            &json!({"syncId": sync_id, "fromDevice": 0, "status": 3}),
        );
        control(
            conn,
            "transfer_status",
            &json!({"syncId": sync_id, "fromDevice": 0, "status": 4}),
        );
        control(
            conn,
            "upload_batch",
            &json!({"syncId": sync_id, "idx": 0, "isLast": 0, "err": 0,
            "batchType": 2, "msgUrl": url(0), "fromDevice": 0, "scopes": []}),
        );
        control(
            conn,
            "upload_batch",
            &json!({"syncId": sync_id, "idx": 1, "isLast": 1, "err": 0,
            "batchType": 1, "msgUrl": url(1), "fromDevice": 0, "scopes": []}),
        );
    }
}

/// The next request frame with `cmd` the client sent (pings and other frames are skipped),
/// answered with `{reqId, err: 0, ts}`. Returns the request's `data`.
fn take_request(h: &Harness, conn: &mut ServerConn, cmd: u16) -> Value {
    let frame =
        h.rt.block_on(async {
            tokio::time::timeout(WAIT, async {
                loop {
                    let f = conn.next_frame().await?;
                    if f.cmd == cmd {
                        return Some(f);
                    }
                }
            })
            .await
        })
        .expect("timed out waiting for a request")
        .expect("socket closed");
    let v: Value = serde_json::from_slice(&frame.payload).unwrap();
    assert!(conn.push(cmd, 0, &json!({"reqId": v["reqId"], "err": 0, "ts": 1})));
    v["data"].clone()
}

fn gid_routes(http: &ScriptedTransport) {
    http.route(&url::<DecryptGlobalIds>(), |req| {
        assert!(
            params(req)["globalUids"]
                .as_str()
                .unwrap()
                .contains("GPEER")
        );
        Ok(reply(ok(
            &json!({"data": {"GPEER": "u9", "GSELF": UID, "GG1": "g1"}}),
        )))
    });
    http.route(&url::<GetMiniProfiles>(), |_| {
        Ok(reply(ok(
            &json!({"u9": {"userId": "u9", "zaloName": "Chín"}}),
        )))
    });
}

#[test]
fn sync_from_phone_fills_one_to_one_threads_and_the_store() {
    let (mut h, mut conn) = restored();
    gid_routes(&h.http);
    let command = h.state.start_sync().unwrap();
    h.send(command);

    let conv_req = take_request(&h, &mut conn, 590);
    assert_eq!(conv_req["req"]["type"], "conversation");
    assert_eq!(conv_req["deviceName"], "box");
    phone::answer(&conn, &h.http, &conv_req, &phone::conversations());
    h.run_until("the phone prompt", |s, _| {
        s.sync_status()
            .is_some_and(|x| x.phase == SyncPhase::NeedsPhone)
    });
    let done = take_request(&h, &mut conn, 591);
    assert_eq!(done["reason"], 1);
    assert_eq!(done["syncId"], conv_req["syncId"]);

    let msg_req = take_request(&h, &mut conn, 590);
    assert_eq!(msg_req["req"]["type"], "message");
    assert_eq!(msg_req["ik"], conv_req["ik"]);
    phone::answer(&conn, &h.http, &msg_req, &phone::messages());
    assert_eq!(take_request(&h, &mut conn, 591)["reason"], 1);

    h.run_until("the sync to finish", |s, _| {
        s.sync_status()
            .is_some_and(|x| matches!(x.phase, SyncPhase::Done | SyncPhase::Failed))
    });
    let status = h.state.sync_status().unwrap().clone();
    assert_eq!(status.phase, SyncPhase::Done, "{}", status.text);
    assert!(status.text.contains("3 message"), "{}", status.text);

    // A new 1-1 thread, named, with both messages and the preview of the newest.
    let u9 = ConvId::new("u:u9");
    let c = h.state.conversation(&u9).expect("the synced 1-1 chat");
    assert_eq!(c.name, "Chín");
    assert_eq!(c.last_message.as_ref().unwrap().text, "trả lời");
    let rows: Vec<_> = h
        .state
        .messages(&u9)
        .unwrap()
        .iter()
        .map(|m| (m.body.preview_text(), m.outgoing))
        .collect();
    assert_eq!(
        rows,
        [
            ("từ điện thoại".to_owned(), false),
            ("trả lời".to_owned(), true)
        ]
    );
    // The existing group keeps its name and gets the synced message.
    assert_eq!(h.state.conversation(&g1()).unwrap().name, "Nhóm");
    assert!(
        h.state
            .messages(&g1())
            .is_some_and(|w| w.iter().any(|m| m.body.preview_text() == "nhóm cũ"))
    );
    assert_eq!(h.http.downloads().len(), 4);

    // The store keeps it, and opening the chat later reads it back.
    let store = HistoryStore::open(HistoryStore::dir_in(h.dir.path(), UID));
    assert_eq!(store.load(false, "u9").unwrap().unwrap().messages.len(), 2);
    assert!(h.dir.path().join(IDENTITY_FILE).exists());
}

#[test]
fn rejected_sync_is_reported() {
    let (mut h, mut conn) = restored();
    let command = h.state.start_sync().unwrap();
    h.send(command);
    let req = take_request(&h, &mut conn, 590);
    let sync_id = req["syncId"].as_str().unwrap();
    assert!(conn.push(
        601,
        0,
        &json!({"controls": [{"content": {"act_type": "transfer_sync2", "act": "transfer_status",
            "data": json!({"syncId": sync_id, "fromDevice": 0, "status": 6}).to_string()}}]}),
    ));
    assert_eq!(take_request(&h, &mut conn, 591)["reason"], 0);
    h.run_until("the failure", |s, _| {
        s.sync_status()
            .is_some_and(|x| x.phase == SyncPhase::Failed)
    });
    assert!(h.state.sync_status().unwrap().text.contains("rejected"));
}

/// A 1-1 chat synced earlier shows up in the chat list and its history comes from the store.
#[test]
fn stored_sync_fills_the_chat_list_and_one_to_one_history() {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start_with(
        Some(session),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
            gid_routes(http);
        },
        |root| {
            let conv = SyncedConversation {
                partition: "oneone/GPEER".into(),
                global_id: "GPEER".into(),
                group: false,
                thread_id: Some("u9".into()),
                last_ts: 1_700_000_000_999,
                last_msg_id: "702".into(),
                responded_by_me: true,
                messages: vec![SyncedMessage {
                    msg_id: "702".into(),
                    cli_msg_id: "5".into(),
                    uid_from: Some("u9".into()),
                    sender_gid: "GPEER".into(),
                    ts: 1_700_000_000_999,
                    msg_type: 1,
                    status: 4,
                    content: "đã lưu".into(),
                    meta: None,
                }],
            };
            // A 1-1 chat synced without messages: not a row, as in the official list.
            let empty = SyncedConversation {
                partition: "oneone/GEMPTY".into(),
                global_id: "GEMPTY".into(),
                thread_id: Some("u8".into()),
                last_ts: 1_700_000_001_500,
                last_msg_id: String::new(),
                responded_by_me: false,
                messages: Vec::new(),
                ..conv.clone()
            };
            let result = SyncResult {
                conversations: vec![conv, empty],
                ..SyncResult::default()
            };
            HistoryStore::open(HistoryStore::dir_in(root, UID))
                .save(&result, 1)
                .unwrap();
        },
    );
    let u9 = ConvId::new("u:u9");
    h.run_until("the chat list with the synced chat", |s, _| {
        s.conversation(&u9).is_some()
    });
    assert!(h.state.conversation(&ConvId::new("u:u8")).is_none());
    let c = h.state.conversation(&u9).unwrap();
    assert_eq!(c.name, "Chín");
    assert_eq!(c.last_message.as_ref().unwrap().text, "đã lưu");
    open(&mut h, &u9);
    h.run_until("the stored history", |s, _| {
        s.messages(&u9).is_some_and(|w| !w.is_empty())
    });
    let w = h.state.messages(&u9).unwrap();
    assert_eq!(w.len(), 1);
    assert!(w.notice().is_none());
    // The synced copy is searchable (accent-insensitive) through the persisted index.
    let command = h.state.search_stored("da luu").unwrap();
    h.send(command);
    h.run_until("the stored hits", |s, _| s.stored_hits().is_some());
    let (_, hits) = h.state.stored_hits().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].conv, u9);
}

/// A dropped socket shows "reconnecting" (with the retry number) and comes back by itself; a
/// server close 3000 (`NOT_AUTHENTICATED`) is retried too, as the official client does.
#[test]
fn dropped_connection_reconnects() {
    let (mut h, conn) = restored();
    drop(conn);
    h.run_until("reconnecting", |_, seen| {
        seen.iter().any(|e| {
            matches!(
                e,
                ClientEvent::Connection(ConnectionState::Reconnecting { attempt: 1, .. })
            )
        })
    });
    let conn = h.accept();
    h.run_until("online again", |s, _| {
        s.connection() == ConnectionState::Online
    });
    conn.close(3000, "");
    let _conn = h.accept();
    h.run_until("online after 3000", |s, _| {
        s.connection() == ConnectionState::Online
    });
    assert_eq!(h.state.terminated(), None);
}

/// After another session took the connection over, "Reconnect" takes it back.
#[test]
fn reconnect_after_takeover() {
    let (mut h, conn) = restored();
    conn.take_over();
    h.run_until("terminated", |s, _| s.terminated().is_some());
    h.send(Command::Reconnect);
    let _conn = h.accept();
    h.run_until("online again", |s, _| {
        s.connection() == ConnectionState::Online
    });
    assert_eq!(h.state.terminated(), None);
}

// --- reactions and pins (docs/re/reactions-and-pins.md) ---------------------------------------

/// A server refusal with `code`.
fn api_error(code: i64) -> String {
    json!({"error_code": code, "error_message": "refused"}).to_string()
}

/// The row id of message `id` in `conv`.
fn row(h: &Harness, conv: &ConvId, id: &str) -> u64 {
    h.state
        .messages(conv)
        .and_then(|w| w.by_server_id(&MsgId::new(id)))
        .map(|m| m.uid)
        .expect("message loaded")
}

/// `user`'s reactions on message `id` of `conv`, as `(emoji, count)`.
fn reactions_of(h: &Harness, conv: &ConvId, id: &str, user: &str) -> Vec<(String, u32)> {
    h.state
        .messages(conv)
        .and_then(|w| w.by_server_id(&MsgId::new(id)))
        .map(|m| {
            m.reactions
                .of_user(&UserId::new(user))
                .into_iter()
                .map(|(e, n)| (e.to_owned(), n))
                .collect()
        })
        .unwrap_or_default()
}

/// The `message` JSON of the first `react_list` item of a reaction request.
fn react_message(req: &HttpRequest) -> Value {
    let p = params(req);
    serde_json::from_str(p["react_list"][0]["message"].as_str().unwrap()).unwrap()
}

fn push_reaction(conn: &ServerConn, id: &str, from: &str, target: &str, icon: &str, r_type: i64) {
    let content = json!({"rMsg": [{"gMsgID": target, "cMsgID": 1, "msgType": 2}],
                         "rIcon": icon, "rType": r_type, "source": 6});
    assert!(conn.push(
        612,
        0,
        &json!({"lastActionId": id, "reacts": [], "reactGroups": [
            {"msgId": id, "cliMsgId": "9", "uidFrom": from, "idTo": "g1",
             "msgType": "chat.reaction", "content": content.to_string(), "ts": "1800000000100"}
        ]}),
    ));
}

#[test]
fn reactions_are_sent_with_the_message_type_and_follow_realtime() {
    let (mut h, conn) = restored();
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "chat.photo",
             "content": {"title": "", "href": "https://x/p.jpg"}, "ts": "1800000000070"},
        ]}),
    );
    h.run_until("the photo", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("70")).is_some())
    });
    let uid = row(&h, &g1(), "70");

    // Optimistic: the model shows it before the server answers.
    h.http.push_ok(
        &url::<GroupReact>(),
        200,
        &encrypted(&json!({"msgIds": [70]})),
    );
    let command = h.state.react(&g1(), uid, Some("❤")).unwrap();
    assert_eq!(
        reactions_of(&h, &g1(), "70", UID),
        vec![("❤".to_owned(), 1)]
    );
    h.send(command);
    let sent = h.requests_to(&url::<GroupReact>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["grid"], "g1");
    let m = react_message(&sent[0]);
    assert_eq!(m["rIcon"], "/-heart");
    assert_eq!(m["rType"], 5);
    assert_eq!(m["rMsg"][0]["gMsgID"], "70");
    assert_eq!(m["rMsg"][0]["cMsgID"], 1_700_000_000_001_u64);
    // The photo's client type, from the stored message.
    assert_eq!(m["rMsg"][0]["msgType"], 2);

    // The echo of the own reaction settles it; someone else's adds; a repeat is dropped.
    push_reaction(&conn, "r1", "0", "70", "/-heart", 5);
    push_reaction(&conn, "r2", "u6", "70", ":>", 0);
    push_reaction(&conn, "r2", "u6", "70", ":>", 0);
    h.run_until("u6's reaction", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("70")))
            .is_some_and(|m| m.reactions.total() >= 2)
    });
    push_reaction(&conn, "r3", "u6", "70", ":-h", 20);
    h.run_until("u6's second reaction", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("70")))
            .is_some_and(|m| m.reactions.total() >= 3)
    });
    assert_eq!(
        reactions_of(&h, &g1(), "70", UID),
        vec![("❤".to_owned(), 1)]
    );
    let mut theirs = reactions_of(&h, &g1(), "70", "u6");
    theirs.sort();
    assert_eq!(theirs, vec![("😆".to_owned(), 1), ("😡".to_owned(), 1)]);

    // A refusal rolls the optimistic reaction back and says why.
    h.http.push_ok(&url::<GroupReact>(), 200, &api_error(112));
    let command = h.state.react(&g1(), uid, Some("😮")).unwrap();
    h.send(command);
    h.run_until("the rollback", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::ReactionFailed { .. }))
    });
    assert_eq!(
        reactions_of(&h, &g1(), "70", UID),
        vec![("❤".to_owned(), 1)]
    );
    assert!(h.state.last_error().unwrap().contains("Could not react"));

    // Taking back sends rType -1; a removal from u6 clears theirs.
    h.http
        .push_ok(&url::<GroupReact>(), 200, &encrypted(&json!({})));
    let command = h.state.react(&g1(), uid, None).unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<GroupReact>(), 3);
    let m = react_message(&sent[2]);
    assert_eq!(
        (m["rIcon"].as_str(), m["rType"].as_i64()),
        (Some(""), Some(-1))
    );
    assert!(reactions_of(&h, &g1(), "70", UID).is_empty());
    push_reaction(&conn, "r4", "u6", "70", "", -1);
    h.run_until("u6's removal", |s, _| {
        s.messages(&g1())
            .and_then(|w| w.by_server_id(&MsgId::new("70")))
            .is_some_and(|m| m.reactions.is_empty())
    });
}

#[test]
fn one_to_one_reactions_use_the_message_call() {
    let (mut h, conn) = restored();
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "0",
            "msgType": "webchat", "content": "tin riêng", "ts": "1800000000080"}]}),
    );
    h.run_until("the 1-1 message", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("80")).is_some())
    });
    h.http
        .push_ok(&url::<React>(), 200, &encrypted(&json!({"msgIds": [80]})));
    let uid = row(&h, &u3(), "80");
    let command = h.state.react(&u3(), uid, Some("👍")).unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<React>(), 1);
    assert_eq!(params(&sent[0])["toid"], "u3");
    let m = react_message(&sent[0]);
    assert_eq!(
        (m["rIcon"].as_str(), m["rType"].as_i64()),
        (Some("/-strong"), Some(3))
    );
    assert_eq!(m["rMsg"][0]["msgType"], 1);

    // A message the backend never saw cannot be reacted to: rolled back with the reason.
    h.send(Command::React {
        conv: u3(),
        msg: MsgId::new("999"),
        emoji: Some("👍".into()),
    });
    h.run_until("the failure", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::ReactionFailed { reason, .. } if reason.contains("not loaded"))
        })
    });
}

/// A pinned-message topic as the server sends it.
fn topic(id: &str, msg: &str, title: &str) -> Value {
    json!({"id": id, "type": 2, "creatorId": "u5", "createTime": 1_900_000_000_000_i64,
           "params": json!({"client_msg_id": "1", "global_msg_id": msg, "senderUid": "u5",
                            "senderName": "Năm", "title": title, "msg_type": 1}).to_string()})
}

fn pinned_ids(h: &Harness, conv: &ConvId) -> Vec<String> {
    h.state
        .pins(conv)
        .map(|b| {
            b.items()
                .iter()
                .map(|p| p.msg.as_str().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn group_control(conn: &ServerConn, act: &str, data: &Value) {
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": "group", "act": act, "data": data.to_string()}}]}),
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // one scenario, step by step
fn group_pins_load_pin_unpin_and_follow_realtime() {
    let (mut h, conn) = restored();
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t1", "48", "older pin"),
                  {"id": "n1", "type": 0, "params": "{\"title\":\"a note\"}"}],
        "boardVersion": 7, "pinLimit": 10
    });
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": "70", "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "webchat", "content": "pin me", "ts": "1800000000070"},
        ]}),
    );
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("70")).is_some())
    });
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &encrypted(&json!(json!({"hasMore": 0, "groupMsgs": []}).to_string())),
    );
    open(&mut h, &g1());
    h.run_until("the pins", |s, _| {
        s.pins(&g1()).is_some_and(zalor_model::PinBoard::is_loaded)
    });
    // Notes are not pinned messages.
    assert_eq!(pinned_ids(&h, &g1()), vec!["48"]);
    let pin = &h.state.pins(&g1()).unwrap().items()[0];
    assert_eq!(pin.preview, "older pin");
    assert_eq!(pin.sender, UserId::new("u5"));
    assert_eq!(pin.pinned_by, Some(UserId::new("u5")));
    let list = h.requests_to(&url::<GetGroupPins>(), 1);
    assert_eq!(params(&list[0])["groupId"], "g1");

    // Pin: createv2 with the message's params; the answer's topic goes on top.
    h.http.push_ok(
        &url::<PinGroupMessage>(),
        200,
        &encrypted(&topic("t2", "70", "pin me")),
    );
    let uid = row(&h, &g1(), "70");
    let command = h.state.set_pinned(&g1(), uid, true).unwrap();
    h.send(command);
    h.run_until("pinned", |s, _| s.is_pinned(&g1(), &MsgId::new("70")));
    assert_eq!(pinned_ids(&h, &g1()), vec!["70", "48"]);
    let sent = h.requests_to(&url::<PinGroupMessage>(), 1);
    let p = params(&sent[0]);
    assert_eq!(
        (p["grid"].as_str(), p["type"].as_i64()),
        (Some("g1"), Some(2))
    );
    let topic_params: Value = serde_json::from_str(p["params"].as_str().unwrap()).unwrap();
    assert_eq!(topic_params["global_msg_id"], "70");
    assert_eq!(topic_params["title"], "pin me");
    assert_eq!(topic_params["msg_type"], 1);

    // Unpin with a stale board version: the board is reloaded and the call retried once.
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t2", "70", "pin me"), topic("t1", "48", "older pin")],
        "boardVersion": 9, "pinLimit": 10
    });
    h.http.push_ok(
        &url::<UnpinGroupTopic>(),
        200,
        &api_error(INVALID_BOARD_VERSION),
    );
    h.http
        .push_ok(&url::<UnpinGroupTopic>(), 200, &encrypted(&json!({})));
    let command = h.state.set_pinned(&g1(), uid, false).unwrap();
    h.send(command);
    h.run_until("unpinned", |s, _| !s.is_pinned(&g1(), &MsgId::new("70")));
    let sent = h.requests_to(&url::<UnpinGroupTopic>(), 2);
    let retry = params(&sent[1]);
    assert_eq!(retry["topic"]["topicId"], "t2");
    assert_eq!(retry["topic"]["topicType"], 2);
    assert_eq!(retry["boardVersion"], 9);

    // Realtime: pinned elsewhere, then unpinned elsewhere.
    group_control(
        &conn,
        "new_pin_topic",
        &json!({"groupId": "g1", "topic": topic("t3", "71", "from the phone"),
                "oldBoardVersion": 9, "boardVersion": 10}),
    );
    h.run_until("the realtime pin", |s, _| {
        s.is_pinned(&g1(), &MsgId::new("71"))
    });
    assert_eq!(pinned_ids(&h, &g1()), vec!["71", "48"]);
    group_control(
        &conn,
        "unpin_topic",
        &json!({"groupId": "g1", "topic": {"id": "t3", "type": 2},
                "oldBoardVersion": 10, "boardVersion": 11}),
    );
    h.run_until("the realtime unpin", |s, _| {
        !s.is_pinned(&g1(), &MsgId::new("71"))
    });
    assert_eq!(pinned_ids(&h, &g1()), vec!["48"]);

    // A full board: the pin fails with a readable reason and the board stays.
    h.http
        .push_ok(&url::<PinGroupMessage>(), 200, &api_error(268));
    let command = h.state.set_pinned(&g1(), uid, true).unwrap();
    h.send(command);
    h.run_until("the failure", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::PinFailed { .. }))
    });
    assert!(h.state.last_error().unwrap().contains("full"));
    assert_eq!(pinned_ids(&h, &g1()), vec!["48"]);
}

#[test]
fn one_to_one_pins_use_the_friend_board() {
    let (mut h, conn) = restored();
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "0",
            "msgType": "webchat", "content": "tin riêng", "ts": "1800000000080"}]}),
    );
    h.run_until("the 1-1 message", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("80")).is_some())
    });
    open(&mut h, &u3());
    h.run_until("the empty board", |s, _| {
        s.pins(&u3()).is_some_and(zalor_model::PinBoard::is_loaded)
    });
    h.http.push_ok(
        &url::<zalo_client::api::pins::PinFriendMessage>(),
        200,
        &encrypted(&json!({"data": {"id": "f1", "type": 2,
            "params": "{\"global_msg_id\":\"80\",\"senderUid\":\"u3\",\"title\":\"tin riêng\",\"msg_type\":1}"},
            "version": 3})),
    );
    let uid = row(&h, &u3(), "80");
    let command = h.state.set_pinned(&u3(), uid, true).unwrap();
    h.send(command);
    h.run_until("pinned", |s, _| s.is_pinned(&u3(), &MsgId::new("80")));
    assert_eq!(h.state.pins(&u3()).unwrap().items()[0].preview, "tin riêng");

    h.http
        .push_ok(&url::<UnpinFriendTopics>(), 200, &encrypted(&json!({})));
    let command = h.state.set_pinned(&u3(), uid, false).unwrap();
    h.send(command);
    h.run_until("unpinned", |s, _| !s.is_pinned(&u3(), &MsgId::new("80")));
    let sent = h.requests_to(&url::<UnpinFriendTopics>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["conversationId"], "u3");
    assert_eq!(p["topics"][0]["topicId"], "f1");
    assert_eq!(p["version"], 3);
}

/// Opening a group asks for its pinned messages and its group tools together; both read one
/// `board/pin/list`: the pinned message reaches the pin banner, the pinned note its flag.
#[test]
fn group_open_fetches_the_pin_board_once() {
    use zalo_client::api::group_tools::{ListBoard, ListGroupReminders};
    use zalor_model::{ToolCommand, ToolEvent};
    let (mut h, _conn) = restored();
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t1", "48", "a pinned message"),
                  {"id": 5, "type": 0, "params": "{\"title\":\"a note\"}"}],
        "boardVersion": 3, "pinLimit": 10
    });
    h.http.push_ok(
        &url::<ListBoard>(),
        200,
        &encrypted(&json!({"count": 1, "items": [
            {"boardType": 1, "data": {"id": 5, "type": 0, "creatorId": "u5",
                                      "params": "{\"title\":\"a note\"}"}},
        ]})),
    );
    h.http
        .push_ok(&url::<ListGroupReminders>(), 200, &encrypted(&json!("[]")));
    h.send(Command::LoadPins { conv: g1() });
    h.send(Command::GroupTools(ToolCommand::Load { conv: g1() }));
    h.run_until("pins and tools", |s, seen| {
        s.pins(&g1()).is_some_and(zalor_model::PinBoard::is_loaded)
            && seen
                .iter()
                .any(|e| matches!(e, ClientEvent::GroupTools(ToolEvent::Loaded { .. })))
    });
    assert_eq!(pinned_ids(&h, &g1()), vec!["48"]);
    let board = h.state.group_tools().board(&g1()).unwrap();
    assert!(
        board.notes.iter().any(|n| n.id == "5" && n.pinned),
        "{board:?}"
    );
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(h.http.requests_to(&url::<GetGroupPins>()).len(), 1);
}

/// "Pin to top" saves the whole board with that pin first and the others behind it.
#[test]
fn pin_to_top_sends_every_pin_with_the_chosen_one_first() {
    use zalo_client::api::pins::ReorderGroupPins;
    let (mut h, _conn) = restored();
    *h.group_pins.lock().unwrap() = json!({
        "items": [topic("t1", "48", "first"),
                  {"id": 5, "type": 0, "params": "{\"title\":\"a note\"}"},
                  topic("t2", "49", "second")],
        "boardVersion": 7, "pinLimit": 10
    });
    h.http
        .push_ok(&url::<ReorderGroupPins>(), 200, &encrypted(&json!({})));
    h.send(Command::PinToTop {
        conv: g1(),
        msg: MsgId::new("49"),
    });
    let sent = h.requests_to(&url::<ReorderGroupPins>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["boardVersion"], 7);
    let order: Vec<_> = p["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["topicId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(order, ["t2", "t1", "5"]);
    h.run_until("on top", |s, _| {
        s.pins(&g1())
            .and_then(|b| b.items().first())
            .is_some_and(|p| p.msg.as_str() == "49")
    });
}

/// A 1-1 text goes out through `message/sms` (`SendText`); a refusal fails the row, and the
/// retry sends the same `clientId` again and is acknowledged.
#[test]
fn one_to_one_send_and_retry() {
    use zalo_client::api::unverified::SendText;
    let (mut h, _conn) = restored();
    let command = h
        .state
        .send_text(&u3(), "chào bạn", Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.http.push_ok(&url::<SendText>(), 200, &api_error(114));
    h.send(command);
    h.run_until("the failure", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| matches!(m.status, DeliveryStatus::Failed { .. }))
    });
    let retry = h.state.retry_send(&u3(), local_id).expect("a retry");
    assert!(matches!(retry, Command::SendText { local_id: l, .. } if l == local_id));
    h.http
        .push_ok(&url::<SendText>(), 200, &ok(&json!({"msgId": "901"})));
    h.send(retry);
    h.run_until("the ack", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(local_id))
            .is_some_and(|m| m.server_id == Some(MsgId::new("901")))
    });
    let sent = h.requests_to(&url::<SendText>(), 2);
    for request in &sent {
        let p = params(request);
        assert_eq!(p["toid"], "u3");
        assert_eq!(p["message"], "chào bạn");
        assert_eq!(p["clientId"], json!(local_id.0));
    }
    assert!(sent[0].url.as_str().contains("nretry="), "{}", sent[0].url);
}

#[test]
fn presence_events_and_calls() {
    use zalo_client::api::unverified::{SeenV2, UserDelivered, UserTyping};
    use zalo_client::api::{GetLastOnline, GroupTyping};
    let (mut h, conn) = restored();
    for call_url in [
        url::<UserTyping>(),
        url::<SeenV2>(),
        url::<UserDelivered>(),
        url::<GroupTyping>(),
    ] {
        h.http
            .route(&call_url, |_| Ok(reply(ok(&json!({"status": 0})))));
    }
    h.http.route(&url::<GetLastOnline>(), |_| {
        Ok(reply(encrypted(
            &json!({"lastOnline": 1_900_000_000_000_i64}),
        )))
    });

    // Typing, 1-1 and group, and an online-status push.
    conn.push(
        602,
        0,
        &json!({"actions": [
            {"act_type": "typing", "act": "typing", "data": "\"uid\":\"u3\",\"ts\":\"1\",\"isPC\":0"},
            {"act_type": "typing", "act": "gtyping", "data": "\"uid\":\"u5\",\"gid\":\"g1\",\"ts\":\"1\""},
            {"act_type": "profile", "act": "online_status",
             "data": "{\"uid\":\"u7\",\"lastOnline\":1800000000123}"}
        ]}),
    );
    // The model stamps the indicators with the wall clock of the backend.
    let soon = Timestamp(super::map::now().millis() + 1);
    h.run_until("typing", |s, _| {
        s.typers(&u3(), soon).len() == 1
            && s.typers(&g1(), soon).len() == 1
            && s.last_active(&UserId::new("u7")).is_some()
    });
    assert_eq!(
        h.state.last_active(&UserId::new("u7")),
        Some(Timestamp(1_800_000_000_123))
    );

    // Group seen receipt: who has read.
    conn.push(
        522,
        0,
        &json!({"delivereds": [{"msgId": "900", "seen": 1, "deliveredUids": [],
            "seenUids": ["u2", "u5"], "groupId": "g1", "mSTs": 2}]}),
    );
    h.run_until("seen by", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SeenBy { users, .. } if users.len() == 2))
    });

    // 1-1 incoming message: delivered receipt, then a read receipt on MarkRead.
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "80", "cliMsgId": "3", "uidFrom": "u3", "idTo": "100",
            "msgType": "webchat", "content": "hi", "ts": "1800000000080"}]}),
    );
    h.requests_to(&url::<UserDelivered>(), 1);
    h.send(Command::MarkRead {
        conv: u3(),
        up_to: MsgId::new("80"),
    });
    let seen = h.requests_to(&url::<SeenV2>(), 1);
    let infos: Value =
        serde_json::from_str(params(&seen[0])["msgInfos"].as_str().unwrap()).unwrap();
    assert_eq!(infos["senderId"], "u3");
    assert_eq!(infos["data"][0]["gmi"], "80");

    // Own typing and the last-online lookup.
    h.send(Command::SendTyping { conv: u3() });
    h.send(Command::SendTyping { conv: g1() });
    let typing = h.requests_to(&url::<UserTyping>(), 1);
    assert_eq!(params(&typing[0])["toid"], "u3");
    let typing = h.requests_to(&url::<GroupTyping>(), 1);
    assert_eq!(params(&typing[0])["grid"], "g1");
    h.send(Command::LoadLastOnline {
        user: UserId::new("u3"),
    });
    h.run_until("last online", |s, _| {
        s.last_active(&UserId::new("u3")) == Some(Timestamp(1_900_000_000_000))
    });
}

mod chat_list;
mod e2ee;
mod group_create;
mod group_invite;
mod list_cache;
mod media_rules;
mod message_actions;
mod password_login;
mod profile_social;
mod row_sync;
mod versions;

// --- an expired session --------------------------------------------------------------------

/// The calls of a QR login that ends signed in as `uid`, and of the chat list after it.
fn qr_login_replies(http: &ScriptedTransport, uid: &str) {
    http.push_ok(
        &format!("{AUTH}/api/login/getServerInfo"),
        200,
        &ok(&json!({"zpw_service_map_v3": service_map()})),
    );
    http.push_ok(
        &format!("{AUTH}/api/login/reqqr"),
        200,
        &ok(&json!({"chk_wait_scan": SCAN, "chk_wait_cfirm": CFIRM,
            "base64_qr": "iVBORw0KGgo=", "qr_timeout": 120, "qr_retry": 3,
            "token_id": "zaloqr:v2_X"})),
    );
    http.push_ok(
        SCAN,
        200,
        &ok(&json!({"display_name": "Lan", "avatar": ""})),
    );
    http.push_with_cookies(
        CFIRM,
        200,
        &ok(&json!({"uid": uid, "zpw_sek": "SEK2", "zpw_kt": "KT"})),
        &[],
    );
    http.push_ok(
        &format!("{AUTH}/api/login/getLoginInfo"),
        200,
        &ok(
            &json!({"uid": uid, "zpw_enk": ENK, "zpw_service_map_v3": service_map(),
            "zpw_ws": [WS]}),
        ),
    );
    http.push_ok(
        &url::<GetMe>(),
        200,
        &ok(&json!({"profile": {"userId": uid, "displayName": "Tôi"}})),
    );
    chat_list_replies(http);
}

fn session_expired_events(h: &Harness) -> usize {
    h.seen
        .iter()
        .filter(|e| matches!(e, ClientEvent::SessionExpired))
        .count()
}

/// A call answered with `error_code` 600 ends the session: the realtime client stops for good,
/// the chats stay on screen, the stored session stays until the user says "Log in", and then
/// the QR login runs; signing in as the same account keeps the chats.
#[test]
fn an_expired_session_waits_for_the_user_and_keeps_the_chats_for_the_same_account() {
    let (mut h, mut conn) = restored();
    h.http
        .push_ok(&url::<GetGroupRecent>(), 200, &api_error(600));
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("the expiry", |s, _| s.session_expired());
    assert_eq!(h.state.connection(), ConnectionState::Offline);
    assert_eq!(h.state.terminated(), None, "not the takeover banner");
    assert!(h.state.account().is_some());
    assert_eq!(h.state.conversations().len(), 2, "the chats stay");
    assert!(
        h.store.lock().unwrap().is_some(),
        "the session stays until the user agrees"
    );
    // The socket was closed, and nothing reconnects.
    let closed = h.rt.block_on(async {
        tokio::time::timeout(WAIT, async {
            while let Some(f) = conn.next_frame().await {
                drop(f);
            }
        })
        .await
    });
    assert!(closed.is_ok(), "the realtime socket was left open");
    let mut server = std::mem::replace(&mut h.server, fake_connector().1);
    let again = h.rt.block_on(async {
        tokio::time::timeout(Duration::from_millis(300), server.accept()).await
    });
    assert!(again.is_err(), "the client reconnected after expiry");
    h.server = server;
    assert_eq!(session_expired_events(&h), 1);

    // "Log in": the stored session goes, the QR login starts, the chats stay in the model (and
    // in what the cache saver writes).
    assert_eq!(h.cleared.load(std::sync::atomic::Ordering::SeqCst), 0);
    qr_login_replies(&h.http, UID);
    let command = h.state.log_in_again().expect("expired");
    assert_eq!(command, Command::LogInAgain);
    h.send(command);
    h.run_until(
        "the QR code",
        |s, _| matches!(s.session(), ModelSession::QrLogin(q) if q.image.is_some()),
    );
    assert_eq!(
        h.cleared.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the stored session was cleared"
    );
    assert_eq!(h.state.conversations().len(), 2);
    assert!(
        h.state.snapshot(10).is_some(),
        "the cache keeps being written"
    );

    // The same account signs in again: the cached chats are still there at once.
    h.run_until("signed in again", |s, _| s.account().is_some());
    assert_eq!(h.state.conversations().len(), 2);
    assert!(!h.state.session_expired());
    let saved = h.store.lock().unwrap().clone().expect("the new session");
    assert!(saved.cookies.iter().any(|c| c.value == "SEK2"));
    let _conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
}

/// Repeated rejected connections ask `me-v2`; its 600 ends the client for good.
#[test]
fn repeated_auth_rejections_with_a_dead_session_ask_for_a_new_login() {
    let (mut h, conn) = restored();
    h.http.push_ok(&url::<GetMe>(), 200, &api_error(600));
    for _ in 0..12 {
        h.server.refuse_next(401);
    }
    drop(conn);
    h.run_until("the expiry", |s, _| s.session_expired());
    assert_eq!(
        h.http.requests_to(&url::<GetMe>()).len(),
        2,
        "sign-in + check"
    );
    assert_eq!(h.state.connection(), ConnectionState::Offline);
    assert_eq!(h.state.terminated(), None);
    assert_eq!(h.state.conversations().len(), 2);
    assert_eq!(session_expired_events(&h), 1);
}

/// The same rejections with a session that still works are a glitch: the check passes and the
/// client keeps retrying until it gets in.
#[test]
fn a_transient_auth_glitch_does_not_log_the_user_out() {
    let (mut h, conn) = restored();
    me_reply(&h.http);
    for _ in 0..3 {
        h.server.refuse_next(401);
    }
    drop(conn);
    let _conn = h.accept();
    h.run_until("online again", |s, _| {
        s.connection() == ConnectionState::Online
    });
    assert!(!h.state.session_expired());
    assert_eq!(
        h.http.requests_to(&url::<GetMe>()).len(),
        2,
        "sign-in + check"
    );
    assert_eq!(session_expired_events(&h), 0);
}

/// A stored session the server refuses at start-up asks for a login instead of falling back to
/// the QR screen silently.
#[test]
fn a_stored_session_that_expired_while_closed_asks_for_a_new_login() {
    let device = device();
    let mut h = Harness::start(Some(stored_session(&device)), &device, |http| {
        http.push_ok(&url::<GetMe>(), 200, &api_error(102));
    });
    h.run_until("the expiry", |s, _| s.session_expired());
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::QrReady { .. })),
        "no QR before the user agrees"
    );
    assert!(h.store.lock().unwrap().is_some());
}
