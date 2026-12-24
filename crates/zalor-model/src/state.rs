//! The app state and its reducer.

mod attach;
#[cfg(test)]
mod busy_tests;
mod call_group;
mod catalog;
pub(crate) mod contacts;
mod expired;
mod gif;
mod group_admin;
mod group_invite;
mod jumps;
mod link;
mod list_actions;
mod msg_actions;
mod my_profile;
mod notices;
#[cfg(test)]
mod notices_tests;
mod privacy;
mod reaction_line;
mod recall;
mod report;
mod row_extras;
mod segments;
mod sharing;
mod snapshot;
mod starred;
#[cfg(test)]
mod starred_tests;
mod stickers;
mod todo;
#[cfg(test)]
mod todo_tests;
mod transfer;
mod translate;
mod urgency;
mod vanish;
#[cfg(test)]
mod vanish_tests;
mod voice_text;
pub use msg_actions::{ReceiptRoster, SearchHit, forwardable};
pub use reaction_line::ReactionLine;
pub use snapshot::{CachedMessages, MAX_CACHED_CONVERSATIONS, SNAPSHOT_VERSION, Snapshot};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::compose::{ComposerData, Quote, RichText, StickerInfo};
use crate::domain::{
    Account, Call, CallOutcome, CallPhase, CallRecord, ChatTab, ConnectionState, Conversation,
    ConversationKind, DeliveryStatus, IncomingMessage, ListEntry, Message, MessageBody, Preview,
    Profile, QrImage, Sticker, SyncPhase, SyncStatus, TopMember,
};
use crate::event::{ClientEvent, Command};
use crate::group_create::NewGroup;
use crate::group_tools::GroupTools;
use crate::ids::{ConvId, LocalId, MsgId, Timestamp, UserId};
use crate::reactions::Reactions;
use crate::window::MessageWindow;

pub use attach::{PickedPhoto, PickedVideo};
pub use jumps::JumpTargets;
pub use list_actions::SendState;
#[path = "presence.rs"]
pub(crate) mod presence;
use presence::Presence;

/// Messages requested per history page.
pub const HISTORY_PAGE: u32 = 30;

/// Messages kept in memory per conversation. Beyond this the oldest rows are dropped; the
/// server remains the source for them (see `MessageWindow::trim_oldest`). This keeps a
/// session that pages deep into busy group chats from growing without bound.
pub const MAX_WINDOW_MESSAGES: usize = 500;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Session {
    #[default]
    SignedOut,
    QrLogin(QrLogin),
    SignedIn(Account),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrLogin {
    /// Bumped for every new QR image, so the UI can cache the decoded texture.
    pub generation: u64,
    pub image: Option<QrImage>,
    pub phase: QrPhase,
}

#[derive(Clone, PartialEq, Eq)]
pub enum QrPhase {
    /// Waiting for the client to produce a QR code.
    Requesting,
    Waiting {
        expires_at: Option<Timestamp>,
    },
    Scanned {
        display_name: String,
        avatar_url: Option<String>,
    },
    Expired,
    Failed {
        reason: String,
    },
}

zalo_redact::redacted_debug!(
    enum QrPhase {
        Requesting,
        Waiting,
        Scanned,
        Expired,
        Failed,
    }
);

/// A picture asked for with [`State::request_media`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Media {
    Pending,
    /// The encoded bytes, until the UI takes them ([`State::take_media`]).
    Loaded(Arc<[u8]>),
    Failed,
}

/// Where a video fetched for the in-app player ([`State::request_video`]) is.
#[derive(Clone, PartialEq, Eq)]
pub enum VideoLoad {
    Downloading {
        done: u64,
        total: Option<u64>,
    },
    /// On disk, at this path of a temporary file.
    Ready(String),
    Failed(String),
}

zalo_redact::redacted_debug!(
    enum VideoLoad {
        Downloading,
        Ready,
        Failed,
    }
);

/// The whole app model. Changed by [`State::apply`] for client events and by the intent methods
/// (`send_text`, `open_conversation`, ...) that return the [`Command`]s to dispatch. The desktop
/// app keeps it behind a mutex shared by its model thread (which applies events) and the UI.
#[derive(Clone, Default)]
pub struct State {
    session: Session,
    connection: ConnectionState,
    conversations: HashMap<ConvId, Conversation>,
    order: Vec<ConvId>,
    pub(crate) windows: HashMap<ConvId, MessageWindow>,
    profiles: HashMap<UserId, Profile>,
    active: Option<ConvId>,
    /// Nobody is looking at the window (closed to the tray, minimized or unfocused), so the
    /// open conversation does not count as read. Stored inverted so `Default` means attended.
    away: bool,
    last_error: Option<String>,
    terminated: Option<String>,
    /// The session expired ([`ClientEvent::SessionExpired`]) and the user has not yet asked to log
    /// in again.
    session_expired: bool,
    /// The account whose chats stay in the model (and in the cache) while a QR login replaces an
    /// expired session. Another account signing in clears them.
    kept_account: Option<Account>,
    sync: Option<SyncStatus>,
    call: Option<Call>,
    /// The last call that did not get through ([`State::redial`]).
    pub(crate) redial: Option<crate::call::Redial>,
    /// Group calls rung here and not taken, still joinable.
    ongoing_calls: Vec<crate::call::OngoingGroupCall>,
    /// The call device problem being shown ([`State::call_problem`]).
    pub(crate) call_problem: Option<crate::call::CallProblem>,
    media: HashMap<String, Media>,
    /// URLs of [`Command::OpenFile`] and [`Command::SaveFile`] downloads in flight.
    downloads: HashSet<String>,
    /// Where each finished [`Command::OpenFile`] / [`Command::SaveFile`] download landed.
    downloaded: HashMap<String, String>,
    /// URLs the server no longer has ([`State::is_expired`]).
    expired: HashSet<String>,
    voice_texts: HashMap<String, crate::voice_text::VoiceText>,
    voice_text_rev: u64,
    /// Bytes received so far of the files and pictures downloading ([`crate::transfer`]).
    transfers: HashMap<String, crate::transfer::Transfer>,
    /// URLs whose download the user cancelled, until they start it again.
    cancelled: HashSet<String>,
    /// Videos fetched for the in-app player.
    videos: HashMap<String, VideoLoad>,
    /// A one-off message for the user (a file was saved).
    info: Option<String>,
    pub(crate) pins: HashMap<ConvId, crate::pins::PinBoard>,
    /// Starred messages ([`crate::starred`]); local only, kept in the chat cache.
    stars: crate::starred::StarStore,
    /// The notification center's lists ([`crate::notices`]); local only, kept in the chat cache.
    notices: crate::notices::NoticeStore,
    pub(crate) pending_reactions: Vec<crate::reactions::PendingReaction>,
    qr_generation: u64,
    composer: ComposerData,
    /// Unsent composer text per conversation ([`crate::drafts`]).
    pub(crate) drafts: crate::drafts::Drafts,
    /// [`crate::recent_search`].
    pub(crate) recent_searches: Vec<crate::ids::ConvId>,
    pub(crate) search_words: crate::recent_search::SearchWords,
    /// Quick-message manager bookkeeping ([`crate::quick`]).
    pub(crate) quick: crate::quick::QuickManage,
    /// What a retry of an own send needs that the message does not keep.
    pending_quotes: HashMap<LocalId, Quote>,
    pending_stickers: HashMap<LocalId, (StickerInfo, crate::sticker::StickerSource)>,
    /// The composers' link previews and what a retry of a link message needs.
    link_previews: crate::link_preview::LinkPreviews,
    /// The GIF tab's lists and what a retry of a GIF message needs.
    gifs: crate::gif::Gifs,
    catalogs: crate::catalog::Catalogs,
    next_uid: u64,
    last_local_id: u64,
    /// Photo and file uploads in flight (`crate::attach`).
    uploads: BTreeMap<LocalId, crate::attach::Upload>,
    banks: Vec<crate::attach::Bank>,
    group_tools: GroupTools,
    group_admin: crate::group_admin::GroupAdmin,
    invites: crate::group_invite::Invites,
    contacts: crate::contacts::Contacts,
    privacy: crate::privacy::Privacy,
    pub(crate) security: crate::account_security::Security,
    translator: crate::translate::Translator,
    maintenance: crate::maintenance::Maintenance,
    /// The personal To-do board ([`crate::todo`]).
    todo: crate::todo::TodoState,
    /// Disappearing messages ([`crate::vanish`]).
    vanish: crate::vanish::Vanish,
    /// The conversations with block sharing on ([`crate::sharing`]).
    sharing_blocked: std::collections::HashSet<ConvId>,
    /// Important / urgent marks ([`crate::urgency`]).
    urgency: crate::urgency::Urgencies,
    /// Auto-reply rules ([`crate::auto_reply`]).
    auto_replies: crate::auto_reply::AutoReplies,
    /// What arrived while busy ([`crate::busy`]).
    busy: crate::busy::BusyStats,
    /// The account's own profile fields and online mode ([`crate::my_profile`]).
    my_profile: crate::my_profile::MyProfileState,
    /// The "new messages" divider of the open conversation.
    unread_marks: HashMap<ConvId, msg_actions::UnreadMark>,
    /// Zalo's emoji sheet until the UI takes it ([`Self::take_emoji_sheet`]).
    emoji_sheet: Option<crate::emoji::EmojiSheet>,
    presence: Presence,
    /// Mentions, hidden chats, labels and the in-flight list actions ([`crate::list_actions`]).
    list: crate::list_actions::ListMeta,
    /// End-to-end encrypted 1-1 chats ([`crate::e2ee`]); not cached.
    e2ee: HashMap<ConvId, crate::E2eeStatus>,
    /// The chat whose "turn encryption off?" question is open.
    pub(crate) e2ee_offer: Option<ConvId>,
    /// The phone-and-password login form, when open ([`crate::password_login`]).
    pub(crate) password_form: Option<crate::PasswordForm>,
    /// Which stretches of each group's history the cloud verified ([`crate::segments`]).
    pub(crate) segments: crate::segments::SegmentLog,
    /// The newest time any event carried; the clock of [`State::request_older`] (the model
    /// reads no clock).
    pub(crate) clock: Timestamp,
    /// See [`State::changes`].
    changes: u64,
}

zalo_redact::redacted_debug!(struct State { active, away, voice_text_rev, qr_generation, next_uid, last_local_id, e2ee_offer, clock, changes });

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    // ---- read access -------------------------------------------------------------------------

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn account(&self) -> Option<&Account> {
        match &self.session {
            Session::SignedIn(account) => Some(account),
            _ => None,
        }
    }

    /// Whether `conv` is end-to-end encrypted, and what this computer can do there.
    pub fn e2ee(&self, conv: &ConvId) -> Option<&crate::E2eeStatus> {
        self.e2ee.get(conv)
    }

    pub fn connection(&self) -> ConnectionState {
        self.connection
    }

    /// Conversations in chat-list order: pinned first, then by last activity, newest first.
    pub fn conversations(&self) -> impl ExactSizeIterator<Item = &Conversation> {
        self.order.iter().map(|id| &self.conversations[id])
    }

    pub fn conversation(&self, id: &ConvId) -> Option<&Conversation> {
        self.conversations.get(id)
    }

    /// The chat list of `tab`, in order: pinned first (highest pin first), then by last
    /// activity, newest first. The unpinned stranger conversations of the tab are folded into
    /// one [`ListEntry::Strangers`] line where the newest of them would be.
    pub fn chat_list(&self, tab: ChatTab) -> Vec<ListEntry<'_>> {
        let mut out = Vec::new();
        let mut folded: Option<usize> = None;
        for c in self
            .conversations()
            .filter(|c| self.in_tab(c, tab) && !self.is_hidden(&c.id))
        {
            if !c.stranger || c.is_pinned() {
                out.push(ListEntry::Conversation(c));
                continue;
            }
            match folded {
                None => {
                    folded = Some(out.len());
                    out.push(ListEntry::Strangers {
                        count: 1,
                        unread: c.unread,
                        newest: c,
                    });
                }
                Some(i) => {
                    if let ListEntry::Strangers { count, unread, .. } = &mut out[i] {
                        *count += 1;
                        *unread += c.unread;
                    }
                }
            }
        }
        out
    }

    /// The unpinned stranger conversations of `tab` (behind its [`ListEntry::Strangers`]
    /// line), newest first.
    pub fn strangers(&self, tab: ChatTab) -> impl Iterator<Item = &Conversation> {
        self.conversations().filter(move |c| {
            self.in_tab(c, tab) && c.stranger && !c.is_pinned() && !self.is_hidden(&c.id)
        })
    }

    /// Whether `c` is listed under `tab`. With the tabs switched off, "Focused" is the whole
    /// list and "Other" is empty.
    fn in_tab(&self, c: &Conversation, tab: ChatTab) -> bool {
        if self.privacy.separate_tabs() {
            c.tab == tab
        } else {
            tab == ChatTab::Focused
        }
    }

    /// Conversations of `tab` with something unread (for the tab's dot).
    pub fn unread_in(&self, tab: ChatTab) -> usize {
        self.conversations
            .values()
            .filter(|c| self.in_tab(c, tab) && c.has_unread())
            .count()
    }

    pub fn messages(&self, id: &ConvId) -> Option<&MessageWindow> {
        self.windows.get(id)
    }

    pub fn profile(&self, id: &UserId) -> Option<&Profile> {
        self.profiles.get(id)
    }

    /// The conversation the user has open.
    pub fn active(&self) -> Option<&ConvId> {
        self.active.as_ref()
    }

    /// Whether the user is looking at the window: it exists, is shown and has focus. Only then
    /// does a message arriving in the open conversation count as read. `true` for a new
    /// [`State`]; the UI keeps it current with [`State::set_attended`].
    pub fn is_attended(&self) -> bool {
        !self.away
    }

    /// `conv` is open and the user is looking at it.
    fn reading(&self, conv: &ConvId) -> bool {
        !self.away && self.active.as_ref() == Some(conv)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Why the connection ended for good, until the next connection or login
    /// ([`ClientEvent::Terminated`]).
    pub fn terminated(&self) -> Option<&str> {
        self.terminated.as_deref()
    }

    /// Whether the server ended the session ([`ClientEvent::SessionExpired`]) and the user still
    /// has to log in again ([`Self::log_in_again`]).
    pub fn session_expired(&self) -> bool {
        self.session_expired
    }

    /// The "Log in" button of the expired-session prompt: starts a QR login. The account's chats
    /// stay (and stay cached) until a login brings in another account. `None` when the session
    /// has not expired.
    pub fn log_in_again(&mut self) -> Option<Command> {
        if !self.session_expired {
            return None;
        }
        self.session_expired = false;
        if let Session::SignedIn(account) = &self.session {
            self.kept_account = Some(account.clone());
        }
        self.session = Session::QrLogin(QrLogin {
            generation: self.qr_generation,
            image: None,
            phase: QrPhase::Requesting,
        });
        self.changes += 1;
        Some(Command::LogInAgain)
    }

    /// The last "sync messages from phone" status, until dismissed.
    pub fn sync_status(&self) -> Option<&SyncStatus> {
        self.sync.as_ref()
    }

    /// The running call, if any.
    /// Polls, reminders and notes.
    pub fn group_tools(&self) -> &GroupTools {
        &self.group_tools
    }

    pub fn group_tools_mut(&mut self) -> &mut GroupTools {
        &mut self.group_tools
    }

    pub fn call(&self) -> Option<&Call> {
        self.call.as_ref()
    }

    /// The name to show for `user`.
    pub fn display_name<'a>(&'a self, user: &'a UserId) -> &'a str {
        if let Some(account) = self.account().filter(|a| &a.user_id == user) {
            return &account.display_name;
        }
        self.profiles
            .get(user)
            .map_or(user.as_str(), |p| p.display_name.as_str())
    }

    pub fn total_unread(&self) -> u32 {
        self.conversations.values().map(|c| c.unread).sum()
    }

    /// The conversations with unread messages (or marked unread), sorted by id.
    pub fn unread_conversations(&self) -> std::sync::Arc<[ConvId]> {
        let mut convs: Vec<ConvId> = self
            .conversations
            .values()
            .filter(|c| c.has_unread())
            .map(|c| c.id.clone())
            .collect();
        convs.sort();
        convs.into()
    }

    /// Marks `conv` read without opening it (a notification's "Mark as read"): clears its unread
    /// count and mention marker and returns the read receipt for the newest loaded message.
    pub fn mark_conversation_read(&mut self, conv: &ConvId) -> Vec<Command> {
        let Some(c) = self.conversations.get_mut(conv) else {
            return Vec::new();
        };
        if !c.has_unread() {
            return Vec::new();
        }
        c.unread = 0;
        c.marked_unread = false;
        c.rev += 1;
        self.list.mentions.remove(conv);
        self.busy.remove(conv);
        self.windows
            .get(conv)
            .and_then(MessageWindow::newest_server_id)
            .map(|up_to| Command::MarkRead {
                conv: conv.clone(),
                up_to: up_to.clone(),
            })
            .into_iter()
            .collect()
    }

    // ---- intents (UI -> model -> commands) ---------------------------------------------------

    /// Every known user except the account, in no particular order.
    pub fn profiles(&self) -> impl Iterator<Item = &Profile> {
        let me = self.account().map(|a| &a.user_id);
        self.profiles
            .values()
            .filter(move |p| Some(&p.user_id) != me)
    }

    /// The 1-1 conversation with `peer`, if there is one.
    pub fn direct_conversation(&self, peer: &UserId) -> Option<&ConvId> {
        self.order.iter().find(|id| {
            matches!(&self.conversations[*id].kind, ConversationKind::Direct { peer: p } if p == peer)
        })
    }

    /// Where the picture at `url` is: `None` if nobody asked for it (or its bytes were taken).
    pub fn media(&self, url: &str) -> Option<&Media> {
        self.media.get(url)
    }

    /// Asks for the picture at `url` unless it was asked for already. Returns the command that
    /// fetches it. `None` when signed out, the URL is empty or it is pending, loaded or failed.
    pub fn request_media(&mut self, url: &str) -> Option<Command> {
        if url.is_empty() || self.account().is_none() || self.media.contains_key(url) {
            return None;
        }
        self.media.insert(url.to_owned(), Media::Pending);
        Some(Command::FetchMedia {
            url: url.to_owned(),
        })
    }

    /// Takes the loaded bytes of `url` out of the model (the UI keeps the decoded picture). A
    /// later [`Self::request_media`] fetches it again.
    pub fn take_media(&mut self, url: &str) -> Option<Arc<[u8]>> {
        match self.media.get(url) {
            Some(Media::Loaded(_)) => match self.media.remove(url) {
                Some(Media::Loaded(bytes)) => Some(bytes),
                _ => None,
            },
            _ => None,
        }
    }

    /// Asks the client to create `group`, or says why it cannot be created.
    pub fn create_group(&mut self, group: NewGroup) -> Result<Command, &'static str> {
        match group.problem() {
            Some(problem) => Err(problem),
            None => Ok(Command::CreateGroup(group)),
        }
    }

    /// Takes the emoji sheet the client delivered, once (the UI keeps it as a texture).
    pub fn take_emoji_sheet(&mut self) -> Option<crate::emoji::EmojiSheet> {
        self.emoji_sheet.take()
    }

    /// Starts (or restarts, after expiry) QR login.
    pub fn start_qr_login(&mut self) -> Command {
        self.session = Session::QrLogin(QrLogin {
            generation: self.qr_generation,
            image: None,
            phase: QrPhase::Requesting,
        });
        Command::StartQrLogin
    }

    pub fn dismiss_error(&mut self) {
        self.last_error = None;
    }

    /// A one-off message for the user ("Saved to ..."), until dismissed.
    pub fn info(&self) -> Option<&str> {
        self.info.as_deref()
    }

    pub fn dismiss_info(&mut self) {
        self.info = None;
    }

    /// Whether a download of `url` ([`Self::open_file`], [`Self::save_file`]) is running.
    pub fn is_downloading(&self, url: &str) -> bool {
        self.downloads.contains(url)
    }

    /// Where the download of `url` finished, if one did this session.
    pub fn downloaded_path(&self, url: &str) -> Option<&str> {
        self.downloaded.get(url).map(String::as_str)
    }

    /// Shows `text` in the info banner.
    pub fn set_info(&mut self, text: String) {
        self.info = Some(text);
    }

    /// Opens the file at `url` with the system's default app (after downloading it). `None`
    /// when signed out, the URL is empty or a download of it is running.
    pub fn open_file(&mut self, url: &str, name: &str) -> Option<Command> {
        self.start_download(url).then(|| Command::OpenFile {
            url: url.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Saves the file at `url` into the downloads folder. `None` as for [`Self::open_file`].
    pub fn save_file(&mut self, url: &str, name: &str) -> Option<Command> {
        self.start_download(url).then(|| Command::SaveFile {
            url: url.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Where the video at `url` is for the in-app player, if it was asked for.
    pub fn video(&self, url: &str) -> Option<&VideoLoad> {
        self.videos.get(url)
    }

    /// Asks for the video at `url` (to a temporary file). `None` when signed out, the URL is
    /// empty or it is downloading or ready already; a failed one is asked for again.
    pub fn request_video(&mut self, url: &str) -> Option<Command> {
        if url.is_empty()
            || self.account().is_none()
            || matches!(
                self.videos.get(url),
                Some(VideoLoad::Downloading { .. } | VideoLoad::Ready(_))
            )
        {
            return None;
        }
        self.videos.insert(
            url.to_owned(),
            VideoLoad::Downloading {
                done: 0,
                total: None,
            },
        );
        Some(Command::FetchVideo {
            url: url.to_owned(),
        })
    }

    /// Forgets the video at `url` and returns the path of its temporary file, if it was ready:
    /// the UI deletes the file when the player closes.
    pub fn forget_video(&mut self, url: &str) -> Option<String> {
        match self.videos.remove(url) {
            Some(VideoLoad::Ready(path)) => Some(path),
            _ => None,
        }
    }

    /// [`ClientEvent::VideoProgress`], [`ClientEvent::VideoReady`] and
    /// [`ClientEvent::VideoFailed`]. Answers for videos nobody waits for (any more) are dropped.
    fn apply_video(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::VideoProgress { url, done, total } => {
                if let Some(slot @ VideoLoad::Downloading { .. }) = self.videos.get_mut(&url) {
                    *slot = VideoLoad::Downloading { done, total };
                }
            }
            ClientEvent::VideoReady { url, path } => {
                if let Some(slot) = self.videos.get_mut(&url) {
                    *slot = VideoLoad::Ready(path);
                }
            }
            ClientEvent::VideoFailed { url, reason } => {
                self.note_gone(&url, &reason);
                if let Some(slot) = self.videos.get_mut(&url) {
                    *slot = VideoLoad::Failed(reason);
                }
            }
            _ => {}
        }
    }

    fn start_download(&mut self, url: &str) -> bool {
        let start =
            !url.is_empty() && self.account().is_some() && self.downloads.insert(url.to_owned());
        if start {
            self.cancelled.remove(url);
        }
        start
    }

    /// [`ClientEvent::FileDownloaded`] and [`ClientEvent::FileFailed`].
    fn apply_download(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::FileDownloaded { url, path, opened } => {
                self.downloads.remove(&url);
                self.transfers.remove(&url);
                self.downloaded.insert(url, path.clone());
                if !opened {
                    self.info = Some(format!("Saved to {path}"));
                }
            }
            ClientEvent::FilesOnDevice { files } => self.downloaded.extend(files),
            ClientEvent::FileFailed { url, reason } => {
                self.note_gone(&url, &reason);
                self.downloads.remove(&url);
                self.transfers.remove(&url);
                self.last_error = Some(format!("Download failed: {reason}"));
            }
            _ => {}
        }
    }

    /// The sender recalled `msg`.
    /// Rewrites a system line (its `rev` moves, so the log lays it out again).
    fn notice_updated(&mut self, conv: &ConvId, msg: &MsgId, text: String) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_server(msg) else {
            return;
        };
        let updated = window
            .update(uid, |m| {
                if matches!(m.body, MessageBody::Notice(_)) {
                    m.body = MessageBody::Notice(text);
                }
            })
            .cloned();
        if let Some(m) = updated
            && let Some(c) = self.conversations.get_mut(conv)
            && c.last_message.as_ref().is_some_and(|p| p.ts == m.ts)
        {
            c.last_message = Some(Preview {
                sender: m.sender.clone(),
                text: m.body.preview_text(),
                ts: m.ts,
            });
            c.rev += 1;
        }
    }

    fn message_recalled(&mut self, conv: &ConvId, msg: &MsgId) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_server(msg) else {
            return;
        };
        let updated = window
            .update(uid, |m| {
                m.body = MessageBody::Recalled;
                m.reactions = Reactions::default();
            })
            .cloned();
        if let Some(m) = updated
            && let Some(c) = self.conversations.get_mut(conv)
            && c.last_message.as_ref().is_some_and(|p| p.ts == m.ts)
        {
            c.last_message = Some(Preview {
                sender: m.sender.clone(),
                text: m.body.preview_text(),
                ts: m.ts,
            });
            c.rev += 1;
        }
    }

    /// Starts a "sync messages from phone" run. `None` when signed out or one is running.
    pub fn start_sync(&mut self) -> Option<Command> {
        self.account()?;
        if self.sync.as_ref().is_some_and(SyncStatus::is_active) {
            return None;
        }
        self.sync = Some(SyncStatus {
            phase: SyncPhase::Running,
            text: "Starting the sync…".to_owned(),
        });
        Some(Command::SyncFromPhone)
    }

    /// Stops a running sync. `None` when none runs.
    pub fn cancel_sync(&mut self) -> Option<Command> {
        self.sync
            .as_ref()
            .is_some_and(SyncStatus::is_active)
            .then_some(Command::CancelSync)
    }

    /// Hides a finished sync's status.
    pub fn dismiss_sync(&mut self) {
        if !self.sync.as_ref().is_some_and(SyncStatus::is_active) {
            self.sync = None;
        }
    }

    /// Opens `conv`: clears its unread count and asks for history and a read receipt as needed.
    pub fn open_conversation(&mut self, conv: &ConvId) -> Vec<Command> {
        let mut commands = Vec::new();
        let Some(c) = self.conversations.get_mut(conv) else {
            return commands;
        };
        self.active = Some(conv.clone());
        if self.notices.read_conv(conv) {
            self.changes += 1;
        }
        self.list.mentions.remove(conv);
        let unread_now = c.unread;
        let had_unread = unread_now > 0;
        if c.has_unread() {
            c.unread = 0;
            c.marked_unread = false;
            c.rev += 1;
        }
        if had_unread {
            self.note_unread_on_open(conv, unread_now);
        } else if self.unread_marks.keys().any(|k| k != conv) {
            self.unread_marks.clear();
        }
        let window = self.windows.entry(conv.clone()).or_default();
        if !window.requested {
            window.requested = true;
            window.loading_older = true;
            commands.push(Command::LoadHistory {
                conv: conv.clone(),
                before: None,
                limit: HISTORY_PAGE,
            });
        } else if had_unread && let Some(up_to) = window.newest_server_id() {
            commands.push(Command::MarkRead {
                conv: conv.clone(),
                up_to: up_to.clone(),
            });
        }
        commands.extend(self.request_pins(conv));
        commands
    }

    pub fn close_conversation(&mut self) {
        self.active = None;
        self.unread_marks.clear();
    }

    /// The window became attended (shown and focused) or stopped being so. Coming back clears the
    /// open conversation's unread count and returns the read receipt for it, if one is due.
    pub fn set_attended(&mut self, attended: bool) -> Vec<Command> {
        let was = !self.away;
        self.away = !attended;
        if was || !attended {
            return Vec::new();
        }
        let Some(conv) = self.active.clone() else {
            return Vec::new();
        };
        let Some(c) = self.conversations.get_mut(&conv) else {
            return Vec::new();
        };
        if c.unread == 0 {
            return Vec::new();
        }
        c.unread = 0;
        c.rev += 1;
        self.list.mentions.remove(&conv);
        self.windows
            .get(&conv)
            .and_then(MessageWindow::newest_server_id)
            .map(|up_to| Command::MarkRead {
                conv: conv.clone(),
                up_to: up_to.clone(),
            })
            .into_iter()
            .collect()
    }

    /// Asks for the page before the oldest loaded message, unless one is in flight, there is none,
    /// or no loaded message has a server id to page from. Uses the newest event time as "now"
    /// (see [`Self::request_older_at`]).
    pub fn request_older(&mut self, conv: &ConvId) -> Option<Command> {
        let now = self.clock;
        self.request_older_at(conv, now)
    }

    /// [`Self::request_older`] with the current time, which the cloud segment log's five-minute
    /// polling rule needs ([`crate::segments::SegmentLog::check_scroll_top`]). The log can end
    /// the request without a call: nothing older exists on the server (the window stops
    /// offering older pages), or the cursor is a message learned from polling a moment ago
    /// (nothing is requested now; scrolling up asks again).
    pub fn request_older_at(&mut self, conv: &ConvId, now: Timestamp) -> Option<Command> {
        let window = self.windows.get(conv)?;
        if !window.has_older || window.loading_older {
            return None;
        }
        // Without a server message there is no cursor; `before: None` would load the newest page
        // again rather than an older one.
        let before = window.oldest_server_id().cloned()?;
        if let Some(id) = crate::segments::numeric_id(&before) {
            let verdict = self.segments.check_scroll_top(conv, id, now);
            if verdict.nothing_older {
                self.windows.get_mut(conv)?.has_older = false;
                return None;
            }
            if verdict.prevent_cloud {
                return None;
            }
        }
        self.windows.get_mut(conv)?.loading_older = true;
        Some(Command::LoadHistory {
            conv: conv.clone(),
            before: Some(before),
            limit: HISTORY_PAGE,
        })
    }

    /// Inserts `text` as a pending outgoing message and returns the command that sends it.
    /// Returns `None` when signed out, the conversation is unknown or the text is blank.
    pub fn send_text(&mut self, conv: &ConvId, text: &str, now: Timestamp) -> Option<Command> {
        if text.trim().is_empty() {
            return None;
        }
        let local_id = self.insert_pending(conv, MessageBody::Text(text.to_owned()), now)?;
        Some(Command::SendText {
            conv: conv.clone(),
            local_id,
            text: text.to_owned(),
        })
    }

    /// Like [`Self::send_text`] for text with styles or mentions and/or a reply quote. Plain text
    /// without a quote becomes [`Command::SendText`].
    pub fn send_rich(
        &mut self,
        conv: &ConvId,
        text: RichText,
        quote: Option<Quote>,
        now: Timestamp,
    ) -> Option<Command> {
        if text.is_plain() && quote.is_none() {
            return self.send_text(conv, &text.text, now);
        }
        if text.text.trim().is_empty() {
            return None;
        }
        let text = text.sanitized();
        // The pending row shows the reply's quote as the server's echo will.
        let shown = RichText {
            quote: quote.as_ref().map(|q| crate::content::ReplyQuote {
                sender: Some(q.owner.clone()),
                msg: Some(q.msg.clone()),
                text: q.preview.clone(),
                thumb_url: None,
            }),
            ..text.clone()
        };
        let body = if shown.is_plain() && shown.quote.is_none() {
            MessageBody::Text(shown.text)
        } else {
            MessageBody::RichText(shown)
        };
        let local_id = self.insert_pending(conv, body, now)?;
        if let Some(quote) = &quote {
            self.pending_quotes.insert(local_id, quote.clone());
        }
        Some(Command::SendRich {
            conv: conv.clone(),
            local_id,
            text,
            quote,
        })
    }

    /// Sends a catalogue sticker (shown right away as a pending sticker message).
    pub fn send_sticker(
        &mut self,
        conv: &ConvId,
        sticker: StickerInfo,
        source: crate::sticker::StickerSource,
        now: Timestamp,
    ) -> Option<Command> {
        let body = MessageBody::Sticker(Sticker {
            id: sticker.id,
            category: sticker.cate_id,
            url: sticker.url.clone(),
        });
        let local_id = self.insert_pending(conv, body, now)?;
        self.composer.used(&sticker);
        self.pending_stickers
            .insert(local_id, (sticker.clone(), source.clone()));
        Some(Command::SendSticker {
            conv: conv.clone(),
            local_id,
            sticker,
            source,
        })
    }

    /// Inserts `body` as a pending outgoing message of `conv`. `None` when signed out or the
    /// conversation is unknown.
    fn insert_pending(
        &mut self,
        conv: &ConvId,
        body: MessageBody,
        now: Timestamp,
    ) -> Option<LocalId> {
        if !self.conversations.contains_key(conv) {
            return None;
        }
        let me = self.account()?.user_id.clone();
        let local_id = self.next_local_id(now);
        let uid = self.next_uid();
        let message = Message {
            uid,
            local_id: Some(local_id),
            server_id: None,
            sender: me,
            outgoing: true,
            ts: now,
            body,
            status: DeliveryStatus::Pending,
            reactions: Reactions::default(),
            rev: 0,
        };
        self.touch_preview(conv, &message);
        self.windows
            .entry(conv.clone())
            .or_default()
            .insert(message);
        self.stamp_ttl(conv, uid);
        self.prune_window(conv);
        Some(local_id)
    }

    /// The composer's data: group members, stickers, quick messages.
    pub fn composer(&self) -> &ComposerData {
        &self.composer
    }

    /// Asks for the members of group `conv` once (for `@` suggestions).
    pub fn request_group_members(&mut self, conv: &ConvId) -> Option<Command> {
        self.account()?;
        if !self
            .conversations
            .get(conv)
            .is_some_and(Conversation::is_group)
        {
            return None;
        }
        self.composer.request_members(conv)
    }

    /// Asks for the sticker packs once.
    pub fn request_sticker_packs(&mut self) -> Option<Command> {
        self.account()?;
        self.composer.request_packs()
    }

    /// Asks for the stickers of `pack` once.
    pub fn request_sticker_pack(&mut self, pack: u64) -> Option<Command> {
        self.account()?;
        self.composer.request_pack(pack)
    }

    /// Searches stickers for `keyword` (a blank keyword clears the search).
    pub fn search_stickers(&mut self, keyword: &str) -> Option<Command> {
        self.account()?;
        self.composer.search_stickers(keyword)
    }

    /// Asks for the detail of a sticker that a message shows (once per sticker).
    pub fn request_sticker(&mut self, cate_id: u64, id: u64) -> Option<Command> {
        self.account()?;
        self.composer.request_sticker(cate_id, id)
    }

    /// Asks for the name and size of a pack that a message's sticker belongs to.
    pub fn request_sticker_pack_info(&mut self, id: u64) -> Option<Command> {
        self.account()?;
        self.composer.request_pack_info(id)
    }

    /// What the text typed in the input needs for sticker suggestions (see
    /// [`ComposerData::suggestion_keyword`] for the result).
    pub fn suggest_stickers_for(&mut self, text: &str) -> Vec<Command> {
        if self.account().is_none() {
            return Vec::new();
        }
        self.composer.suggest_for(text)
    }

    /// Asks for the quick messages once.
    pub fn request_quick_messages(&mut self) -> Option<Command> {
        self.account()?;
        self.composer.request_quick_messages()
    }

    /// The composer events of [`Self::apply`].
    fn apply_composer(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::GroupMembersLoaded {
                conv,
                members,
                profiles,
            } => {
                for p in profiles {
                    self.put_profile(p, false);
                }
                self.composer.members_loaded(conv, members);
            }
            ClientEvent::StickerPacksLoaded(packs) => self.composer.packs_loaded(packs),
            ClientEvent::StickersLoaded { pack, stickers } => {
                self.composer.stickers_loaded(pack, stickers);
            }
            ClientEvent::StickerSearchLoaded { keyword, stickers } => {
                self.composer.search_loaded(&keyword, stickers);
            }
            ClientEvent::StickerLoaded(sticker) => self.composer.sticker_loaded(sticker),
            ClientEvent::StickerPackLoaded(pack) => self.composer.pack_info_loaded(pack),
            ClientEvent::SuggestKeywordsLoaded {
                keywords,
                max_words,
            } => self.composer.suggest_keywords_loaded(keywords, max_words),
            ClientEvent::StickerSuggestionsLoaded { keyword, stickers } => {
                self.composer.suggestions_loaded(keyword, stickers);
            }
            ClientEvent::RecentStickersLoaded(list) => self.composer.recent_loaded(list),
            ClientEvent::FavoriteStickersLoaded(list) => self.composer.favorites_loaded(list),
            ClientEvent::StickerStoreLoaded(packs) => self.composer.store_loaded(packs),
            ClientEvent::QuickMessagesLoaded(list) => self.composer.quick_loaded(list),
            ClientEvent::QuickMessageChanged { op, error } => self.quick_changed(op, error),
            ClientEvent::DraftsLoaded(list) => self.drafts_read(list),
            ClientEvent::RecentSearchesLoaded(list) => self.recent_searches_read(list),
            ClientEvent::SearchWordsLoaded(words) => self.search_words_read(words),
            ClientEvent::ComposerLoadFailed { what, reason } => {
                if what == crate::compose::ComposerLoad::PackEdit {
                    self.set_error(format!("Could not change the sticker packs: {reason}"));
                }
                self.composer.load_failed(&what);
            }
            _ => {}
        }
    }

    /// Re-sends a failed text or sticker message with the same local id.
    pub fn retry_send(&mut self, conv: &ConvId, local_id: LocalId) -> Option<Command> {
        let window = self.windows.get_mut(conv)?;
        let uid = window.uid_for_local(local_id)?;
        let message = window.by_uid(uid)?;
        if !matches!(message.status, DeliveryStatus::Failed { .. }) {
            return None;
        }
        let quote = self.pending_quotes.get(&local_id).cloned();
        let command = match &message.body {
            MessageBody::Text(text) if quote.is_none() => Command::SendText {
                conv: conv.clone(),
                local_id,
                text: text.clone(),
            },
            MessageBody::Text(text) => Command::SendRich {
                conv: conv.clone(),
                local_id,
                text: RichText::plain(text.clone()),
                quote,
            },
            // The shown quote is for display; the send takes the kept wire quote.
            MessageBody::RichText(text) => Command::SendRich {
                conv: conv.clone(),
                local_id,
                text: RichText {
                    quote: None,
                    ..text.clone()
                },
                quote,
            },
            MessageBody::Link(_) => {
                let (text, link) = self.link_previews.sent(local_id)?.clone();
                Command::Link(crate::link_preview::LinkCommand::Send {
                    conv: conv.clone(),
                    local_id,
                    text: Box::new(text),
                    link: Box::new(link),
                })
            }
            MessageBody::Sticker(_) => Command::SendSticker {
                conv: conv.clone(),
                local_id,
                sticker: self.pending_stickers.get(&local_id)?.0.clone(),
                source: self.pending_stickers.get(&local_id)?.1.clone(),
            },
            MessageBody::Attachment(a)
                if matches!(a.kind, crate::domain::AttachmentKind::Gif { .. }) =>
            {
                Command::Gif(crate::gif::GifCommand::Send {
                    conv: conv.clone(),
                    local_id,
                    gif: self.gifs.sent(local_id)?.clone(),
                })
            }
            _ => return None,
        };
        window.update(uid, |m| m.status = DeliveryStatus::Pending);
        Some(self.retry_marked(conv, command))
    }

    /// Calls the peer of the 1-1 conversation `conv`. `None` when signed out, `conv` is not a
    /// 1-1 chat, or a call is already running.
    pub fn start_call(&mut self, conv: &ConvId) -> Option<Command> {
        self.begin_call(conv, false)
    }

    /// A video call to the peer of the 1-1 conversation `conv`, camera on. `None` as for
    /// [`Self::start_call`].
    pub fn start_video_call(&mut self, conv: &ConvId) -> Option<Command> {
        self.begin_call(conv, true)
    }

    fn begin_call(&mut self, conv: &ConvId, video: bool) -> Option<Command> {
        self.account()?;
        if self.call.is_some() {
            return None;
        }
        let c = self.conversations.get(conv)?;
        let ConversationKind::Direct { peer } = &c.kind else {
            return self.start_group_call(conv, video);
        };
        let peer = peer.clone();
        let peer_name = c.name.clone();
        self.call = Some(Call {
            call_id: None,
            conv: conv.clone(),
            peer: peer.clone(),
            peer_name,
            outgoing: true,
            video,
            phase: CallPhase::Dialing,
            connected_at: None,
            muted: false,
            peer_muted: false,
            camera_on: video,
            peer_camera_on: video,
            held: false,
            peer_held: false,
            link: crate::call::CallLink::default(),
            sharing: false,
            group: None,
        });
        Some(Command::StartCall {
            conv: conv.clone(),
            peer,
            video,
        })
    }

    /// Picks up the ringing incoming call.
    pub fn answer_call(&mut self) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase == CallPhase::Incoming)?;
        call.phase = CallPhase::Connecting;
        Some(Command::AnswerCall)
    }

    /// Declines the ringing incoming call. The call stays (as ending) until the client reports
    /// its end.
    pub fn decline_call(&mut self) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase == CallPhase::Incoming)?;
        call.phase = CallPhase::Ending;
        Some(Command::DeclineCall)
    }

    /// Hangs up (or cancels, or declines) the running call.
    pub fn hang_up(&mut self) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase != CallPhase::Ending)?;
        let incoming = call.phase == CallPhase::Incoming;
        call.phase = CallPhase::Ending;
        Some(if incoming {
            Command::DeclineCall
        } else {
            Command::HangUpCall
        })
    }

    /// Mutes or unmutes our microphone in the running call.
    pub fn set_call_muted(&mut self, muted: bool) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.phase != CallPhase::Ending)?;
        call.muted = muted;
        Some(Command::SetCallMuted { muted })
    }

    /// Turns our camera on or off in the running video call (also before answering it).
    pub fn set_call_camera(&mut self, on: bool) -> Option<Command> {
        let call = self
            .call
            .as_mut()
            .filter(|c| c.video && c.phase != CallPhase::Ending)?;
        call.camera_on = on;
        Some(Command::SetCallCamera { on })
    }

    // ---- reducer (client -> model) -----------------------------------------------------------

    /// Applies one client event. Returns follow-up commands the UI should dispatch (for example
    /// loading conversations after login, or a read receipt for a message arriving in the open
    /// conversation).
    #[allow(clippy::too_many_lines)] // one arm per event kind
    pub fn apply(&mut self, event: ClientEvent) -> Vec<Command> {
        let mut follow_ups = Vec::new();
        self.end_upload(&event);
        self.changes += u64::from(Self::is_cached(&event));
        match event {
            ClientEvent::QrReady { image, expires_at } => {
                self.qr_generation += 1;
                self.session = Session::QrLogin(QrLogin {
                    generation: self.qr_generation,
                    image: Some(image),
                    phase: QrPhase::Waiting { expires_at },
                });
            }
            ClientEvent::QrScanned {
                display_name,
                avatar_url,
            } => self.set_qr_phase(QrPhase::Scanned {
                display_name,
                avatar_url,
            }),
            ClientEvent::QrExpired => self.set_qr_phase(QrPhase::Expired),
            ClientEvent::LoginFailed { reason } => {
                if let Session::QrLogin(qr) = &mut self.session {
                    qr.phase = QrPhase::Failed { reason };
                } else {
                    self.last_error = Some(reason);
                }
            }
            ClientEvent::Restored(snapshot) => self.restore(*snapshot),
            ClientEvent::LoggedIn(account) => {
                self.password_form = None;
                if self
                    .account()
                    .or(self.kept_account.as_ref())
                    .is_some_and(|a| a.user_id != account.user_id)
                {
                    self.clear_account_data();
                }
                self.kept_account = None;
                self.session_expired = false;
                self.session = Session::SignedIn(account);
                self.terminated = None;
                follow_ups.push(Command::LoadConversations);
            }
            ClientEvent::LoggedOut { reason } => {
                self.clear_account_data();
                self.sync = None;
                self.call = None;
                self.call_problem = None;
                self.redial = None;
                self.session = Session::SignedOut;
                self.password_form = None;
                self.connection = ConnectionState::Offline;
                self.terminated = None;
                self.session_expired = false;
                self.kept_account = None;
                self.last_error = reason;
            }
            ClientEvent::SessionExpired => {
                self.connection = ConnectionState::Offline;
                self.terminated = None;
                self.last_error = None;
                self.sync = None;
                self.call = None;
                self.session_expired = true;
            }
            ClientEvent::Connection(state) => {
                if state != ConnectionState::Offline {
                    self.terminated = None;
                }
                self.connection = state;
            }
            ClientEvent::ProfilesLoaded(profiles) => {
                for p in profiles {
                    self.put_profile(p, true);
                }
            }
            ClientEvent::ConversationsLoaded(list) => {
                self.verify_restored_windows(&list);
                self.merge_conversations(list);
            }
            ClientEvent::GroupTopMembers(groups) => self.set_top_members(groups),
            ClientEvent::MessageDeleted { conv, msg } => {
                self.drop_star(&conv, &msg);
                self.message_deleted(&conv, &msg);
            }
            ClientEvent::Forwarded { sent, failed } => self.forwarded(&sent, &failed),
            ClientEvent::DeleteFailed { reason, .. } => self.set_error(reason),
            ClientEvent::RecallFailed { code, reason, .. } => self.recall_failed(code, &reason),
            ClientEvent::MembersAdded {
                conv,
                added,
                refused,
            } => self.members_added(&conv, &added, &refused),
            ClientEvent::Invite(event) => self.apply_invite(event),
            ClientEvent::ConversationsDiscovered(list) => self.discover_conversations(list),
            ClientEvent::SyncProgress(status) => self.sync = Some(status),
            ClientEvent::HistoryLoaded {
                conv,
                messages,
                has_older,
            } => self.history_loaded(&conv, messages, has_older),
            ClientEvent::CloudPageLoaded {
                conv,
                before,
                ids,
                has_more,
                at,
            } => self.cloud_page_loaded(&conv, before.as_ref(), &ids, has_more, at),
            ClientEvent::CloudSegmentsReset(convs) => {
                for conv in &convs {
                    self.segments.reset_old(conv);
                }
            }
            ClientEvent::MessageReceived { conv, message } => {
                follow_ups = self.message_received(conv, message);
            }
            ClientEvent::SendAcked {
                conv,
                local_id,
                server_id,
                ts,
            } => self.reconcile(&conv, local_id, server_id, ts),
            ClientEvent::SendFailed {
                conv,
                local_id,
                reason,
            } => self.send_failed(&conv, local_id, reason),
            event @ (ClientEvent::ReactionChanged { .. }
            | ClientEvent::ReactionFailed { .. }
            | ClientEvent::PinsLoaded { .. }
            | ClientEvent::PinAdded { .. }
            | ClientEvent::PinRemoved { .. }
            | ClientEvent::PinFailed { .. }) => self.apply_social(event),
            ClientEvent::Receipt { conv, msg, seen } => self.receipt(&conv, &msg, seen),
            ClientEvent::Typing {
                conv,
                user,
                activity,
                client_id,
                at,
                on_pc,
            } => self.typing_started(&conv, user, activity, client_id, at, on_pc),
            ClientEvent::TypingStopped {
                conv,
                user,
                client_id,
            } => self.typing_stopped(&conv, &user, client_id.as_deref()),
            ClientEvent::SeenBy { conv, msg, users } => self.seen_recorded(&conv, &msg, &users),
            ClientEvent::LastOnline { users } => self.last_online_loaded(&users),
            ClientEvent::UnreadCleared { conv } => self.unread_cleared(&conv),
            ClientEvent::HistoryUnavailable { conv, reason } => {
                self.history_unavailable(conv, reason);
            }
            ClientEvent::Terminated { reason } => self.set_terminated(reason),
            ClientEvent::Error { message } => self.set_error(message),
            event @ (ClientEvent::MediaLoaded { .. }
            | ClientEvent::MediaFailed { .. }
            | ClientEvent::FileDownloaded { .. }
            | ClientEvent::FilesOnDevice { .. }
            | ClientEvent::FileFailed { .. }) => self.apply_media(event),
            event @ (ClientEvent::FileProgress { .. }
            | ClientEvent::MediaProgress { .. }
            | ClientEvent::FileCancelled { .. }) => self.apply_transfer(event),
            ClientEvent::VoiceText { url, state } => self.set_voice_text(url, state),
            event @ (ClientEvent::VideoProgress { .. }
            | ClientEvent::VideoReady { .. }
            | ClientEvent::VideoFailed { .. }) => self.apply_video(event),
            ClientEvent::MessageRecalled { conv, msg } => {
                self.drop_star(&conv, &msg);
                self.message_recalled(&conv, &msg);
            }
            ClientEvent::NoticeUpdated { conv, msg, text } => {
                self.notice_updated(&conv, &msg, text);
            }
            event @ (ClientEvent::CallStarted { .. }
            | ClientEvent::CallIncoming { .. }
            | ClientEvent::CallPhase { .. }
            | ClientEvent::CallPeerMuted { .. }
            | ClientEvent::CallPeerCamera { .. }
            | ClientEvent::CallEnded { .. }) => self.apply_call(event),
            ClientEvent::CallUpdate(update) => self.apply_call_update(update),
            event @ (ClientEvent::GroupMembersLoaded { .. }
            | ClientEvent::StickerPacksLoaded(_)
            | ClientEvent::StickersLoaded { .. }
            | ClientEvent::StickerSearchLoaded { .. }
            | ClientEvent::StickerLoaded(_)
            | ClientEvent::StickerPackLoaded(_)
            | ClientEvent::SuggestKeywordsLoaded { .. }
            | ClientEvent::StickerSuggestionsLoaded { .. }
            | ClientEvent::RecentStickersLoaded(_)
            | ClientEvent::FavoriteStickersLoaded(_)
            | ClientEvent::StickerStoreLoaded(_)
            | ClientEvent::QuickMessagesLoaded(_)
            | ClientEvent::QuickMessageChanged { .. }
            | ClientEvent::DraftsLoaded(_)
            | ClientEvent::RecentSearchesLoaded(_)
            | ClientEvent::SearchWordsLoaded(_)
            | ClientEvent::ComposerLoadFailed { .. }) => self.apply_composer(event),
            ClientEvent::Attach(event) => self.apply_attach(event),
            ClientEvent::Link(event) => self.apply_link(event),
            ClientEvent::Gif(event) => self.gifs.apply(event),
            ClientEvent::Catalog(event) => self.catalogs.apply(event),
            ClientEvent::GroupTools(event) => self.group_tools.apply(event),
            ClientEvent::GroupAdmin(event) => self.apply_group_admin(event),
            ClientEvent::Contacts(event) => self.apply_contacts(event),
            ClientEvent::Privacy(event) => self.privacy.apply(event),
            ClientEvent::Security(event) => self.apply_security(event),
            ClientEvent::Translate(event) => self.translator.apply(event),
            ClientEvent::Maintenance(m) => self.maintenance = m,
            ClientEvent::Todo(event) => self.apply_todo(event),
            ClientEvent::AutoReply(event) => self.auto_replies.apply(event),
            ClientEvent::Vanish(event) => self.apply_vanish(event),
            ClientEvent::Sharing(event) => self.apply_sharing(event),
            ClientEvent::UrgencyConfig(config) => self.urgency.config = config,
            ClientEvent::MyProfile(event) => self.apply_my_profile(event),
            ClientEvent::E2eeDowngradeOffer { conv } => self.e2ee_offer = Some(conv),
            ClientEvent::Password(event) => self.apply_password(event),
            ClientEvent::E2eeStatus { conv, status } => match status {
                Some(status) => {
                    self.e2ee.insert(conv, status);
                }
                None => {
                    self.e2ee.remove(&conv);
                }
            },
            ClientEvent::EmojiSheetLoaded(sheet) => self.emoji_sheet = Some(sheet),
            ClientEvent::List(event) => self.apply_list(event),
            ClientEvent::GroupCreated { conversation, open } => {
                let id = conversation.id.clone();
                self.merge_conversations(vec![conversation]);
                if open {
                    follow_ups.extend(self.open_conversation(&id));
                }
            }
        }
        follow_ups
    }

    /// The connection ended for good (`ClientEvent::Terminated`).
    fn set_terminated(&mut self, reason: String) {
        self.connection = ConnectionState::Offline;
        self.terminated = Some(reason.clone());
        self.last_error = Some(reason);
    }

    /// The media events of [`Self::apply`]. Answers nobody asked for (any more) are dropped.
    fn apply_media(&mut self, event: ClientEvent) {
        let (url, media) = match event {
            ClientEvent::MediaLoaded { url, bytes } => (url, Media::Loaded(bytes.into())),
            ClientEvent::MediaFailed { url, reason } => {
                self.note_gone(&url, &reason);
                (url, Media::Failed)
            }
            event => return self.apply_download(event),
        };
        self.transfers.remove(&url);
        if let Some(slot) = self.media.get_mut(&url) {
            *slot = media;
        }
    }

    /// The call events of [`Self::apply`].
    fn apply_call(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::CallStarted {
                call_id,
                conv,
                peer,
                video,
            } => self.call_started(call_id, conv, peer, video),
            ClientEvent::CallIncoming {
                call_id,
                conv,
                peer,
                peer_name,
                video,
            } => self.call_incoming(call_id, conv, peer, peer_name, video),
            ClientEvent::CallPhase { call_id, phase, at } => {
                if let Some(c) = self.call_mut(call_id)
                    && c.phase != CallPhase::Ending
                {
                    c.phase = phase;
                    if phase == CallPhase::Connected {
                        c.connected_at.get_or_insert(at);
                    }
                }
            }
            ClientEvent::CallPeerMuted { call_id, muted } => {
                if let Some(c) = self.call_mut(call_id) {
                    c.peer_muted = muted;
                }
            }
            ClientEvent::CallPeerCamera { call_id, on } => {
                if let Some(c) = self.call_mut(call_id) {
                    c.peer_camera_on = on;
                }
            }
            ClientEvent::CallEnded {
                call_id,
                conv,
                peer,
                outgoing,
                video,
                outcome,
                duration_s,
                ts,
            } => {
                let record = CallRecord {
                    outgoing,
                    video,
                    outcome,
                    duration_s,
                };
                self.call_ended(call_id, &conv, peer, record, ts);
            }
            _ => {}
        }
    }

    // ---- call events -------------------------------------------------------------------------

    /// The running call if it is `call_id`'s.
    fn call_mut(&mut self, call_id: u32) -> Option<&mut Call> {
        self.call.as_mut().filter(|c| c.call_id == Some(call_id))
    }

    fn call_started(&mut self, call_id: u32, conv: ConvId, peer: UserId, video: bool) {
        match &mut self.call {
            Some(c) if c.call_id.is_none() && c.outgoing && c.peer == peer => {
                c.call_id = Some(call_id);
                c.video = video;
            }
            Some(_) => {}
            None => {
                let peer_name = self.display_name(&peer).to_owned();
                self.call = Some(Call {
                    call_id: Some(call_id),
                    conv,
                    peer,
                    peer_name,
                    outgoing: true,
                    video,
                    phase: CallPhase::Dialing,
                    connected_at: None,
                    muted: false,
                    peer_muted: false,
                    camera_on: video,
                    peer_camera_on: video,
                    held: false,
                    peer_held: false,
                    link: crate::call::CallLink::default(),
                    sharing: false,
                    group: None,
                });
            }
        }
    }

    fn call_incoming(
        &mut self,
        call_id: u32,
        conv: ConvId,
        peer: UserId,
        peer_name: String,
        video: bool,
    ) {
        if self.call.is_some() || self.account().is_none() {
            return;
        }
        let known = self
            .profiles
            .get(&peer)
            .map(|p| p.display_name.clone())
            .or_else(|| self.conversations.get(&conv).map(|c| c.name.clone()));
        let peer_name = match known {
            Some(n) => n,
            None if !peer_name.is_empty() => peer_name,
            None => peer.as_str().to_owned(),
        };
        self.call = Some(Call {
            call_id: Some(call_id),
            conv,
            peer,
            peer_name,
            outgoing: false,
            video,
            phase: CallPhase::Incoming,
            connected_at: None,
            muted: false,
            peer_muted: false,
            camera_on: video,
            peer_camera_on: video,
            held: false,
            peer_held: false,
            link: crate::call::CallLink::default(),
            sharing: false,
            group: None,
        });
    }

    fn call_ended(
        &mut self,
        call_id: Option<u32>,
        conv: &ConvId,
        peer: UserId,
        record: CallRecord,
        ts: Timestamp,
    ) {
        let ours = self.call.as_ref().is_some_and(|c| match call_id {
            Some(id) => c.call_id.is_none_or(|own| own == id),
            None => c.call_id.is_none(),
        });
        if ours {
            self.call = None;
            // Not for group calls (no single peer).
            self.redial = (record.outgoing
                && !peer.as_str().is_empty()
                && matches!(record.outcome, CallOutcome::NoAnswer | CallOutcome::Busy))
            .then(|| crate::call::Redial {
                conv: conv.clone(),
                video: record.video,
                weak_network: false,
            });
        }
        if self.account().is_none() {
            return;
        }
        if !self.conversations.contains_key(conv) {
            // A group call (no peer) of a group we do not know leaves no line.
            if peer.as_str().is_empty() {
                return;
            }
            self.insert_placeholder(conv, &peer);
        }
        let me = self.my_id().cloned().unwrap_or_else(|| peer.clone());
        let outgoing = record.outgoing;
        // The server's log of this call may be there already (it arrives while the call
        // winds down): then it is the line.
        if self
            .windows
            .get(conv)
            .is_some_and(|w| w.call_line_near(outgoing, ts, true).is_some())
        {
            return;
        }
        let missed = record.outcome == CallOutcome::Missed;
        let uid = self.next_uid();
        let message = Message {
            uid,
            local_id: None,
            server_id: None,
            sender: if outgoing { me } else { peer },
            outgoing,
            ts,
            body: MessageBody::Call(record),
            status: DeliveryStatus::Sent,
            reactions: Reactions::default(),
            rev: 0,
        };
        self.touch_preview(conv, &message);
        if missed
            && !self.reading(conv)
            && let Some(c) = self.conversations.get_mut(conv)
        {
            c.unread += 1;
            c.rev += 1;
        }
        self.windows
            .entry(conv.clone())
            .or_default()
            .insert(message);
        self.prune_window(conv);
    }

    // ---- event handlers ----------------------------------------------------------------------

    fn set_qr_phase(&mut self, phase: QrPhase) {
        if let Session::QrLogin(qr) = &mut self.session {
            qr.phase = phase;
        }
    }

    fn discover_conversations(&mut self, list: Vec<Conversation>) {
        let new: Vec<Conversation> = list
            .into_iter()
            .filter(|c| !self.conversations.contains_key(&c.id))
            .collect();
        if !new.is_empty() {
            self.merge_conversations(new);
        }
    }

    fn history_loaded(&mut self, conv: &ConvId, messages: Vec<IncomingMessage>, has_older: bool) {
        let window = self.windows.entry(conv.clone()).or_default();
        window.requested = true;
        window.loading_older = false;
        // An empty page cannot be paged back from.
        window.has_older = has_older && !messages.is_empty();
        // Messages arrived (for example synced from the phone): an earlier "unavailable" notice no
        // longer applies.
        if !messages.is_empty() && window.notice.take().is_some() {
            window.rev += 1;
        }
        for message in messages {
            self.ingest(conv, message, false);
        }
        self.prune_window(conv);
        self.resolve_unread_mark(conv);
    }

    fn message_received(&mut self, conv: ConvId, message: IncomingMessage) -> Vec<Command> {
        let mut follow_ups = Vec::new();
        if let MessageBody::Task(card) = &message.body {
            self.todo_line(&conv, card);
        }
        self.extend_segment(&conv, &message);
        if !self.conversations.contains_key(&conv) {
            self.insert_placeholder(&conv, &message.sender);
            follow_ups.push(Command::LoadConversations);
        }
        let server_id = message.server_id.clone();
        let (sender, ts) = (message.sender.clone(), message.ts);
        let busy = self.user_mode().is_busy().then(|| message.body.clone());
        let ingested = self.ingest(&conv, message, true);
        if ingested == Ingest::NewIncoming
            && let Some(body) = busy
            && let Some(me) = self.my_id().cloned()
            && me != sender
        {
            self.busy.add(&conv, &sender, &me, ts, &body);
        }
        if ingested != Ingest::Duplicate && self.my_id() != Some(&sender) {
            self.message_from(&conv, &sender, ts);
        }
        if ingested == Ingest::NewIncoming && self.reading(&conv) {
            follow_ups.push(Command::MarkRead {
                conv,
                up_to: server_id,
            });
        }
        follow_ups
    }

    fn unread_cleared(&mut self, conv: &ConvId) {
        self.busy.remove(conv);
        self.list.mentions.remove(conv);
        if let Some(c) = self.conversations.get_mut(conv)
            && c.has_unread()
        {
            c.unread = 0;
            c.marked_unread = false;
            c.rev += 1;
        }
    }

    fn history_unavailable(&mut self, conv: ConvId, reason: String) {
        let window = self.windows.entry(conv).or_default();
        window.requested = true;
        window.loading_older = false;
        window.has_older = false;
        window.notice = Some(reason);
        window.rev += 1;
    }

    fn receipt(&mut self, conv: &ConvId, msg: &MsgId, seen: bool) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_server(msg) else {
            return;
        };
        let upgrade = window.by_uid(uid).is_some_and(|m| {
            m.outgoing
                && match m.status {
                    DeliveryStatus::Pending | DeliveryStatus::Sent => true,
                    DeliveryStatus::Delivered => seen,
                    DeliveryStatus::Seen | DeliveryStatus::Failed { .. } => false,
                }
        });
        if upgrade {
            window.update(uid, |m| {
                m.status = if seen {
                    DeliveryStatus::Seen
                } else {
                    DeliveryStatus::Delivered
                };
            });
        }
    }

    fn send_failed(&mut self, conv: &ConvId, local_id: LocalId, reason: String) {
        if let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.uid_for_local(local_id)
            && window
                .by_uid(uid)
                .is_some_and(|m| m.status == DeliveryStatus::Pending)
        {
            window.update(uid, |m| m.status = DeliveryStatus::Failed { reason });
        }
    }

    // ---- internals ---------------------------------------------------------------------------

    /// Caps `conv`'s window to [`MAX_WINDOW_MESSAGES`] by dropping its oldest rows. Call after
    /// rows were appended (a live message, an own send or a history page); the window's
    /// `trim_oldest` keeps `has_older` set because the dropped rows can still be paged from the
    /// server.
    fn prune_window(&mut self, conv: &ConvId) {
        if let Some(window) = self.windows.get_mut(conv) {
            window.trim_oldest(MAX_WINDOW_MESSAGES);
        }
    }

    fn next_uid(&mut self) -> u64 {
        self.next_uid += 1;
        self.next_uid
    }

    /// Zalo's `cliMsgId` is a millisecond timestamp; keep that shape but make it strictly increasing.
    fn next_local_id(&mut self, now: Timestamp) -> LocalId {
        let candidate = u64::try_from(now.millis()).unwrap_or(0);
        self.last_local_id = candidate.max(self.last_local_id + 1);
        LocalId(self.last_local_id)
    }

    pub(crate) fn my_id(&self) -> Option<&UserId> {
        self.account().map(|a| &a.user_id)
    }

    /// Shows `message` as the current error.
    pub(crate) fn set_error(&mut self, message: String) {
        self.last_error = Some(message);
    }

    fn clear_account_data(&mut self) {
        self.pins.clear();
        self.stars = crate::starred::StarStore::default();
        self.notices = crate::notices::NoticeStore::default();
        self.pending_reactions.clear();
        self.conversations.clear();
        self.order.clear();
        self.windows.clear();
        self.segments = crate::segments::SegmentLog::default();
        self.profiles.clear();
        self.media.clear();
        self.downloads.clear();
        self.transfers.clear();
        self.cancelled.clear();
        self.downloaded.clear();
        self.videos.clear();
        self.info = None;
        self.composer = ComposerData::default();
        self.pending_quotes.clear();
        self.pending_stickers.clear();
        self.link_previews.clear();
        self.gifs.clear();
        self.catalogs.clear();
        self.uploads.clear();
        self.group_tools.clear();
        self.group_admin = crate::group_admin::GroupAdmin::default();
        self.invites = crate::group_invite::Invites::default();
        self.contacts.clear();
        self.privacy.clear();
        self.security = crate::account_security::Security::default();
        self.translator.clear();
        self.maintenance = crate::maintenance::Maintenance::default();
        self.todo.clear();
        self.vanish.clear();
        self.sharing_blocked.clear();
        self.urgency = crate::urgency::Urgencies::default();
        self.my_profile.clear();
        self.active = None;
        self.unread_marks.clear();
        self.presence = Presence::default();
        self.clear_list_meta();
    }

    /// Whether `event` changes something a [`Snapshot`] holds.
    fn is_cached(event: &ClientEvent) -> bool {
        !matches!(
            event,
            ClientEvent::Connection(_)
                | ClientEvent::SyncProgress(_)
                | ClientEvent::MediaLoaded { .. }
                | ClientEvent::MediaFailed { .. }
                | ClientEvent::MediaProgress { .. }
                | ClientEvent::FileProgress { .. }
                | ClientEvent::FileCancelled { .. }
                | ClientEvent::QrReady { .. }
                | ClientEvent::QrScanned { .. }
                | ClientEvent::QrExpired
                | ClientEvent::SessionExpired
                | ClientEvent::Error { .. }
                // Presence is ephemeral and never stored; the emoji sheet and the live call
                // state are not in a snapshot either.
                | ClientEvent::Typing { .. }
                | ClientEvent::TypingStopped { .. }
                | ClientEvent::SeenBy { .. }
                | ClientEvent::LastOnline { .. }
                | ClientEvent::Contacts(_)
                | ClientEvent::Link(_)
                | ClientEvent::Privacy(_)
                | ClientEvent::Security(_)
                | ClientEvent::Translate(_)
                | ClientEvent::Maintenance(_)
                | ClientEvent::Todo(_)
                | ClientEvent::AutoReply(_)
                | ClientEvent::MyProfile(_)
                | ClientEvent::EmojiSheetLoaded { .. }
                | ClientEvent::QuickMessageChanged { .. }
                | ClientEvent::DraftsLoaded(_)
                | ClientEvent::RecentSearchesLoaded(_)
                | ClientEvent::SearchWordsLoaded(_)
                | ClientEvent::CallPhase { .. }
                | ClientEvent::CallPeerMuted { .. }
                | ClientEvent::CallPeerCamera { .. }
                | ClientEvent::E2eeStatus { .. }
                | ClientEvent::E2eeDowngradeOffer { .. }
                | ClientEvent::Password(_)
                | ClientEvent::CallUpdate(_)
        )
    }

    pub(crate) fn resort(&mut self) {
        let convs = &self.conversations;
        let drafts_at = &self.drafts;
        let drafts = &self.contacts.drafts;
        let lines = &self.list.reaction_lines;
        self.order = convs
            .iter()
            .filter(|(id, c)| !(c.last_message.is_none() && drafts.contains(*id)))
            .map(|(id, _)| id.clone())
            .collect();
        self.order.sort_by(|a, b| {
            let (a, b) = (&convs[a], &convs[b]);
            // A draft counts like a message from when it was started (the original sorts by
            // `max(messageTime, draftTime)`).
            let key = |c: &Conversation| {
                let reacted = lines.get(&c.id).map(|l| l.bumped).unwrap_or_default();
                c.last_activity.max(drafts_at.sort_time(&c.id)).max(reacted)
            };
            b.pin_ts
                .cmp(&a.pin_ts)
                .then(key(b).cmp(&key(a)))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    fn merge_conversations(&mut self, list: Vec<Conversation>) {
        for incoming in list {
            let reading = self.reading(&incoming.id);
            if let Some(existing) = self.conversations.get_mut(&incoming.id) {
                existing.kind = incoming.kind;
                existing.name = incoming.name;
                existing.avatar_url = incoming.avatar_url;
                existing.pin_ts = incoming.pin_ts;
                existing.tab = incoming.tab;
                existing.stranger = incoming.stranger;
                existing.special = incoming.special;
                if !incoming.top_members.is_empty() {
                    existing.top_members = incoming.top_members;
                }
                if !reading {
                    // Nothing unread any more (read on another device): no "@" marker either.
                    if incoming.unread == 0 {
                        self.list.mentions.remove(&incoming.id);
                    }
                    existing.unread = incoming.unread;
                    existing.marked_unread = incoming.marked_unread;
                }
                if incoming.last_activity >= existing.last_activity {
                    existing.last_activity = incoming.last_activity;
                    existing.last_message = incoming.last_message;
                }
                existing.rev += 1;
            } else {
                let mut c = incoming;
                c.rev = 1;
                self.conversations.insert(c.id.clone(), c);
            }
        }
        self.reapply_nicknames();
        self.resort();
    }

    /// Records the member avatars of groups ([`ClientEvent::GroupTopMembers`]).
    fn set_top_members(&mut self, groups: Vec<(ConvId, Vec<TopMember>)>) {
        for (id, members) in groups {
            if let Some(c) = self.conversations.get_mut(&id)
                && c.top_members != members
            {
                c.top_members = members;
                c.rev += 1;
            }
        }
    }

    fn insert_placeholder(&mut self, conv: &ConvId, sender: &UserId) {
        // A group's first message (a new group): a group row until the client names it.
        let mut c = if let Some(group) = conv.as_str().strip_prefix("g:") {
            Conversation::new(
                conv.clone(),
                ConversationKind::Group { member_count: 0 },
                group,
            )
        } else {
            let name = self.display_name(sender).to_owned();
            Conversation::new(
                conv.clone(),
                ConversationKind::Direct {
                    peer: sender.clone(),
                },
                name,
            )
        };
        c.rev = 1;
        self.conversations.insert(conv.clone(), c);
        self.resort();
    }

    /// Moves the conversation's preview forward if `message` is its newest.
    fn touch_preview(&mut self, conv: &ConvId, message: &Message) {
        let Some(c) = self.conversations.get_mut(conv) else {
            return;
        };
        if message.ts < c.last_activity {
            return;
        }
        c.last_activity = message.ts;
        c.last_message = Some(Preview {
            sender: message.sender.clone(),
            text: message.body.preview_text(),
            ts: message.ts,
        });
        c.rev += 1;
        self.resort();
    }

    /// Adds a server message, deduplicating and reconciling own optimistic sends.
    fn ingest(&mut self, conv: &ConvId, incoming: IncomingMessage, live: bool) -> Ingest {
        let window = self.windows.entry(conv.clone()).or_default();
        if window.uid_for_server(&incoming.server_id).is_some() {
            return Ingest::Duplicate;
        }
        if let Some(local_id) = incoming.local_id
            && let Some(uid) = window.uid_for_local(local_id)
        {
            let ts = incoming.ts;
            let server_id = incoming.server_id;
            if let Some(m) = window.update(uid, |m| {
                m.server_id.get_or_insert(server_id);
                m.status.settle();
                m.ts = ts;
            }) {
                let m = m.clone();
                self.touch_preview(conv, &m);
            }
            return Ingest::Reconciled;
        }
        let outgoing = self.my_id() == Some(&incoming.sender);
        // The server's log of a call the client already wrote a line for when it ended: one
        // line, the client's (it knows more of how the call went), now with the server's id.
        if matches!(incoming.body, MessageBody::Call(_))
            && let Some(window) = self.windows.get_mut(conv)
            && let Some(uid) = window.call_line_near(outgoing, incoming.ts, false)
        {
            let server_id = incoming.server_id;
            window.update(uid, |m| m.server_id = Some(server_id));
            return Ingest::Reconciled;
        }
        let uid = self.next_uid();
        let message = Message {
            uid,
            local_id: incoming.local_id,
            server_id: Some(incoming.server_id),
            sender: incoming.sender,
            outgoing,
            ts: incoming.ts,
            body: incoming.body,
            status: DeliveryStatus::Sent,
            reactions: incoming.reactions,
            rev: 0,
        };
        self.touch_preview(conv, &message);
        self.note_notice_message(conv, &message, live);
        let unread = live && !outgoing && !self.reading(conv);
        if unread {
            self.note_mention(conv, &message.body);
        }
        if unread && let Some(c) = self.conversations.get_mut(conv) {
            c.unread += 1;
            c.rev += 1;
        }
        self.windows
            .entry(conv.clone())
            .or_default()
            .insert(message);
        if live {
            self.prune_window(conv);
        }
        if outgoing {
            Ingest::NewOutgoing
        } else {
            Ingest::NewIncoming
        }
    }

    /// Applies a server ack to the optimistic copy of an own message.
    fn reconcile(&mut self, conv: &ConvId, local_id: LocalId, server_id: MsgId, ts: Timestamp) {
        let Some(window) = self.windows.get_mut(conv) else {
            return;
        };
        let Some(uid) = window.uid_for_local(local_id) else {
            return;
        };
        // The realtime echo may have arrived first without our local id and created a second
        // row; the optimistic row wins because the UI already shows it.
        if let Some(dup) = window.uid_for_server(&server_id)
            && dup != uid
        {
            window.remove(dup);
        }
        let updated = window
            .update(uid, |m| {
                m.server_id = Some(server_id);
                m.status.settle();
                m.ts = ts;
            })
            .cloned();
        if let Some(m) = updated {
            self.touch_preview(conv, &m);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ingest {
    Duplicate,
    Reconciled,
    NewIncoming,
    NewOutgoing,
}
