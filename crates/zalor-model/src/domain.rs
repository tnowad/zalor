//! Domain types: accounts, profiles, conversations and messages.

use crate::compose::RichText;
use crate::content::{Album, ContactCard, LinkPreview, Location, Poll};
use crate::ids::{ConvId, LocalId, MsgId, Timestamp, UserId};
use crate::reactions::Reactions;

/// The signed-in account.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Account {
    pub user_id: UserId,
    pub display_name: String,
    pub phone: Option<String>,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct Account { user_id });

/// Another user as the account sees them.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    pub user_id: UserId,
    /// The name to show: the account's alias for this user if set, else their Zalo name.
    pub display_name: String,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct Profile { user_id });

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ConversationKind {
    /// A one-to-one chat with `peer`.
    Direct { peer: UserId },
    /// A group chat.
    Group { member_count: u32 },
}

/// The last message of a conversation, as shown in the chat list.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Preview {
    pub sender: UserId,
    pub text: String,
    pub ts: Timestamp,
}

zalo_redact::redacted_debug!(struct Preview { sender, ts });

/// The chat-list tab a conversation is in (Zalo's "Focused" / "Other", from
/// `archivedchat/list`).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum ChatTab {
    #[default]
    Focused,
    Other,
}

#[allow(clippy::struct_excessive_bools)] // independent flags of one conversation
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Conversation {
    pub id: ConvId,
    pub kind: ConversationKind,
    pub name: String,
    pub avatar_url: Option<String>,
    /// `None` when there is no message to show (a conversation known only by its activity
    /// time, or the "My Documents" row).
    pub last_message: Option<Preview>,
    /// Sort key of the chat list. Usually the time of the last message.
    pub last_activity: Timestamp,
    pub unread: u32,
    /// Marked unread by hand on some device ("Mark as unread"): shown as a dot until opened.
    pub marked_unread: bool,
    /// Pin order, higher first; `None` when not pinned.
    pub pin_ts: Option<i64>,
    pub tab: ChatTab,
    /// The first members of a group, for the avatar composite of a group without a picture
    /// (the official client's `topMember`). Empty for 1-1 chats and until the client has them.
    #[serde(default)] // absent in caches written before member avatars
    pub top_members: Vec<TopMember>,
    /// A 1-1 chat with a non-friend the account never wrote to: shown behind the one
    /// "Strangers" row of the chat list ([`crate::State::chat_list`]).
    pub stranger: bool,
    /// "My Cloud" or an Official Account (docs/re/oa-templates.md §3, §4).
    #[serde(default)] // absent in caches written before special chats
    pub special: SpecialChat,
    /// Bumped by the model on every change, so views can cache by `(id, rev)`.
    pub rev: u64,
}

zalo_redact::redacted_debug!(struct Conversation { id, last_activity, unread, marked_unread, pin_ts, stranger, rev });

/// A member shown in a group's avatar composite: who, and the picture to draw (`id`, `dName`
/// and `avatar` of the official `topMember` entries).
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TopMember {
    pub user_id: UserId,
    pub name: String,
    pub avatar_url: Option<String>,
}

zalo_redact::redacted_debug!(struct TopMember { user_id });

/// A conversation the official client draws differently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SpecialChat {
    #[default]
    None,
    /// The "send to me" pseudo account (`send2me_id`): "My Cloud" / "My Documents", a cloud
    /// icon, a fixed subtitle.
    MyCloud,
    /// An Official Account (profile `type >= 1`): no online dot, a verified badge when
    /// `verified`.
    Official { verified: bool },
}

impl Conversation {
    pub fn new(id: ConvId, kind: ConversationKind, name: impl Into<String>) -> Self {
        Self {
            id,
            kind,
            name: name.into(),
            avatar_url: None,
            last_message: None,
            last_activity: Timestamp::default(),
            unread: 0,
            marked_unread: false,
            pin_ts: None,
            tab: ChatTab::Focused,
            top_members: Vec::new(),
            stranger: false,
            special: SpecialChat::None,
            rev: 0,
        }
    }

    /// Whether a stored copy of `self` and of `other` would say the same: everything but `rev`.
    pub fn same_stored(&self, other: &Self) -> bool {
        // Every field is named, so that a new one cannot be forgotten here.
        let Self {
            id,
            kind,
            name,
            avatar_url,
            last_message,
            last_activity,
            unread,
            marked_unread,
            pin_ts,
            tab,
            top_members,
            stranger,
            special,
            rev: _,
        } = self;
        *id == other.id
            && *kind == other.kind
            && *name == other.name
            && *avatar_url == other.avatar_url
            && *last_message == other.last_message
            && *last_activity == other.last_activity
            && *unread == other.unread
            && *marked_unread == other.marked_unread
            && *pin_ts == other.pin_ts
            && *tab == other.tab
            && *top_members == other.top_members
            && *stranger == other.stranger
            && *special == other.special
    }

    pub fn is_group(&self) -> bool {
        matches!(self.kind, ConversationKind::Group { .. })
    }

    pub fn is_pinned(&self) -> bool {
        self.pin_ts.is_some()
    }

    /// Whether the chat list shows it as unread (a count or a hand-set mark).
    pub fn has_unread(&self) -> bool {
        self.unread > 0 || self.marked_unread
    }
}

/// One line of the chat list ([`crate::State::chat_list`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListEntry<'a> {
    Conversation(&'a Conversation),
    /// The stranger conversations of the tab folded into one row, placed by the newest.
    Strangers {
        count: usize,
        unread: u32,
        newest: &'a Conversation,
    },
    /// The Official Account conversations of the tab folded into one "Media Box" row, placed
    /// by the newest, or first when it is pinned.
    MediaBox {
        count: usize,
        unread: u32,
        newest: &'a Conversation,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttachmentKind {
    /// A photo (or a doodle). `0` sides when unknown.
    Image {
        width: u32,
        height: u32,
    },
    Video {
        width: u32,
        height: u32,
    },
    /// An animated GIF, shown as its first frame.
    Gif {
        width: u32,
        height: u32,
    },
    /// A voice message.
    Voice,
    #[default]
    File,
}

impl AttachmentKind {
    /// The picture's size, for kinds shown as a picture.
    pub fn picture_size(self) -> Option<(u32, u32)> {
        match self {
            Self::Image { width, height }
            | Self::Video { width, height }
            | Self::Gif { width, height } => Some((width, height)),
            Self::Voice | Self::File => None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Attachment {
    pub kind: AttachmentKind,
    /// File name, or the caption of a photo.
    pub name: String,
    /// Bytes; 0 when unknown.
    pub size: u64,
    /// The content: the picture as shown inline, or the video, voice or file to download.
    pub url: Option<String>,
    /// A smaller picture for the bubble (a video's poster, a photo's thumbnail).
    pub thumb_url: Option<String>,
    /// The full-size picture for the viewer, when it differs from `url`.
    pub full_url: Option<String>,
    /// Videos and voice messages; 0 when unknown.
    pub duration_ms: u32,
    /// Set for a photo sent as part of an album.
    pub album: Option<Album>,
    /// A file that is a zipped folder (`params.fType` 2).
    #[serde(default)]
    pub folder: bool,
    /// A photo (with its caption) marked important or urgent.
    #[serde(default)]
    pub urgency: Option<crate::urgency::Urgency>,
}

zalo_redact::redacted_debug!(struct Attachment { size, duration_ms, folder });

/// What the official client cuts off a folder's zip name (`folderConfig.replaceSuffixs`).
const FOLDER_SUFFIXES: [&str; 2] = ["[fromZaloPC]", "[ZaloPC_Folder]"];

impl Attachment {
    /// The name to show: a folder's zip name without `.zip` and the client's marker suffix.
    pub fn title(&self) -> &str {
        match self.name.strip_suffix(".zip") {
            Some(stem) if self.folder => FOLDER_SUFFIXES
                .iter()
                .find_map(|s| stem.strip_suffix(s))
                .unwrap_or(stem),
            _ => &self.name,
        }
    }

    /// The picture to show in the bubble: the thumbnail, else the content of a picture kind.
    pub fn preview_url(&self) -> Option<&str> {
        self.thumb_url.as_deref().or(match self.kind {
            AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } => self.url.as_deref(),
            _ => None,
        })
    }

    /// The picture for the full-size viewer.
    pub fn viewer_url(&self) -> Option<&str> {
        self.full_url.as_deref().or(self.url.as_deref())
    }

    /// The caption of a photo or video, drawn under the picture. Empty for other kinds and for
    /// the placeholder file name a video without a caption gets.
    pub fn caption(&self) -> Option<&str> {
        let t = self.name.trim();
        let shown = matches!(
            self.kind,
            AttachmentKind::Image { .. } | AttachmentKind::Video { .. }
        );
        (shown && !t.is_empty() && t != "video.mp4").then_some(t)
    }
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sticker {
    pub id: u64,
    pub category: u64,
    pub url: Option<String>,
}

zalo_redact::redacted_debug!(struct Sticker { id, category });

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MessageBody {
    Text(String),
    /// Text with styles and/or mentions (`textProperties`, `mentions`), or a reply
    /// ([`RichText::quote`]).
    RichText(RichText),
    Attachment(Attachment),
    Sticker(Sticker),
    /// A call line ("Outgoing call · 1:05"), added when a call ends.
    Call(CallRecord),
    Link(LinkPreview),
    Contact(ContactCard),
    Location(Location),
    Poll(Poll),
    /// A to-do assigned in the chat.
    Todo(String),
    /// A `chat.todo` line that says which task it is about: drawn as a task card.
    Task(Box<crate::todo::TaskCard>),
    /// A bank account card the account sent ("send bank account", `crate::attach`). The
    /// server's copy comes back as a web card; this is the pending message's body.
    BankAccount(crate::attach::BankCard),
    /// An Official Account list, e-card, widget or other card-shaped template
    /// ([`crate::template`]).
    Template(Box<crate::template::Template>),
    /// A system line (member joined, group renamed, ...), drawn centred without a bubble.
    /// Plain text, or a line kept as data ([`crate::system_line`]); so is [`Poll::event`].
    Notice(String),
    /// The sender recalled the message.
    Recalled,
    /// A message type zalor does not show; `msg_type` is Zalo's name for it.
    Unsupported {
        msg_type: String,
    },
}

zalo_redact::redacted_debug!(
    enum MessageBody {
        Text,
        Todo,
        Notice,
        Recalled,
        Unsupported,
    },
    nested {
        RichText,
        Attachment,
        Sticker,
        Call,
        Link,
        Contact,
        Location,
        Poll,
        Task,
        BankAccount,
        Template
    }
);

/// The text shown for a recalled message.
pub const RECALLED_TEXT: &str = "Message recalled";
/// The most characters of a preview line: a message can be as long as a book, and the chat list
/// and notifications lay out what they are given.
pub const PREVIEW_CHARS: usize = 300;

/// The text of a `chat.vanish` tombstone: a disappearing message that is gone (PC
/// `STR_VANISH_MSG`).
pub const VANISHED_TEXT: &str = "[Message was deleted]";

/// "Unsupported message (type X)"; a `chat.vanish` tombstone is [`VANISHED_TEXT`].
pub fn unsupported_text(msg_type: &str) -> String {
    if msg_type == "chat.vanish" {
        return VANISHED_TEXT.to_owned();
    }
    match msg_type {
        "chat.sync.theme" => "The chat theme was changed".to_owned(),
        "chat.video.memo" => "[Video message]".to_owned(),
        "chat.video.live.msg" => "[Live video]".to_owned(),
        "chat.livelocation" => "[Live location]".to_owned(),
        _ => format!("Unsupported message (type {msg_type})"),
    }
}

impl MessageBody {
    /// The sender's "Important" or "Urgent" mark.
    pub fn urgency(&self) -> Option<crate::urgency::Urgency> {
        match self {
            Self::RichText(r) => r.urgency,
            Self::Attachment(a) => a.urgency,
            _ => None,
        }
    }

    /// One-line text for the chat list and notifications, cut at [`PREVIEW_CHARS`].
    pub fn preview_text(&self) -> String {
        let mut line = self.first_line();
        if let Some((at, _)) = line.char_indices().nth(PREVIEW_CHARS) {
            line.truncate(at);
            line.push('…');
        }
        line
    }

    fn first_line(&self) -> String {
        let first = |t: &str| t.lines().next().unwrap_or_default().to_owned();
        let tagged = |tag: &str, detail: &str| {
            let detail = first(detail);
            if detail.is_empty() {
                format!("[{tag}]")
            } else {
                format!("[{tag}] {detail}")
            }
        };
        match self {
            Self::Text(text) => first(text),
            Self::RichText(r) => match r.urgency {
                Some(u) => format!("{} {}", u.tag(), first(&r.text)),
                None => first(&r.text),
            },
            Self::Attachment(a) => match a.kind {
                AttachmentKind::Image { .. } => "[Image]".to_owned(),
                AttachmentKind::Video { .. } => "[Video]".to_owned(),
                AttachmentKind::Gif { .. } => "[GIF]".to_owned(),
                AttachmentKind::Voice => "[Voice]".to_owned(),
                AttachmentKind::File if a.folder => format!("[Folder] {}", first(a.title())),
                AttachmentKind::File => format!("[File] {}", first(&a.name)),
            },
            Self::Sticker(_) => "[Sticker]".to_owned(),
            Self::Call(c) => c.marker(),
            Self::Link(l) => tagged("Link", if l.title.is_empty() { &l.url } else { &l.title }),
            Self::Contact(c) => tagged("Contact", &c.name),
            Self::Location(l) if l.live.is_some() => "[Live location]".to_owned(),
            Self::Location(l) => tagged("Location", &l.label),
            Self::Poll(p) => match &p.event {
                Some(e) => crate::system_line::preview(e),
                None => tagged("Poll", &p.question),
            },
            Self::Todo(t) => tagged("To-do", t),
            Self::Task(c) => tagged("To-do", &c.task.content),
            Self::BankAccount(b) => tagged("Bank account", &b.bank_name),
            Self::Template(t) => t.preview_text(),
            Self::Notice(t) => crate::system_line::preview(t),
            Self::Recalled => RECALLED_TEXT.to_owned(),
            Self::Unsupported { msg_type } => unsupported_text(msg_type),
        }
    }

    /// The text of a text message (plain or rich), for copying.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(t) | Self::Todo(t) => Some(t),
            Self::RichText(r) => Some(&r.text),
            _ => None,
        }
    }

    /// The chips an Official Account offers with the message.
    pub fn quick_replies(&self) -> &[crate::QuickReply] {
        match self {
            Self::RichText(r) => &r.quick_replies,
            Self::Template(t) => &t.quick_replies,
            _ => &[],
        }
    }

    /// Centred system lines drawn without a bubble: notices, and poll votes and changes.
    pub fn is_notice(&self) -> bool {
        matches!(
            self,
            Self::Notice(_) | Self::Poll(Poll { event: Some(_), .. })
        )
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum DeliveryStatus {
    /// Sent optimistically, waiting for the server ack.
    Pending,
    /// Acknowledged by the server (or received from it).
    Sent,
    /// Delivered to the recipient (a delivery receipt arrived).
    Delivered,
    /// Read by the recipient (a seen receipt arrived).
    Seen,
    /// The send failed; the UI offers a retry.
    Failed { reason: String },
}

zalo_redact::redacted_debug!(
    enum DeliveryStatus {
        Pending,
        Sent,
        Delivered,
        Seen,
        Failed,
    }
);

impl DeliveryStatus {
    /// The server knows the message: `Pending` and `Failed` become `Sent`; receipts already
    /// applied are kept.
    pub(crate) fn settle(&mut self) {
        if matches!(self, Self::Pending | Self::Failed { .. }) {
            *self = Self::Sent;
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Message {
    /// Stable row id, assigned by the model. Unlike the server id it exists from the first
    /// optimistic insert, and unlike the order key it survives reconciliation.
    pub uid: u64,
    /// Set for messages sent from this client.
    pub local_id: Option<LocalId>,
    /// Set once the server knows the message.
    pub server_id: Option<MsgId>,
    pub sender: UserId,
    /// Sent by the signed-in account.
    pub outgoing: bool,
    pub ts: Timestamp,
    pub body: MessageBody,
    pub status: DeliveryStatus,
    pub reactions: Reactions,
    /// Bumped on every change to this message.
    pub rev: u64,
}

zalo_redact::redacted_debug!(struct Message { uid, local_id, server_id, sender, outgoing, ts, rev });

/// A message as it arrives from the server: realtime, history or the echo of an own send.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IncomingMessage {
    pub server_id: MsgId,
    /// The `cliMsgId` the sender attached, if any. Used to reconcile own optimistic sends.
    pub local_id: Option<LocalId>,
    pub sender: UserId,
    pub ts: Timestamp,
    pub body: MessageBody,
    pub reactions: Reactions,
}

zalo_redact::redacted_debug!(struct IncomingMessage { server_id, local_id, sender, ts });

/// Bytes of a login QR code.
#[derive(Clone, PartialEq, Eq)]
pub enum QrImage {
    /// An encoded image, as Zalo's `reqqr` returns it (base64 PNG, decoded).
    Png(Vec<u8>),
    /// A module matrix, row-major, `size * size` entries, `true` = dark.
    Modules { size: usize, dark: Vec<bool> },
}

zalo_redact::redacted_debug!(
    enum QrImage {
        Png,
        Modules,
    }
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionState {
    #[default]
    Offline,
    Connecting,
    Online,
    /// The connection was lost; retry number `attempt` starts at `retry_at`
    /// ([`crate::Command::Reconnect`] starts it now).
    Reconnecting {
        attempt: u32,
        retry_at: Timestamp,
    },
}

/// Where a "sync messages from phone" run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPhase {
    /// Working (requesting, receiving, decrypting, saving).
    Running,
    /// Waiting for the user to act on the phone (confirm the request, open Zalo).
    NeedsPhone,
    Done,
    Failed,
}

/// The state of a "sync messages from phone" run, as the UI shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct SyncStatus {
    pub phase: SyncPhase,
    /// One line for the user.
    pub text: String,
}

zalo_redact::redacted_debug!(
    struct SyncStatus {}
);

impl SyncStatus {
    pub fn is_active(&self) -> bool {
        matches!(self.phase, SyncPhase::Running | SyncPhase::NeedsPhone)
    }
}

/// Where a 1-1 call is, as the UI shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallPhase {
    /// Outgoing: asked the server for the call, the callee does not ring yet.
    Dialing,
    /// Outgoing: the callee's device rings.
    Ringing,
    /// Incoming: ringing here, waiting for accept or decline.
    Incoming,
    /// Incoming, accepted: setting up the media.
    Connecting,
    Connected,
    /// Hang-up or decline asked for; waiting for the client to confirm the end.
    Ending,
}

/// The running call (at most one).
#[allow(clippy::struct_excessive_bools)] // independent flags of one call
#[derive(Clone, PartialEq, Eq)]
pub struct Call {
    /// The engine's call id; `None` for an outgoing call the client has not started yet.
    pub call_id: Option<u32>,
    /// The 1-1 conversation with the peer.
    pub conv: ConvId,
    pub peer: UserId,
    pub peer_name: String,
    pub outgoing: bool,
    pub video: bool,
    pub phase: CallPhase,
    /// When it connected, for the duration shown in the call bar.
    pub connected_at: Option<Timestamp>,
    /// Our microphone is muted.
    pub muted: bool,
    /// The peer muted their microphone.
    pub peer_muted: bool,
    /// Video call: our camera is on.
    pub camera_on: bool,
    /// Video call: the peer's camera is on (`onoff_camera`).
    pub peer_camera_on: bool,
    /// We hold the call, or the peer does (1-1 calls).
    pub held: bool,
    pub peer_held: bool,
    /// Connection notices (1-1 calls).
    pub link: crate::call::CallLink,
    /// We share our screen in place of the camera.
    pub sharing: bool,
    /// A group call: the group and its members.
    pub group: Option<crate::call::GroupCall>,
}

zalo_redact::redacted_debug!(struct Call { call_id, conv, peer, outgoing, video, connected_at, muted, peer_muted, camera_on, peer_camera_on, held, peer_held, sharing });

impl Call {
    /// Whole seconds connected at `now` (0 before it connected).
    pub fn elapsed_secs(&self, now: Timestamp) -> u32 {
        self.connected_at.map_or(0, |t| {
            u32::try_from(now.millis().saturating_sub(t.millis()).max(0) / 1000).unwrap_or(u32::MAX)
        })
    }
}

/// How a call ended.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CallOutcome {
    /// It connected; the record has the duration.
    Completed,
    /// Incoming, not answered here (the caller gave up, or another device took it).
    Missed,
    /// Incoming, we declined.
    Declined,
    /// Outgoing, the callee declined.
    PeerDeclined,
    /// Outgoing, nobody answered (or nothing rang).
    NoAnswer,
    /// Outgoing, we hung up before the answer.
    Cancelled,
    /// Outgoing, the callee was in another call.
    Busy,
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum CallOutcome {
        Completed,
        Missed,
        Declined,
        PeerDeclined,
        NoAnswer,
        Cancelled,
        Busy,
        Failed,
    }
);

/// A finished call, as a chat line.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CallRecord {
    pub outgoing: bool,
    pub video: bool,
    pub outcome: CallOutcome,
    /// Seconds connected; 0 if it never connected.
    pub duration_s: u32,
}

zalo_redact::redacted_debug!(struct CallRecord { outgoing, video, duration_s });

/// `m:ss`, or `h:mm:ss` from an hour on.
pub fn format_duration(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Opens the compact form of a call record kept in preview text ([`CallRecord::marker`]).
pub const CALL_MARKER: &str = "[Call] ";

impl CallRecord {
    /// The record as one token run, kept where the chat list keeps its preview text, so the
    /// window can put the line in its own language: `[Call] out|in video|voice <outcome>
    /// <seconds>`, the outcome being `completed`, `missed`, `declined`, `peer_declined`,
    /// `no_answer`, `cancelled`, `busy` or `failed:<why>`. [`Self::from_marker`] reads it back.
    pub fn marker(&self) -> String {
        let outcome = match &self.outcome {
            CallOutcome::Completed => "completed".to_owned(),
            CallOutcome::Missed => "missed".to_owned(),
            CallOutcome::Declined => "declined".to_owned(),
            CallOutcome::PeerDeclined => "peer_declined".to_owned(),
            CallOutcome::NoAnswer => "no_answer".to_owned(),
            CallOutcome::Cancelled => "cancelled".to_owned(),
            CallOutcome::Busy => "busy".to_owned(),
            // One line: the reason may not hold a line break.
            CallOutcome::Failed(why) => format!("failed:{}", why.replace('\n', " ")),
        };
        format!(
            "{CALL_MARKER}{} {} {} {}",
            if self.outgoing { "out" } else { "in" },
            if self.video { "video" } else { "voice" },
            self.duration_s,
            outcome
        )
    }

    /// Reads a [`Self::marker`] back.
    pub fn from_marker(text: &str) -> Option<Self> {
        let rest = text.lines().next()?.strip_prefix(CALL_MARKER)?;
        let mut parts = rest.splitn(4, ' ');
        let outgoing = match parts.next()? {
            "out" => true,
            "in" => false,
            _ => return None,
        };
        let video = match parts.next()? {
            "video" => true,
            "voice" => false,
            _ => return None,
        };
        let duration_s = parts.next()?.parse().ok()?;
        let outcome = match parts.next()? {
            "completed" => CallOutcome::Completed,
            "missed" => CallOutcome::Missed,
            "declined" => CallOutcome::Declined,
            "peer_declined" => CallOutcome::PeerDeclined,
            "no_answer" => CallOutcome::NoAnswer,
            "cancelled" => CallOutcome::Cancelled,
            "busy" => CallOutcome::Busy,
            other => CallOutcome::Failed(other.strip_prefix("failed:")?.to_owned()),
        };
        Some(Self {
            outgoing,
            video,
            outcome,
            duration_s,
        })
    }

    /// One line in English: "Outgoing call · 1:05", "Missed call", ... The window builds its own
    /// (translated) from the record; this is for tools without a language.
    pub fn describe(&self) -> String {
        let what = if self.video { "video call" } else { "call" };
        let dir = if self.outgoing {
            "Outgoing"
        } else {
            "Incoming"
        };
        match &self.outcome {
            CallOutcome::Completed => {
                format!("{dir} {what} · {}", format_duration(self.duration_s))
            }
            CallOutcome::Missed => format!("Missed {what}"),
            CallOutcome::Declined => format!("Declined {what}"),
            CallOutcome::PeerDeclined => format!("{dir} {what} · declined"),
            CallOutcome::NoAnswer => format!("{dir} {what} · no answer"),
            CallOutcome::Cancelled => format!("{dir} {what} · cancelled"),
            CallOutcome::Busy => format!("{dir} {what} · busy"),
            CallOutcome::Failed(why) => format!("{dir} {what} · failed ({why})"),
        }
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn a_vanished_message_says_it_was_deleted() {
        assert_eq!(unsupported_text("chat.vanish"), VANISHED_TEXT);
    }

    #[test]
    fn a_folder_is_titled_without_zip_and_marker() {
        let mut a = Attachment {
            kind: AttachmentKind::File,
            name: "trip[ZaloPC_Folder].zip".into(),
            folder: true,
            ..Attachment::default()
        };
        assert_eq!(a.title(), "trip");
        assert_eq!(
            MessageBody::Attachment(a.clone()).preview_text(),
            "[Folder] trip"
        );
        a.name = "old.zip".into();
        assert_eq!(a.title(), "old");
        a.folder = false;
        assert_eq!(a.title(), "old.zip");
    }
}
