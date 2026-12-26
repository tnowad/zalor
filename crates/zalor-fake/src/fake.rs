//! `FakeBackend`: a scripted stand-in for zalo-client, so the app can be clicked through before
//! the real client is wired.
//!
//! Script: a QR code (optionally expiring first), "scanned" after a few seconds, then login, a
//! handful of conversations with paged history, acks for sends (text containing "fail" fails),
//! an echo plus a reply in direct chats, and a periodic message in a group. Calls are simulated
//! (with the `calls` feature): an outgoing call rings, then the peer picks up (a peer whose name
//! has "bận" is busy); an incoming call can be scripted. A video call shows real pictures without
//! a camera or network: the video side itself is supplied by the host through the [`CallVideo`]
//! hook (the desktop app wires it to its H.264 encoder/decoder; the web build has none and the
//! call is audio-only).
//!
//! Environment knobs:
//! - `ZALOR_FAKE_EXPIRE_QR=1`: the first QR code expires, to show the refresh flow.
//! - `ZALOR_FAKE_FAST=1`: shorten every delay.
//! - `ZALOR_FAKE_INCOMING_CALL=<seconds>`: Lan calls this many seconds after the chat list
//!   loads (missed after `call_missed_after` without an answer).
//! - `ZALOR_FAKE_INCOMING_VIDEO=1`: that call is a video call.

mod composer;
use composer::{fake_composer_command, group_tools_reply};
#[cfg(feature = "calls")]
mod calls;
#[cfg(feature = "calls")]
pub use calls::*;
mod data;
use data::{catalog, fake_list_command, fake_pin_command, history_page, profiles};

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use zalor_model::e2ee::{E2eeSetup, SetupKeys, SetupStep};

use tokio::sync::mpsc::UnboundedReceiver;
#[cfg(not(feature = "calls"))]
use zalor_model::CallOutcome;
use zalor_model::{
    Account, ClientEvent, Command, ConnectionState, ConvId, IncomingMessage, ListEvent, LocalId,
    MessageBody, MsgId, QrImage, SyncPhase, SyncStatus, Timestamp, UserId,
};
use zalor_ui::EventSink;

use crate::backend::Backend;
use crate::rt;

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

static CONNECTIONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CONNECTION_LOG: std::sync::OnceLock<fn(u32, bool)> = std::sync::OnceLock::new();

/// Spike S3: tells each "connection" (one run of the backend) of this process as it opens
/// (`true`) and closes, numbered from 1.
pub fn set_connection_log(log: fn(u32, bool)) {
    let _ = CONNECTION_LOG.set(log);
}

fn connection(number: u32, open: bool) {
    log::info!("fake backend: connection {number} open={open}");
    if let Some(log) = CONNECTION_LOG.get() {
        log(number, open);
    }
}

pub struct FakeBackend {
    script: FakeScript,
    #[cfg(feature = "calls")]
    video: zalor_model::VideoFeed,
    #[cfg(feature = "calls")]
    call_video: Option<CallVideoFactory>,
}

impl FakeBackend {
    pub fn new(script: FakeScript) -> Self {
        Self {
            script,
            #[cfg(feature = "calls")]
            video: zalor_model::VideoFeed::new(),
            #[cfg(feature = "calls")]
            call_video: None,
        }
    }

    /// Where the pictures of simulated video calls go (the UI's feed).
    #[cfg(feature = "calls")]
    #[must_use]
    pub fn with_video(mut self, feed: zalor_model::VideoFeed) -> Self {
        self.video = feed;
        self
    }

    /// How a simulated video call gets its pictures. Without a factory (the web build) a video
    /// call is still simulated, but audio-only.
    #[cfg(feature = "calls")]
    #[must_use]
    pub fn with_call_video(mut self, factory: CallVideoFactory) -> Self {
        self.call_video = Some(factory);
        self
    }
}

/// State shared by the backend's tasks.
pub(crate) struct Shared {
    pub(crate) script: FakeScript,
    events: EventSink,
    #[cfg(feature = "calls")]
    video: zalor_model::VideoFeed,
    /// History is laid out backwards from this time.
    epoch: i64,
    next_server_id: AtomicU64,
    /// Own stickers and the like, kept while the demo runs.
    pub(crate) my: std::sync::Mutex<zalor_model::my_stickers::MyStickers>,
    qr_count: AtomicU64,
    #[cfg(feature = "calls")]
    call_video: Option<CallVideoFactory>,
}

impl Shared {
    pub(crate) fn emit(&self, event: ClientEvent) {
        log::debug!("fake event: {event:?}");
        if !self.events.send(event) {
            log::debug!("UI is gone; dropping fake event");
        }
    }

    pub(crate) fn server_id(&self, conv: &ConvId) -> MsgId {
        let n = self.next_server_id.fetch_add(1, Ordering::Relaxed);
        MsgId::new(format!("{conv}-s{n}"))
    }
}

pub(crate) fn now() -> Timestamp {
    Timestamp(rt::now_millis())
}

fn abort(task: &mut Option<rt::Task>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}

impl Backend for FakeBackend {
    #[expect(clippy::too_many_lines, reason = "one arm per command")]
    async fn run(self, mut commands: UnboundedReceiver<Command>, events: EventSink) {
        let number = CONNECTIONS.fetch_add(1, Ordering::SeqCst) + 1;
        connection(number, true);
        let shared = Arc::new(Shared {
            script: self.script,
            events,
            #[cfg(feature = "calls")]
            video: self.video,
            epoch: now().millis(),
            next_server_id: AtomicU64::new(1),
            my: std::sync::Mutex::default(),
            qr_count: AtomicU64::new(0),
            #[cfg(feature = "calls")]
            call_video: self.call_video,
        });
        let mut login: Option<rt::Task> = None;
        let mut pinger: Option<rt::Task> = None;
        let mut sync: Option<rt::Task> = None;
        // The running call's command feed, shared with the scripted incoming call.
        #[cfg(feature = "calls")]
        let call: Arc<CallSlot> = Arc::default();
        #[cfg(feature = "calls")]
        let mut ringer: Option<rt::Task> = None;

        while let Some(command) = commands.recv().await {
            log::debug!("fake backend: {command:?}");
            match command {
                Command::SaveWriting { seq, .. } => shared.emit(ClientEvent::WritingSaved {
                    seq,
                    ok: true,
                    at: Timestamp(0),
                }),
                Command::StartQrLogin | Command::LogInAgain => {
                    abort(&mut login);
                    login = Some(rt::spawn(login_flow(shared.clone())));
                }
                Command::CancelQrLogin => abort(&mut login),
                // Nothing is imported into the demo.
                Command::DeleteImportedHistory => {}
                Command::Password(c) => crate::password::command(&shared, c),
                Command::Logout => {
                    abort(&mut pinger);
                    shared.emit(ClientEvent::LoggedOut { reason: None });
                }
                // The demo's groups are always as listed.
                Command::CheckGroups => {}
                Command::LoadConversations => {
                    shared.emit(ClientEvent::ConversationsLoaded(
                        catalog().iter().map(|c| c.summary(shared.epoch)).collect(),
                    ));
                    // Nothing is hidden; a notification's chat waits to hear so.
                    shared.emit(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
                    if pinger.is_none() {
                        pinger = Some(rt::spawn(ping_flow(shared.clone())));
                    }
                    #[cfg(feature = "calls")]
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
                    rt::spawn(async move {
                        rt::sleep(shared.script.history_delay).await;
                        let event = history_page(&conv, before.as_ref(), limit, shared.epoch);
                        shared.emit(event);
                    });
                }
                // The fake account keeps no history on disk.
                Command::LoadTrimmedHistory {
                    conv,
                    before,
                    limit,
                    ..
                } => {
                    let page = history_page(&conv, Some(&before), limit, shared.epoch);
                    shared.emit(page);
                }
                Command::LoadHistoryUntil { conv, target, .. } => {
                    shared.emit(ClientEvent::HistoryLocated {
                        conv,
                        target,
                        found: None,
                    });
                }
                Command::SearchHistory {
                    conv,
                    query,
                    filter,
                } => shared.emit(ClientEvent::HistorySearched {
                    conv,
                    query,
                    filter,
                    hits: Vec::new(),
                }),
                Command::SendText {
                    conv,
                    local_id,
                    text,
                } => {
                    rt::spawn(send_flow(shared.clone(), conv, local_id, text));
                }
                c @ (Command::SendRich { .. }
                | Command::SendUrgent { .. }
                | Command::SendSticker { .. }
                | Command::LoadGroupMembers { .. }
                | Command::LoadStickerPacks
                | Command::SetFavoriteStickers(_)
                | Command::LoadStickerStore
                | Command::EditStickerPacks(_)
                | Command::LoadStickers { .. }
                | Command::SearchStickers { .. }
                | Command::LoadSticker { .. }
                | Command::LoadStickerPackInfo { .. }
                | Command::LoadSuggestKeywords
                | Command::SuggestStickers { .. }
                | Command::LoadQuickMessages
                | Command::MyStickers(_)
                | Command::SaveQuickMessage { .. }
                | Command::DeleteQuickMessage { .. }) => fake_composer_command(&shared, c),
                Command::SaveDraft { .. }
                | Command::DropOlderDraft { .. }
                | Command::SaveRecentSearches(_)
                | Command::SaveSearchWords(_) => {}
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
                Command::ReadLocalPhoto { urls } => {
                    if let Some(asked) = urls.into_iter().next() {
                        shared.emit(ClientEvent::LocalPhoto { asked, found: None });
                    }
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
                Command::KeepFile { url, .. } => {
                    shared.emit(ClientEvent::FileKept { url, path: None });
                }
                Command::CancelDownload { url } => {
                    // Nothing downloads in the demo; the answer keeps the model's marks right.
                    shared.emit(ClientEvent::FileCancelled { url });
                }
                Command::React { conv, msg, emoji } => {
                    // The server's echo of the own reaction (the model applied it already).
                    shared.emit(ClientEvent::ReactionChanged {
                        conv,
                        msg,
                        user: UserId::new(ME),
                        emoji,
                        action: None,
                    });
                }
                c @ (Command::LoadPins { .. }
                | Command::Pin { .. }
                | Command::Unpin { .. }
                | Command::PinToTop { .. }) => {
                    fake_pin_command(&shared, c);
                }
                Command::SyncFromPhone => {
                    abort(&mut sync);
                    sync = Some(rt::spawn(sync_flow(shared.clone())));
                }
                Command::CancelSync => {
                    if sync.take().is_some_and(|t| {
                        t.abort();
                        true
                    }) {
                        shared.emit(sync_status(SyncPhase::Failed, "The sync was cancelled."));
                    }
                }
                #[cfg(feature = "calls")]
                c @ (Command::StartCall { .. }
                | Command::AnswerCall
                | Command::DeclineCall
                | Command::HangUpCall
                | Command::SetCallMuted { .. }
                | Command::SetCallCamera { .. }
                | Command::Call(zalor_model::CallCommand::Hold { .. })) => {
                    fake_call_command(&shared, &call, c);
                }
                #[cfg(not(feature = "calls"))]
                Command::StartCall { conv, peer, video } => shared.emit(ClientEvent::CallEnded {
                    call_id: None,
                    conv,
                    peer,
                    outgoing: true,
                    video,
                    outcome: CallOutcome::Failed("calls are not available in this build".into()),
                    duration_s: 0,
                    ts: now(),
                }),
                #[cfg(not(feature = "calls"))]
                Command::AnswerCall
                | Command::DeclineCall
                | Command::HangUpCall
                | Command::SetCallMuted { .. }
                | Command::SetCallCamera { .. } => shared.emit(ClientEvent::Error {
                    message: "calls are not available in this build".into(),
                }),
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
                // The fake has the one account.
                Command::NetworkChanged | Command::FollowRedirect { .. } | Command::Accounts(_) => {
                }
                Command::Reconnect => {
                    shared.emit(ClientEvent::Connection(ConnectionState::Online));
                }
                Command::Link(zalor_model::LinkCommand::Load { conv, url }) => {
                    // A demo card for any link; the real backend asks `parselink`.
                    let link = zalor_model::OutLink {
                        href: url.clone(),
                        title: "Demo page".into(),
                        desc: "A link preview from the demo backend.".into(),
                        src: "example.test".into(),
                        media: "{}".into(),
                        ..zalor_model::OutLink::default()
                    };
                    shared.emit(ClientEvent::Link(zalor_model::LinkEvent::Loaded {
                        conv,
                        url,
                        link: Some(link),
                    }));
                }
                Command::Link(zalor_model::LinkCommand::Send {
                    conv,
                    local_id,
                    text,
                    ..
                }) => {
                    rt::spawn(send_flow(shared.clone(), conv, local_id, text.text));
                }
                Command::Gif(zalor_model::GifCommand::Feed {
                    keyword, offset, ..
                }) => {
                    // The demo has no GIF service: every list is empty.
                    shared.emit(ClientEvent::Gif(zalor_model::GifEvent::Feed {
                        keyword,
                        offset,
                        items: Some(Vec::new()),
                    }));
                }
                Command::Gif(zalor_model::GifCommand::Send { conv, local_id, .. }) => {
                    rt::spawn(send_flow(shared.clone(), conv, local_id, "[GIF]".into()));
                }
                Command::Attach(c) => crate::attach::command(&shared, c),
                Command::Catalog(c) => shared.emit(crate::business::catalog_reply(c)),
                Command::GroupTools(c) => shared.emit(group_tools_reply(c)),
                Command::GroupAdmin(c) => crate::group_admin::command(&shared, c),
                Command::Contacts(c) => crate::contacts::command(&shared, c),
                Command::Privacy(c) => crate::account::privacy(&shared, &c),
                Command::Security(c) => crate::account::security(&shared, c),
                Command::Translate(c) => crate::chat_extras::translate(&shared, &c),
                Command::Todo(c) => crate::todo::command(&shared, c),
                Command::AutoReply(c) => crate::business::auto_reply(&shared, c),
                Command::Vanish(c) => crate::chat_extras::vanish(&shared, c, ME),
                Command::DisableE2ee(conv) => {
                    shared.emit(ClientEvent::E2eeStatus { conv, status: None });
                }
                // The made-up phone answers at once.
                Command::E2eeSetup(_) => shared.emit(ClientEvent::E2eeSetup(E2eeSetup {
                    keys: SetupKeys::Registered {
                        since: Some(Timestamp(1_800_000_000_000)),
                        devices: vec![0, 1],
                    },
                    step: SetupStep::Done,
                })),
                // The fake keeps no notices.
                Command::AcknowledgeSecurity { .. } => {}
                Command::VoiceToText { url } => shared.emit(ClientEvent::VoiceText {
                    url,
                    state: zalor_model::VoiceText::Done {
                        text: "This is what the voice message says.".into(),
                        truncated: false,
                    },
                }),
                Command::MyProfile(c) => {
                    use zalor_model::{MyProfileCommand, MyProfileEvent};
                    shared.emit(ClientEvent::MyProfile(match c {
                        MyProfileCommand::Update(_) => MyProfileEvent::Saved { avatar: false },
                        MyProfileCommand::SetAvatar { .. }
                        | MyProfileCommand::ReuseAvatar { .. } => {
                            MyProfileEvent::Saved { avatar: true }
                        }
                        MyProfileCommand::SetMode(mode) => MyProfileEvent::ModeSet(mode),
                        MyProfileCommand::LoadAvatarHistory(_) => MyProfileEvent::AvatarHistory {
                            photos: vec![zalor_model::OldAvatar {
                                id: "1".into(),
                                thumb_url: String::new(),
                                url: String::new(),
                            }],
                            next: None,
                        },
                    }));
                }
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
                Command::ForwardMany { targets, .. } => shared.emit(ClientEvent::Forwarded {
                    sent: targets,
                    failed: Vec::new(),
                }),
                Command::Recall { conv, msgs } => {
                    for msg in msgs {
                        shared.emit(ClientEvent::MessageRecalled {
                            conv: conv.clone(),
                            msg,
                        });
                    }
                }
                Command::Gallery(command) => {
                    use zalor_model::gallery::{GalleryCommand, GalleryEvent};
                    match command {
                        GalleryCommand::Load => {
                            shared.emit(ClientEvent::Gallery(GalleryEvent::Loaded {
                                index: Box::default(),
                                truncated: false,
                            }));
                        }
                        GalleryCommand::Check { picks } => {
                            let asked = picks
                                .into_iter()
                                .flat_map(|(c, msgs)| msgs.into_iter().map(move |m| (c.clone(), m)))
                                .collect();
                            shared.emit(ClientEvent::Gallery(GalleryEvent::Checked(Box::new(
                                zalor_model::gallery::Checked {
                                    asked,
                                    ..Default::default()
                                },
                            ))));
                        }
                        GalleryCommand::FindSimilar => {
                            shared.emit(ClientEvent::Gallery(GalleryEvent::Similar {
                                groups: Vec::new(),
                                looked: 0,
                            }));
                        }
                        GalleryCommand::Forward { targets, .. } => {
                            shared.emit(ClientEvent::Forwarded {
                                sent: targets,
                                failed: Vec::new(),
                            });
                        }
                        GalleryCommand::DeleteForMe { picks } => {
                            for (conv, msgs) in picks {
                                for msg in msgs {
                                    let conv = conv.clone();
                                    shared.emit(ClientEvent::MessageDeleted { conv, msg });
                                }
                            }
                        }
                    }
                }
                Command::DeleteMessage { conv, msg, only_me } => {
                    shared.emit(if only_me {
                        ClientEvent::MessageDeleted { conv, msg }
                    } else {
                        ClientEvent::MessageRecalled { conv, msg }
                    });
                }
                Command::AddMembers { conv, users } => shared.emit(ClientEvent::MembersAdded {
                    conv,
                    added: users,
                    refused: Vec::new(),
                }),
                Command::Invite(c) => crate::group_admin::invite(&shared, c),
                Command::Shutdown => break,
                // The demo sends at once: nothing is ever queued.
                Command::Outbox(_) => {}
            }
        }
        #[cfg(feature = "calls")]
        abort(&mut ringer);
        abort(&mut login);
        abort(&mut pinger);
        abort(&mut sync);
        connection(number, false);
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
    rt::sleep(Duration::from_millis(1500)).await;
    shared.emit(sync_status(
        SyncPhase::Running,
        "Receiving messages (fake)…",
    ));
    rt::sleep(Duration::from_millis(1500)).await;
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
        rt::sleep(lifetime).await;
        shared.emit(ClientEvent::QrExpired);
        return;
    }
    rt::sleep(shared.script.scan_after).await;
    shared.emit(ClientEvent::QrScanned {
        display_name: "Bạn Demo".into(),
        avatar_url: None,
    });
    rt::sleep(shared.script.confirm_after).await;
    signed_in(shared).await;
}

pub(crate) async fn signed_in(shared: Arc<Shared>) {
    shared.emit(ClientEvent::Connection(ConnectionState::Connecting));
    shared.emit(ClientEvent::LoggedIn(Account {
        user_id: UserId::new(ME),
        display_name: "Bạn Demo".into(),
        phone: None,
        avatar_url: None,
    }));
    // No demo chat is encrypted until one says so.
    shared.emit(ClientEvent::E2eeListed {
        peers: true,
        groups: true,
    });
    // The demo account has important and urgent marks turned on.
    shared.emit(ClientEvent::UrgencyConfig(zalor_model::UrgencyConfig {
        enabled: true,
        ..zalor_model::UrgencyConfig::default()
    }));
    shared.emit(ClientEvent::ProfilesLoaded(profiles()));
    shared.emit(ClientEvent::WritingLoaded(Box::default()));
    shared.emit(ClientEvent::E2eeSetup(E2eeSetup {
        keys: SetupKeys::None,
        step: SetupStep::Idle,
    }));
    rt::sleep(Duration::from_millis(300)).await;
    shared.emit(ClientEvent::Connection(ConnectionState::Online));
}

async fn send_flow(shared: Arc<Shared>, conv: ConvId, local_id: LocalId, text: String) {
    rt::sleep(shared.script.ack_after).await;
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
    rt::sleep(shared.script.reply_after).await;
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
    let mut k = 1u64;
    loop {
        rt::sleep(shared.script.ping_every).await;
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
        k += 1;
    }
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

    #[test]
    fn qr_matrix_is_square() {
        let QrImage::Modules { size, dark } = qr_for(1) else {
            panic!()
        };
        assert_eq!(dark.len(), size * size);
        assert!(size >= 21);
    }
}
