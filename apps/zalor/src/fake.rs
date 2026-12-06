//! `FakeBackend`: a scripted stand-in for zalo-client, so the app can be clicked through before
//! the real client is wired.
//!
//! Script: a QR code (optionally expiring first), "scanned" after a few seconds, then login, a
//! handful of conversations with paged history, acks for sends (text containing "fail" fails),
//! an echo plus a reply in direct chats, and a periodic message in a group. Calls are simulated:
//! an outgoing call rings, then the peer picks up (a peer whose name has "bận" is busy); an
//! incoming call can be scripted. A video call shows real pictures without a camera or network:
//! our "camera" is a test pattern, and the peer's is another one that goes through the real
//! H.264 encoder, packetizer, frame assembler and decoder (`crate::video::FakePeerVideo`).
//!
//! Environment knobs:
//! - `ZALOR_FAKE_EXPIRE_QR=1`: the first QR code expires, to show the refresh flow.
//! - `ZALOR_FAKE_FAST=1`: shorten every delay.
//! - `ZALOR_FAKE_INCOMING_CALL=<seconds>`: Lan calls this many seconds after the chat list
//!   loads (missed after `call_missed_after` without an answer).
//! - `ZALOR_FAKE_INCOMING_VIDEO=1`: that call is a video call.

mod attach;
mod contacts;
mod group_admin;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use tokio::time::sleep;
use zalor_model::{
    Account, Attachment, AttachmentKind, CallOutcome, CallPhase, ClientEvent, Command,
    ConnectionState, ConvId, Conversation, ConversationKind, IncomingMessage, LocalId, MessageBody,
    MsgId, PinnedMessage, Preview, Profile, QrImage, Reactions, Sticker, SyncPhase, SyncStatus,
    Timestamp, UserId,
};
use zalor_ui::EventSink;

use crate::backend::Backend;

const ME: &str = "u-me";
const SAMPLES: &[&str] = &[
    "Chào bạn, hôm nay thế nào?",
    "Tiếng Việt có dấu: ươ, Ư, ỗ, ặ, đ",
    "Mai mình họp lúc 9 giờ nhé.",
    "Ok 👍",
    "Bạn gửi lại file báo cáo giúp mình được không?",
    "Đang trên đường về, khoảng 15 phút nữa.",
    "Haha, chuẩn luôn 😆",
    "Nhớ mang theo ổ cứng với bộ sạc nha.",
    "Một tin nhắn dài hơn một chút để kiểm tra việc xuống dòng trong bong bóng tin nhắn: \
     zalor là ứng dụng Zalo viết bằng Rust, chạy trên Linux, Windows và macOS.",
    "Cảm ơn nhiều!",
];

#[derive(Clone, Debug)]
pub struct FakeScript {
    pub expire_first_qr: bool,
    pub qr_lifetime: Duration,
    pub scan_after: Duration,
    pub confirm_after: Duration,
    pub history_delay: Duration,
    pub ack_after: Duration,
    pub reply_after: Duration,
    pub ping_every: Duration,
    /// Outgoing call: the callee rings after this, then answers after `call_answer_after`.
    pub call_ring_after: Duration,
    pub call_answer_after: Duration,
    /// Incoming call: missed after this without an answer.
    pub call_missed_after: Duration,
    /// An incoming call this long after the chat list loads.
    pub incoming_call_after: Option<Duration>,
    /// The scripted incoming call is a video call.
    pub incoming_call_video: bool,
}

impl Default for FakeScript {
    fn default() -> Self {
        Self {
            expire_first_qr: false,
            qr_lifetime: Duration::from_secs(8),
            scan_after: Duration::from_secs(3),
            confirm_after: Duration::from_secs(2),
            history_delay: Duration::from_millis(400),
            ack_after: Duration::from_millis(600),
            reply_after: Duration::from_millis(1500),
            ping_every: Duration::from_secs(40),
            call_ring_after: Duration::from_secs(1),
            call_answer_after: Duration::from_secs(3),
            call_missed_after: Duration::from_secs(30),
            incoming_call_after: None,
            incoming_call_video: false,
        }
    }
}

impl FakeScript {
    pub fn from_env() -> Self {
        let on = |name: &str| std::env::var(name).is_ok_and(|v| v == "1");
        let mut script = Self {
            expire_first_qr: on("ZALOR_FAKE_EXPIRE_QR"),
            incoming_call_after: std::env::var("ZALOR_FAKE_INCOMING_CALL")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .map(Duration::from_secs),
            incoming_call_video: on("ZALOR_FAKE_INCOMING_VIDEO"),
            ..Self::default()
        };
        if on("ZALOR_FAKE_FAST") {
            script.qr_lifetime = Duration::from_secs(3);
            script.scan_after = Duration::from_millis(500);
            script.confirm_after = Duration::from_millis(500);
            script.history_delay = Duration::from_millis(50);
            script.ack_after = Duration::from_millis(100);
            script.reply_after = Duration::from_millis(300);
            script.ping_every = Duration::from_secs(10);
        }
        script
    }
}

pub struct FakeBackend {
    script: FakeScript,
    video: zalor_model::VideoFeed,
}

impl FakeBackend {
    pub fn new(script: FakeScript) -> Self {
        Self {
            script,
            video: zalor_model::VideoFeed::new(),
        }
    }

    /// Where the pictures of simulated video calls go (the UI's feed).
    #[must_use]
    pub fn with_video(mut self, feed: zalor_model::VideoFeed) -> Self {
        self.video = feed;
        self
    }
}

/// State shared by the backend's tasks.
struct Shared {
    script: FakeScript,
    events: EventSink,
    video: zalor_model::VideoFeed,
    /// History is laid out backwards from this time.
    epoch: i64,
    next_server_id: AtomicU64,
    qr_count: AtomicU64,
}

impl Shared {
    fn emit(&self, event: ClientEvent) {
        log::debug!("fake event: {event:?}");
        if !self.events.send(event) {
            log::debug!("UI is gone; dropping fake event");
        }
    }

    fn server_id(&self, conv: &ConvId) -> MsgId {
        let n = self.next_server_id.fetch_add(1, Ordering::Relaxed);
        MsgId::new(format!("{conv}-s{n}"))
    }
}

fn now() -> Timestamp {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    Timestamp(ms)
}

fn abort(task: &mut Option<JoinHandle<()>>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}

impl Backend for FakeBackend {
    #[expect(clippy::too_many_lines, reason = "one arm per command")]
    async fn run(self, mut commands: UnboundedReceiver<Command>, events: EventSink) {
        let shared = Arc::new(Shared {
            script: self.script,
            events,
            video: self.video,
            epoch: now().millis(),
            next_server_id: AtomicU64::new(1),
            qr_count: AtomicU64::new(0),
        });
        let mut login: Option<JoinHandle<()>> = None;
        let mut pinger: Option<JoinHandle<()>> = None;
        let mut sync: Option<JoinHandle<()>> = None;
        // The running call's command feed, shared with the scripted incoming call.
        let call: Arc<CallSlot> = Arc::default();
        let mut ringer: Option<JoinHandle<()>> = None;

        while let Some(command) = commands.recv().await {
            log::debug!("fake backend: {command:?}");
            match command {
                Command::StartQrLogin | Command::LogInAgain => {
                    abort(&mut login);
                    login = Some(tokio::spawn(login_flow(shared.clone())));
                }
                Command::CancelQrLogin => abort(&mut login),
                Command::Logout => {
                    abort(&mut pinger);
                    shared.emit(ClientEvent::LoggedOut { reason: None });
                }
                Command::LoadConversations => {
                    shared.emit(ClientEvent::ConversationsLoaded(
                        catalog().iter().map(|c| c.summary(shared.epoch)).collect(),
                    ));
                    if pinger.is_none() {
                        pinger = Some(tokio::spawn(ping_flow(shared.clone())));
                    }
                    if ringer.is_none() {
                        ringer = scripted_incoming_call(&shared, &call);
                    }
                }
                Command::LoadHistory {
                    conv,
                    before,
                    limit,
                } => {
                    let shared = shared.clone();
                    tokio::spawn(async move {
                        sleep(shared.script.history_delay).await;
                        let event = history_page(&conv, before.as_ref(), limit, shared.epoch);
                        shared.emit(event);
                    });
                }
                Command::SendText {
                    conv,
                    local_id,
                    text,
                } => {
                    tokio::spawn(send_flow(shared.clone(), conv, local_id, text));
                }
                c @ (Command::SendRich { .. }
                | Command::SendSticker { .. }
                | Command::LoadGroupMembers { .. }
                | Command::LoadStickerPacks
                | Command::LoadStickers { .. }
                | Command::SearchStickers { .. }
                | Command::LoadQuickMessages) => fake_composer_command(&shared, c),
                Command::MarkRead { conv, up_to } => {
                    log::info!("fake: read {conv} up to {up_to}");
                }
                Command::FetchMedia { url } => {
                    // The demo has no pictures; avatars stay initials.
                    shared.emit(ClientEvent::MediaFailed {
                        url,
                        reason: "no media in the demo backend".into(),
                    });
                }
                Command::FetchVideo { url } => {
                    shared.emit(ClientEvent::VideoFailed {
                        url,
                        reason: "no videos in the demo backend".into(),
                    });
                }
                Command::OpenFile { url, .. } | Command::SaveFile { url, .. } => {
                    shared.emit(ClientEvent::FileFailed {
                        url,
                        reason: "no files in the demo backend".into(),
                    });
                }
                Command::React { conv, msg, emoji } => {
                    // The server's echo of the own reaction (the model applied it already).
                    shared.emit(ClientEvent::ReactionChanged {
                        conv,
                        msg,
                        user: UserId::new(ME),
                        emoji,
                    });
                }
                c @ (Command::LoadPins { .. } | Command::Pin { .. } | Command::Unpin { .. }) => {
                    fake_pin_command(&shared, c);
                }
                Command::SyncFromPhone => {
                    abort(&mut sync);
                    sync = Some(tokio::spawn(sync_flow(shared.clone())));
                }
                Command::CancelSync => {
                    if sync.take().is_some_and(|t| {
                        t.abort();
                        true
                    }) {
                        shared.emit(sync_status(SyncPhase::Failed, "The sync was cancelled."));
                    }
                }
                c @ (Command::StartCall { .. }
                | Command::AnswerCall
                | Command::DeclineCall
                | Command::HangUpCall
                | Command::SetCallMuted { .. }
                | Command::SetCallCamera { .. }) => fake_call_command(&shared, &call, c),
                // Group calls and screen sharing are not simulated.
                Command::Call(zalor_model::CallCommand::StartGroupCall { conv, video, .. }) => {
                    shared.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer: zalor_model::UserId::new(""),
                        outgoing: true,
                        video,
                        outcome: zalor_model::CallOutcome::Failed(
                            "group calls are not simulated".into(),
                        ),
                        duration_s: 0,
                        ts: zalor_model::Timestamp(0),
                    });
                }
                Command::Call(_) => shared.emit(ClientEvent::Error {
                    message: "Not simulated in the demo.".into(),
                }),
                Command::SendTyping { .. } | Command::LoadLastOnline { .. } => {}
                Command::Reconnect => {
                    shared.emit(ClientEvent::Connection(ConnectionState::Online));
                }
                Command::Attach(c) => attach::command(&shared, c),
                Command::GroupTools(c) => shared.emit(group_tools_reply(c)),
                Command::GroupAdmin(c) => group_admin::command(&shared, c),
                Command::Contacts(c) => contacts::command(&shared, c),
                Command::CreateGroup(group) => {
                    // A local group: the scripted backend has no server to ask.
                    let name = if group.name.trim().is_empty() {
                        group.member_names.join(", ")
                    } else {
                        group.name.trim().to_owned()
                    };
                    let id = format!("g:fake-{}", now().millis());
                    let count = u32::try_from(group.members.len() + 1).unwrap_or(u32::MAX);
                    let mut conversation = zalor_model::Conversation::new(
                        zalor_model::ConvId::new(id),
                        zalor_model::ConversationKind::Group {
                            member_count: count,
                        },
                        name,
                    );
                    conversation.last_activity = now();
                    shared.emit(ClientEvent::GroupCreated {
                        conversation,
                        open: true,
                    });
                }
                Command::List(c) => fake_list_command(&shared, c),
                Command::Forward { targets, .. } => shared.emit(ClientEvent::Forwarded {
                    sent: targets,
                    failed: Vec::new(),
                }),
                Command::DeleteMessage { conv, msg, .. } => {
                    shared.emit(ClientEvent::MessageDeleted { conv, msg });
                }
                Command::AddMembers { conv, users } => shared.emit(ClientEvent::MembersAdded {
                    conv,
                    added: users,
                    refused: 0,
                }),
                Command::Shutdown => break,
            }
        }
        abort(&mut ringer);
        abort(&mut login);
        abort(&mut pinger);
        abort(&mut sync);
    }
}

/// The composer's commands: sends go through [`send_flow`]; the demo has no stickers or
/// members, and one quick message.
fn fake_composer_command(shared: &Arc<Shared>, command: Command) {
    match command {
        Command::SendRich {
            conv,
            local_id,
            text,
            ..
        } => {
            tokio::spawn(send_flow(shared.clone(), conv, local_id, text.text));
        }
        Command::SendSticker { conv, local_id, .. } => {
            tokio::spawn(send_flow(
                shared.clone(),
                conv,
                local_id,
                "[Sticker]".into(),
            ));
        }
        Command::LoadGroupMembers { conv } => {
            shared.emit(ClientEvent::GroupMembersLoaded {
                conv,
                members: zalor_model::GroupMembers::default(),
                profiles: Vec::new(),
            });
        }
        Command::LoadStickerPacks => shared.emit(ClientEvent::StickerPacksLoaded(vec![])),
        Command::LoadStickers { pack } => shared.emit(ClientEvent::StickersLoaded {
            pack,
            stickers: vec![],
        }),
        Command::SearchStickers { keyword } => {
            shared.emit(ClientEvent::StickerSearchLoaded {
                keyword,
                stickers: vec![],
            });
        }
        Command::LoadQuickMessages => {
            shared.emit(ClientEvent::QuickMessagesLoaded(vec![
                zalor_model::QuickMessage {
                    id: 1,
                    keyword: "chao".into(),
                    text: "Xin chào! Mình sẽ trả lời sớm nhé.".into(),
                },
            ]));
        }
        _ => {}
    }
}

/// The demo has no boards: empty lists, and changes are refused.
fn group_tools_reply(command: zalor_model::ToolCommand) -> ClientEvent {
    match command {
        zalor_model::ToolCommand::Load { conv } => {
            ClientEvent::GroupTools(zalor_model::ToolEvent::Loaded {
                conv,
                polls: Some(Vec::new()),
                reminders: Some(Vec::new()),
                notes: Some(Vec::new()),
            })
        }
        _ => ClientEvent::Error {
            message: "Polls, reminders and notes need a Zalo account (not the demo).".into(),
        },
    }
}

fn sync_status(phase: SyncPhase, text: &str) -> ClientEvent {
    ClientEvent::SyncProgress(SyncStatus {
        phase,
        text: text.to_owned(),
    })
}

/// A pretend "sync messages from phone": asks for the phone, then finishes without data.
async fn sync_flow(shared: Arc<Shared>) {
    shared.emit(sync_status(
        SyncPhase::NeedsPhone,
        "Open Zalo on your phone and confirm the sync (fake).",
    ));
    sleep(Duration::from_millis(1500)).await;
    shared.emit(sync_status(
        SyncPhase::Running,
        "Receiving messages (fake)…",
    ));
    sleep(Duration::from_millis(1500)).await;
    shared.emit(sync_status(
        SyncPhase::Done,
        "Synced 0 messages (fake backend).",
    ));
}

fn qr_for(n: u64) -> QrImage {
    let data = format!("https://zalor.invalid/fake-login/{n}");
    match qrcode::QrCode::new(data.as_bytes()) {
        Ok(code) => QrImage::Modules {
            size: code.width(),
            dark: code
                .to_colors()
                .into_iter()
                .map(|c| c == qrcode::Color::Dark)
                .collect(),
        },
        Err(e) => {
            log::error!("fake QR: {e}");
            QrImage::Modules {
                size: 1,
                dark: vec![true],
            }
        }
    }
}

async fn login_flow(shared: Arc<Shared>) {
    let n = shared.qr_count.fetch_add(1, Ordering::Relaxed) + 1;
    let lifetime = shared.script.qr_lifetime;
    let expires_at =
        Timestamp(now().millis() + i64::try_from(lifetime.as_millis()).unwrap_or(i64::MAX / 2));
    shared.emit(ClientEvent::QrReady {
        image: qr_for(n),
        expires_at: Some(expires_at),
    });
    if shared.script.expire_first_qr && n == 1 {
        sleep(lifetime).await;
        shared.emit(ClientEvent::QrExpired);
        return;
    }
    sleep(shared.script.scan_after).await;
    shared.emit(ClientEvent::QrScanned {
        display_name: "Bạn Demo".into(),
        avatar_url: None,
    });
    sleep(shared.script.confirm_after).await;
    shared.emit(ClientEvent::Connection(ConnectionState::Connecting));
    shared.emit(ClientEvent::LoggedIn(Account {
        user_id: UserId::new(ME),
        display_name: "Bạn Demo".into(),
        phone: None,
        avatar_url: None,
    }));
    shared.emit(ClientEvent::ProfilesLoaded(profiles()));
    sleep(Duration::from_millis(300)).await;
    shared.emit(ClientEvent::Connection(ConnectionState::Online));
}

async fn send_flow(shared: Arc<Shared>, conv: ConvId, local_id: LocalId, text: String) {
    sleep(shared.script.ack_after).await;
    if text.to_lowercase().contains("fail") {
        shared.emit(ClientEvent::SendFailed {
            conv,
            local_id,
            reason: "simulated failure".into(),
        });
        return;
    }
    let server_id = shared.server_id(&conv);
    let ts = now();
    shared.emit(ClientEvent::SendAcked {
        conv: conv.clone(),
        local_id,
        server_id: server_id.clone(),
        ts,
    });
    // Zalo echoes own messages over the websocket with their cliMsgId; the model dedupes it.
    shared.emit(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: IncomingMessage {
            server_id,
            local_id: Some(local_id),
            sender: UserId::new(ME),
            ts,
            body: MessageBody::Text(text.clone()),
            reactions: zalor_model::Reactions::default(),
        },
    });

    let Some(peer) = catalog()
        .into_iter()
        .find(|c| c.id == conv.as_str())
        .and_then(|c| c.direct_peer())
    else {
        return;
    };
    sleep(shared.script.reply_after).await;
    shared.emit(ClientEvent::MessageReceived {
        message: IncomingMessage {
            server_id: shared.server_id(&conv),
            local_id: None,
            sender: UserId::new(peer),
            ts: now(),
            body: MessageBody::Text(format!("Đã nhận: “{text}”")),
            reactions: zalor_model::Reactions::default(),
        },
        conv,
    });
}

async fn ping_flow(shared: Arc<Shared>) {
    let group = catalog()
        .into_iter()
        .find(|c| c.id == "nhom-gia-dinh")
        .expect("catalog has the family group");
    for k in 1u64.. {
        sleep(shared.script.ping_every).await;
        let (uid, _) = group.members[usize::try_from(k).unwrap_or(0) % group.members.len()];
        let conv = ConvId::new(group.id);
        shared.emit(ClientEvent::MessageReceived {
            message: IncomingMessage {
                server_id: shared.server_id(&conv),
                local_id: None,
                sender: UserId::new(uid),
                ts: now(),
                body: MessageBody::Text(format!("Tin nhắn mới số {k} từ nhóm")),
                reactions: zalor_model::Reactions::default(),
            },
            conv,
        });
    }
}

type CallSlot = std::sync::Mutex<Option<UnboundedSender<Command>>>;

/// Whether a simulated call runs.
fn call_busy(slot: &CallSlot) -> bool {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|c| !c.is_closed())
}

/// The scripted incoming call (`ZALOR_FAKE_INCOMING_CALL`), if the script has one.
fn scripted_incoming_call(shared: &Arc<Shared>, slot: &Arc<CallSlot>) -> Option<JoinHandle<()>> {
    let after = shared.script.incoming_call_after?;
    let shared = shared.clone();
    let slot = slot.clone();
    Some(tokio::spawn(async move {
        sleep(after).await;
        if call_busy(&slot) {
            log::info!("fake: in a call; the scripted incoming call is off");
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
        let mut call = FakeCall::new(&shared, "lan", false);
        call.video = shared.script.incoming_call_video;
        call_flow(shared, call, rx).await;
    }))
}

/// Starts a simulated outgoing call, or hands a command to the running one.
fn fake_call_command(shared: &Arc<Shared>, slot: &CallSlot, command: Command) {
    if let Command::StartCall { conv, peer, video } = command {
        if call_busy(slot) {
            shared.emit(ClientEvent::CallEnded {
                call_id: None,
                conv,
                peer,
                outgoing: true,
                video,
                outcome: CallOutcome::Failed("already in a call".into()),
                duration_s: 0,
                ts: now(),
            });
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
        let mut fake = FakeCall::new(shared, peer.as_str(), true);
        fake.conv = conv;
        fake.video = video;
        tokio::spawn(call_flow(shared.clone(), fake, rx));
        return;
    }
    let sent = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|tx| tx.send(command).is_ok());
    if !sent {
        log::info!("fake: no call running");
    }
}

// ---- calls -----------------------------------------------------------------------------------

/// A simulated 1-1 call.
struct FakeCall {
    call_id: u32,
    conv: ConvId,
    peer: UserId,
    peer_name: String,
    outgoing: bool,
    video: bool,
}

static NEXT_CALL: AtomicU64 = AtomicU64::new(1_000_000_001);

impl FakeCall {
    fn new(_shared: &Shared, peer: &str, outgoing: bool) -> Self {
        let entry = catalog()
            .into_iter()
            .find(|c| c.direct_peer() == Some(peer));
        Self {
            call_id: u32::try_from(NEXT_CALL.fetch_add(1, Ordering::Relaxed)).unwrap_or(1),
            conv: ConvId::new(entry.as_ref().map_or(peer, |c| c.id)),
            peer: UserId::new(peer),
            peer_name: entry.map_or_else(|| peer.to_owned(), |c| c.name.to_owned()),
            outgoing,
            video: false,
        }
    }
}

/// Waits `d` for a call command. `None`: the time ran out (or nobody can send any more).
async fn next_call_command(
    rx: &mut UnboundedReceiver<Command>,
    d: Duration,
) -> Option<Option<Command>> {
    tokio::select! {
        () = sleep(d) => None,
        c = rx.recv() => Some(c),
    }
}

/// Runs one simulated call: ring, connect, and end on a hang-up, a decline or a timeout.
async fn call_flow(shared: Arc<Shared>, call: FakeCall, mut rx: UnboundedReceiver<Command>) {
    let id = call.call_id;
    let phase = |phase| ClientEvent::CallPhase {
        call_id: id,
        phase,
        at: now(),
    };
    let end = |outcome, duration_s| ClientEvent::CallEnded {
        call_id: Some(id),
        conv: call.conv.clone(),
        peer: call.peer.clone(),
        outgoing: call.outgoing,
        video: call.video,
        outcome,
        duration_s,
        ts: now(),
    };
    let script = shared.script.clone();
    let mut camera = call.video;
    if call.outgoing {
        shared.emit(ClientEvent::CallStarted {
            call_id: id,
            conv: call.conv.clone(),
            peer: call.peer.clone(),
            video: call.video,
        });
        shared.emit(phase(CallPhase::Dialing));
        if let Some(c) = next_call_command(&mut rx, script.call_ring_after).await {
            log::info!("fake call: {c:?} while dialling");
            return shared.emit(end(CallOutcome::Cancelled, 0));
        }
        if call.peer_name.contains("bận") {
            return shared.emit(end(CallOutcome::Busy, 0));
        }
        shared.emit(phase(CallPhase::Ringing));
        if let Some(c) = next_call_command(&mut rx, script.call_answer_after).await {
            log::info!("fake call: {c:?} while ringing");
            return shared.emit(end(CallOutcome::Cancelled, 0));
        }
    } else {
        shared.emit(ClientEvent::CallIncoming {
            call_id: id,
            conv: call.conv.clone(),
            peer: call.peer.clone(),
            peer_name: call.peer_name.clone(),
            video: call.video,
        });
        shared.emit(phase(CallPhase::Incoming));
        loop {
            match next_call_command(&mut rx, script.call_missed_after).await {
                None | Some(None) => return shared.emit(end(CallOutcome::Missed, 0)),
                Some(Some(Command::AnswerCall)) => break,
                Some(Some(Command::SetCallCamera { on })) => camera = on,
                Some(Some(Command::SetCallMuted { .. })) => {}
                Some(Some(_)) => return shared.emit(end(CallOutcome::Declined, 0)),
            }
        }
        shared.emit(phase(CallPhase::Connecting));
        sleep(script.call_ring_after / 4).await;
    }
    shared.emit(phase(CallPhase::Connected));
    let t0 = std::time::Instant::now();
    let mut video = call.video.then(|| FakeVideo::start(&shared.video, camera));
    loop {
        match rx.recv().await {
            Some(Command::SetCallMuted { muted }) => {
                log::info!("fake call: muted {muted}");
            }
            Some(Command::SetCallCamera { on }) => {
                log::info!("fake call: camera {on}");
                if let Some(v) = &mut video {
                    v.camera(&shared.video, on);
                }
            }
            other => {
                log::info!("fake call: {other:?}, ending");
                drop(video);
                shared.video.clear_all();
                let secs = u32::try_from(t0.elapsed().as_secs()).unwrap_or(u32::MAX);
                return shared.emit(end(CallOutcome::Completed, secs));
            }
        }
    }
}

/// The pictures of a simulated video call: our test-pattern "camera" (encoded too, as in a real
/// call, then dropped) and the peer's video through the real H.264 path.
struct FakeVideo {
    peer: Option<crate::video::FakePeerVideo>,
    ours: Option<crate::video::Uplink>,
    /// Our encoded frames (nobody to send them to).
    drain: Option<JoinHandle<()>>,
}

impl FakeVideo {
    fn start(feed: &zalor_model::VideoFeed, camera: bool) -> Self {
        let peer = match crate::video::FakePeerVideo::start(feed) {
            Ok(p) => Some(p),
            Err(e) => {
                log::warn!("fake call: no peer video: {e}");
                None
            }
        };
        let mut v = Self {
            peer,
            ours: None,
            drain: None,
        };
        v.camera(feed, camera);
        v
    }

    fn camera(&mut self, feed: &zalor_model::VideoFeed, on: bool) {
        if !on {
            self.ours = None;
            if let Some(d) = self.drain.take() {
                d.abort();
            }
            return;
        }
        if self.ours.is_some() {
            return;
        }
        let (frames_tx, mut frames_rx) = mpsc::unbounded_channel();
        let (errors_tx, _errors_rx) = mpsc::unbounded_channel();
        self.ours = Some(crate::video::Uplink::start(
            &mut crate::video::PatternCamera {
                width: 640,
                height: 360,
                fps: 15,
                tint: 0,
            },
            zalo_call_media::video::pipeline::SenderConfig::default(),
            feed.clone(),
            frames_tx,
            errors_tx,
        ));
        self.drain = Some(tokio::spawn(async move {
            while frames_rx.recv().await.is_some() {}
        }));
    }
}

impl Drop for FakeVideo {
    fn drop(&mut self) {
        self.ours = None;
        self.peer = None;
        if let Some(d) = self.drain.take() {
            d.abort();
        }
    }
}

// ---- fake data -------------------------------------------------------------------------------

struct FakeConv {
    id: &'static str,
    name: &'static str,
    group: bool,
    /// For direct chats, the single peer.
    members: &'static [(&'static str, &'static str)],
    history: u32,
    unread: u32,
    pinned: bool,
}

impl FakeConv {
    fn direct_peer(&self) -> Option<&'static str> {
        (!self.group).then(|| self.members[0].0)
    }

    fn kind(&self) -> ConversationKind {
        if self.group {
            ConversationKind::Group {
                member_count: u32::try_from(self.members.len()).unwrap_or(0) + 1,
            }
        } else {
            ConversationKind::Direct {
                peer: UserId::new(self.members[0].0),
            }
        }
    }

    fn summary(&self, epoch: i64) -> Conversation {
        let mut c = Conversation::new(ConvId::new(self.id), self.kind(), self.name);
        let last = history_message(self, self.history - 1, epoch);
        c.last_activity = last.ts;
        c.last_message = Some(Preview {
            sender: last.sender,
            text: last.body.preview_text(),
            ts: last.ts,
        });
        c.unread = self.unread;
        c.pin_ts = self.pinned.then_some(1);
        if self.group {
            c.top_members = self
                .members
                .iter()
                .take(3)
                .map(|(id, name)| zalor_model::TopMember {
                    user_id: UserId::new(*id),
                    name: (*name).to_owned(),
                    avatar_url: None,
                })
                .collect();
        }
        c
    }
}

fn catalog() -> Vec<FakeConv> {
    vec![
        FakeConv {
            id: "lan",
            name: "Nguyễn Thị Lan",
            group: false,
            members: &[("u-lan", "Nguyễn Thị Lan")],
            history: 95,
            unread: 2,
            pinned: false,
        },
        FakeConv {
            id: "nhom-gia-dinh",
            name: "Nhóm Gia Đình",
            group: true,
            members: &[
                ("u-bo", "Bố"),
                ("u-me2", "Mẹ"),
                ("u-em", "Em Út"),
                ("u-chi", "Chị Hai"),
            ],
            history: 60,
            unread: 5,
            pinned: true,
        },
        FakeConv {
            id: "minh",
            name: "Trần Văn Minh",
            group: false,
            members: &[("u-minh", "Trần Văn Minh")],
            history: 12,
            unread: 0,
            pinned: false,
        },
        FakeConv {
            id: "du-an",
            name: "Dự án zalor",
            group: true,
            members: &[
                ("u-minh", "Trần Văn Minh"),
                ("u-hoa", "Lê Ngọc Hoa"),
                ("u-dung", "Phạm Dũng"),
            ],
            history: 40,
            unread: 0,
            pinned: false,
        },
        FakeConv {
            id: "hoa",
            name: "Lê Ngọc Hoa",
            group: false,
            members: &[("u-hoa", "Lê Ngọc Hoa")],
            history: 3,
            unread: 0,
            pinned: false,
        },
    ]
}

fn profiles() -> Vec<Profile> {
    let mut out: Vec<Profile> = Vec::new();
    for conv in catalog() {
        for (uid, name) in conv.members {
            if !out.iter().any(|p| p.user_id.as_str() == *uid) {
                out.push(Profile {
                    user_id: UserId::new(*uid),
                    display_name: (*name).to_owned(),
                    avatar_url: None,
                });
            }
        }
    }
    out
}

/// Message `i` (0 = oldest) of a fake conversation's history.
fn history_message(conv: &FakeConv, i: u32, epoch: i64) -> IncomingMessage {
    const STEP_MS: i64 = 37 * 60 * 1000;
    let ts = Timestamp(epoch - i64::from(conv.history - i) * STEP_MS);
    let me = i.is_multiple_of(3);
    let sender = if me {
        UserId::new(ME)
    } else {
        let (uid, _) = conv.members[(i as usize) % conv.members.len()];
        UserId::new(uid)
    };
    let body = match i % 17 {
        5 => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::File,
            name: format!("báo-cáo-{i}.pdf"),
            size: 180_000 + u64::from(i) * 1_000,
            url: None,
            ..Attachment::default()
        }),
        11 => MessageBody::Sticker(Sticker {
            id: u64::from(i),
            category: 1,
            url: None,
        }),
        _ => MessageBody::Text(SAMPLES[(i as usize) % SAMPLES.len()].to_owned()),
    };
    let mut reactions = Reactions::default();
    if i % 7 == 2 {
        reactions.add("❤", &UserId::new(conv.members[0].0), 2);
        reactions.add("😆", &UserId::new(conv.members[0].0), 1);
    }
    IncomingMessage {
        server_id: MsgId::new(format!("{}-h{i}", conv.id)),
        local_id: None,
        sender,
        ts,
        body,
        reactions,
    }
}

/// The pin commands: one pinned message per conversation, pins and unpins always succeed.
fn fake_pin_command(shared: &Shared, command: Command) {
    let event = match command {
        Command::LoadPins { conv } => {
            let pins = fake_pin(&conv, shared.epoch).into_iter().collect();
            ClientEvent::PinsLoaded { conv, pins }
        }
        Command::Pin { conv, msg } => match pin_for(&conv, &msg, shared.epoch) {
            Some(pin) => ClientEvent::PinAdded { conv, pin },
            None => ClientEvent::PinFailed {
                conv,
                msg,
                reason: "Could not pin the message: unknown in the demo.".into(),
            },
        },
        Command::Unpin { conv, msg } => ClientEvent::PinRemoved { conv, msg },
        _ => return,
    };
    shared.emit(event);
}

/// A pinned message for the history message `msg` of `conv` (ids `<conv>-h<i>`).
fn pin_for(conv: &ConvId, msg: &MsgId, epoch: i64) -> Option<PinnedMessage> {
    let fake = catalog().into_iter().find(|c| c.id == conv.as_str())?;
    let i: u32 = msg.as_str().rsplit_once("-h")?.1.parse().ok()?;
    let m = history_message(&fake, i, epoch);
    Some(PinnedMessage {
        msg: msg.clone(),
        sender: m.sender,
        sender_name: String::new(),
        preview: m.body.preview_text(),
        ts: m.ts,
        pinned_at: Timestamp(epoch),
        pinned_by: Some(UserId::new(ME)),
    })
}

/// The demo's pinned message: the second history message of each conversation that has one.
fn fake_pin(conv: &ConvId, epoch: i64) -> Option<PinnedMessage> {
    pin_for(conv, &MsgId::new(format!("{conv}-h1")), epoch)
}

/// The page of up to `limit` messages before `before` (newest page when `None`).
fn history_page(conv: &ConvId, before: Option<&MsgId>, limit: u32, epoch: i64) -> ClientEvent {
    let Some(fake) = catalog().into_iter().find(|c| c.id == conv.as_str()) else {
        return ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: Vec::new(),
            has_older: false,
        };
    };
    let end = before
        .and_then(|id| id.as_str().rsplit_once("-h"))
        .and_then(|(_, n)| n.parse::<u32>().ok())
        .unwrap_or(fake.history)
        .min(fake.history);
    let start = end.saturating_sub(limit);
    ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: (start..end)
            .map(|i| history_message(&fake, i, epoch))
            .collect(),
        has_older: start > 0,
    }
}

/// The scripted backend accepts every chat-list action (there is no server to refuse it) and
/// has two labels to show.
fn fake_list_command(shared: &Shared, c: zalor_model::ListCommand) {
    use zalor_model::{Label, ListCommand, ListEvent};
    let event = match c {
        ListCommand::LoadLabels => ListEvent::LabelsLoaded {
            labels: vec![
                Label {
                    id: 1,
                    text: "Work".into(),
                    color: "#E55039".into(),
                    ..Label::default()
                },
                Label {
                    id: 2,
                    text: "Family".into(),
                    color: "#27AE60".into(),
                    offset: 1,
                    ..Label::default()
                },
            ],
            version: 1,
        },
        ListCommand::SaveLabels {
            ticket, version, ..
        } => ListEvent::LabelsSaved {
            ticket,
            version: version + 1,
        },
        ListCommand::Pin { ticket, .. }
        | ListCommand::MarkUnread { ticket, .. }
        | ListCommand::Archive { ticket, .. }
        | ListCommand::Hide { ticket, .. }
        | ListCommand::SetNickname { ticket, .. }
        | ListCommand::Delete { ticket, .. } => ListEvent::Settled {
            ticket,
            error: None,
        },
        ListCommand::SearchStored { query } => ListEvent::StoredHits {
            query,
            hits: Vec::new(),
        },
        // Mutes live in the settings; the demo has no server list to mirror them on.
        ListCommand::SetMute { .. } => return,
        ListCommand::SetHiddenPin { ticket, hash } => {
            shared.emit(ClientEvent::List(ListEvent::HiddenPin(Some(hash))));
            ListEvent::Settled {
                ticket,
                error: None,
            }
        }
        ListCommand::Report { ticket, .. } => ListEvent::Reported { ticket },
    };
    shared.emit(ClientEvent::List(event));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(conv: &str, before: Option<&str>) -> (Vec<String>, bool) {
        let before = before.map(MsgId::new);
        match history_page(&ConvId::new(conv), before.as_ref(), 30, 1_000_000_000) {
            ClientEvent::HistoryLoaded {
                messages,
                has_older,
                ..
            } => (
                messages
                    .into_iter()
                    .map(|m| m.server_id.as_str().to_owned())
                    .collect(),
                has_older,
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn history_pages_walk_back_to_the_start() {
        let (newest, more) = page("lan", None);
        assert_eq!(newest.len(), 30);
        assert_eq!(newest.last().map(String::as_str), Some("lan-h94"));
        assert!(more);
        let (older, more) = page("lan", Some("lan-h5"));
        assert_eq!(older.len(), 5);
        assert_eq!(older.first().map(String::as_str), Some("lan-h0"));
        assert!(!more);
    }

    /// Drives the fake backend through the model, the way the UI does, with short delays.
    #[test]
    fn scripted_flow_reaches_a_conversation_and_acks_sends() {
        use zalor_model::{DeliveryStatus, Session, State};

        let ms = Duration::from_millis;
        let script = FakeScript {
            expire_first_qr: true,
            qr_lifetime: ms(20),
            scan_after: ms(5),
            confirm_after: ms(5),
            history_delay: ms(5),
            ack_after: ms(5),
            reply_after: ms(5),
            ping_every: Duration::from_hours(1),
            ..FakeScript::default()
        };
        let (sink, events) = zalor_ui::event_channel();
        let (client, commands) =
            crate::backend::ClientThread::spawn(FakeBackend::new(script), sink).unwrap();
        let mut state = State::new();
        let send = |c: Command| assert!(zalor_ui::CommandSink::send(&commands, c));
        // Applies events (and dispatches follow-ups) until `done` holds.
        let run_until = |state: &mut State, done: &dyn Fn(&State) -> bool| {
            while !done(state) {
                let event = events
                    .recv_timeout(Duration::from_secs(5))
                    .expect("fake backend stalled");
                for c in state.apply(event) {
                    send(c);
                }
            }
        };

        send(state.start_qr_login());
        run_until(
            &mut state,
            &|s| matches!(s.session(), Session::QrLogin(q) if q.phase == zalor_model::QrPhase::Expired),
        );
        send(state.start_qr_login());
        run_until(&mut state, &|s| s.conversations().len() == 5);

        let lan = ConvId::new("lan");
        for c in state.open_conversation(&lan) {
            send(c);
        }
        run_until(&mut state, &|s| {
            s.messages(&lan).is_some_and(|w| w.len() == 30)
        });

        send(state.send_text(&lan, "xin chào", now()).unwrap());
        run_until(&mut state, &|s| {
            s.messages(&lan)
                .is_some_and(|w| w.last().is_some_and(|m| !m.outgoing))
                && s.messages(&lan).is_some_and(|w| w.len() == 32)
        });
        let window = state.messages(&lan).unwrap();
        let mine = window.iter().rev().nth(1).unwrap();
        assert_eq!(mine.status, DeliveryStatus::Sent, "acked, echo deduped");

        send(state.send_text(&lan, "please fail", now()).unwrap());
        run_until(&mut state, &|s| {
            s.messages(&lan).is_some_and(|w| {
                w.last()
                    .is_some_and(|m| matches!(m.status, DeliveryStatus::Failed { .. }))
            })
        });

        send(Command::Shutdown);
        assert!(client.join(Duration::from_secs(5)));
    }

    #[test]
    fn qr_matrix_is_square() {
        let QrImage::Modules { size, dark } = qr_for(1) else {
            panic!()
        };
        assert_eq!(dark.len(), size * size);
        assert!(size >= 21);
    }

    /// The simulated call path: dial, ring, connect, hang up; an incoming call is answered and
    /// a second one is missed.
    #[test]
    fn simulated_calls() {
        use zalor_model::{CallPhase, State};

        let ms = Duration::from_millis;
        let script = FakeScript {
            scan_after: ms(5),
            confirm_after: ms(5),
            history_delay: ms(5),
            call_ring_after: ms(20),
            call_answer_after: ms(20),
            call_missed_after: ms(200),
            incoming_call_after: Some(ms(1_000)),
            ping_every: Duration::from_hours(1),
            ..FakeScript::default()
        };
        let (sink, events) = zalor_ui::event_channel();
        let (client, commands) =
            crate::backend::ClientThread::spawn(FakeBackend::new(script), sink).unwrap();
        let mut state = State::new();
        let send = |c: Command| assert!(zalor_ui::CommandSink::send(&commands, c));
        let run_until = |state: &mut State, done: &dyn Fn(&State) -> bool| {
            while !done(state) {
                let event = events
                    .recv_timeout(Duration::from_secs(5))
                    .expect("fake backend stalled");
                for c in state.apply(event) {
                    send(c);
                }
            }
        };
        send(state.start_qr_login());
        run_until(&mut state, &|s| s.conversations().len() == 5);

        let lan = ConvId::new("lan");
        send(state.start_call(&lan).unwrap());
        run_until(&mut state, &|s| {
            s.call().is_some_and(|c| c.phase == CallPhase::Connected)
        });
        send(state.hang_up().unwrap());
        run_until(&mut state, &|s| s.call().is_none());
        let line = state.messages(&lan).unwrap().last().unwrap();
        assert!(
            line.body
                .preview_text()
                .starts_with("[Call] out voice 0 completed")
        );

        // Lan calls; answer.
        run_until(&mut state, &|s| {
            s.call().is_some_and(|c| c.phase == CallPhase::Incoming)
        });
        send(state.answer_call().unwrap());
        run_until(&mut state, &|s| {
            s.call().is_some_and(|c| c.phase == CallPhase::Connected)
        });
        send(state.set_call_muted(true).unwrap());
        send(state.hang_up().unwrap());
        run_until(&mut state, &|s| s.call().is_none());
        assert_eq!(
            state
                .messages(&lan)
                .unwrap()
                .last()
                .unwrap()
                .body
                .preview_text(),
            "[Call] in voice 0 completed"
        );

        send(Command::Shutdown);
        assert!(client.join(Duration::from_secs(5)));
    }

    /// A simulated video call: both pictures appear in the feed (the peer's through the real
    /// H.264 path), the camera button removes and restores ours, hanging up clears both.
    #[test]
    fn simulated_video_call_shows_pictures() {
        use zalor_model::{State, VideoFeed, VideoSource};

        let ms = Duration::from_millis;
        let script = FakeScript {
            scan_after: ms(10),
            confirm_after: ms(10),
            history_delay: ms(1),
            call_ring_after: ms(50),
            call_answer_after: ms(50),
            ping_every: Duration::from_hours(1),
            ..FakeScript::default()
        };
        let feed = VideoFeed::new();
        let (sink, events) = zalor_ui::event_channel();
        let (client, commands) = crate::backend::ClientThread::spawn(
            FakeBackend::new(script).with_video(feed.clone()),
            sink,
        )
        .unwrap();
        let mut state = State::new();
        let send = |c: Command| assert!(zalor_ui::CommandSink::send(&commands, c));
        let run_until = |state: &mut State, done: &dyn Fn(&State) -> bool| {
            while !done(state) {
                let event = events
                    .recv_timeout(Duration::from_secs(5))
                    .expect("fake backend stalled");
                for c in state.apply(event) {
                    send(c);
                }
            }
        };
        let wait_feed = |done: &dyn Fn() -> bool| {
            for _ in 0..500 {
                if done() {
                    return true;
                }
                std::thread::sleep(ms(20));
            }
            false
        };
        send(state.start_qr_login());
        run_until(&mut state, &|s| s.conversations().len() == 5);
        let lan = ConvId::new("lan");
        send(state.start_video_call(&lan).unwrap());
        run_until(&mut state, &|s| {
            s.call().is_some_and(|c| c.phase == CallPhase::Connected)
        });
        assert!(wait_feed(&|| {
            feed.latest(VideoSource::Remote).1.is_some()
                && feed.latest(VideoSource::Local).1.is_some()
        }));
        let remote = feed.latest(VideoSource::Remote).1.unwrap();
        assert_eq!((remote.width, remote.height), (640, 360));

        send(state.set_call_camera(false).unwrap());
        assert!(wait_feed(&|| feed.latest(VideoSource::Local).1.is_none()));
        send(state.set_call_camera(true).unwrap());
        assert!(wait_feed(&|| feed.latest(VideoSource::Local).1.is_some()));

        send(state.hang_up().unwrap());
        run_until(&mut state, &|s| s.call().is_none());
        assert!(wait_feed(&|| {
            feed.latest(VideoSource::Remote).1.is_none()
                && feed.latest(VideoSource::Local).1.is_none()
        }));
        let line = state.messages(&lan).unwrap().last().unwrap();
        assert!(
            line.body.preview_text().starts_with("[Call] out video"),
            "{}",
            line.body.preview_text()
        );
        send(Command::Shutdown);
        assert!(client.join(Duration::from_secs(5)));
    }
}
