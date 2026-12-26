//! The app state and its reducer.

mod apply;
mod arrange;
pub use arrange::DueSnooze;
mod call_desk;
pub use call_desk::CallDesk;
pub(crate) use unlisted::Unlisted;
mod calls;
pub mod catchup;
mod chat;
mod chat_order;
mod composer;
mod conversations;
mod gallery;
mod group;
mod guard;
pub use gallery::GALLERY_MAX_ACT;
mod history_log;
mod history_query;
mod media;
pub use media::limit_held_media;
mod message;
mod messaging;
#[cfg(test)]
mod order_random_tests;
mod photo_text;
#[cfg(test)]
mod scale_tests;
mod settings;
mod switch;
#[cfg(test)]
mod top_members_tests;

mod call_group;
pub(crate) mod contacts;
mod my_profile;
mod organizer;
mod planner;
pub use planner::{AgendaItem, AgendaRef, AgendaUndo, PlannerDue};
pub(crate) mod presence;
mod revised;
mod snapshot;
mod todo;
#[cfg(test)]
mod todo_tests;
mod trim;
mod unlisted;
pub use guard::Rejected;
pub use message::live_location::{LiveEnd, fold_live_updates};
pub use message::msg_actions::{ReceiptRoster, SearchHit, forwardable};
pub use message::reaction_line::ReactionLine;
pub use snapshot::{
    CACHED_MESSAGES, CachedMessages, MAX_CACHED_CONVERSATIONS, SNAPSHOT_VERSION, Snapshot,
};
pub use switch::{AccountsCommand, Leaving, RememberedAccount};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::compose::{ComposerData, Quote, StickerInfo};
use crate::domain::{
    Account, Call, ConnectionState, Conversation, ConversationKind, Profile, QrImage, SyncPhase,
    SyncStatus,
};
use crate::event::Command;
use crate::group_tools::GroupTools;
use crate::ids::{ConvId, LocalId, Timestamp, UserId};
use crate::window::MessageWindow;

pub use calls::{CALL_LOG_LIMIT, CallLogEntry};
pub use chat::list_actions::SendState;
pub use history_log::HistoryOp;
pub use history_query::HistoryTarget;
pub use media::attach::{PickedPhoto, PickedVideo, local_voice_id, local_voice_url};
pub use message::jumps::JumpTargets;
use message::msg_actions;
pub use photo_text::{LocalPhoto, MAX_GONE, MAX_PHOTOS, PhotoGone, PhotoText};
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
#[allow(clippy::struct_excessive_bools)] // unrelated facts, not one state
pub struct State {
    /// The groups the account is in, once the service has listed them in this run.
    groups_listed: Option<std::collections::BTreeSet<ConvId>>,
    session: Session,
    connection: ConnectionState,
    /// Whether the client has said anything about the connection: until then, "offline" is
    /// only where it starts.
    connection_reported: bool,
    conversations: HashMap<ConvId, Conversation>,
    order: Vec<ConvId>,
    /// What each chat of `order` was placed by ([`chat_order`]).
    sort_keys: HashMap<ConvId, chat_order::SortKey>,
    pub(crate) windows: HashMap<ConvId, MessageWindow>,
    profiles: revised::Revised<HashMap<UserId, Profile>>,
    active: Option<ConvId>,
    /// Opened since the last [`State::trim_idle_chats`].
    opened_lately: HashSet<ConvId>,
    /// Calls of messages no longer loaded ([`State::trim_idle_chats`]), newest first.
    trimmed_calls: Vec<trim::TrimmedCall>,
    /// Reactions to messages no longer loaded that were told of already, hashed.
    trimmed_reacted: std::collections::BTreeSet<u64>,
    /// The chats in windows of their own ([`State::set_shown_apart`]).
    shown_apart: Vec<ConvId>,
    /// Nobody is looking at the window (closed to the tray, minimized or unfocused), so the
    /// open conversation does not count as read. Stored inverted so `Default` means attended.
    away: bool,
    /// The chat that was opened while nobody was looking: still to be read as an opening.
    opened_unseen: Option<ConvId>,
    /// See [`State::set_watched`].
    watched: Option<ConvId>,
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
    /// Who was rung into which running group call (the limit on ringing again).
    pub(crate) rung: Vec<(u32, UserId)>,
    /// The call that is offered a louder speaker ([`State::volume_offer`]).
    pub(crate) volume_offer: Option<u32>,
    /// Why nobody joined the last group call we made ([`State::member_outcomes`]).
    pub(crate) member_outcomes: Option<crate::call::MemberOutcomes>,
    /// Group calls rung here and not taken, still joinable.
    ongoing_calls: Vec<crate::call::OngoingGroupCall>,
    /// The call device problem being shown ([`State::call_problem`]).
    pub(crate) call_problem: Option<crate::call::CallProblem>,
    /// The running call's own switches ([`State::call_desk`]).
    pub(crate) desk: call_desk::CallDesk,
    /// What was written down about past calls ([`State::call_notes`]).
    pub(crate) notes: Vec<crate::call::CallNote>,
    /// The call (by its id) that may not use the microphone ([`State::microphone_off`]).
    pub(crate) microphone_off: Option<u32>,
    media: HashMap<String, Media>,
    /// URLs of [`Command::OpenFile`] and [`Command::SaveFile`] downloads in flight.
    downloads: HashSet<String>,
    /// Where each finished [`Command::OpenFile`] / [`Command::SaveFile`] download landed.
    downloaded: HashMap<String, String>,
    /// URLs the server no longer has ([`State::is_expired`]).
    expired: HashSet<String>,
    voice_texts: HashMap<String, crate::voice_text::VoiceText>,
    voice_text_rev: u64,
    /// URLs [`Command::KeepFile`] could not get.
    keep_failed: HashSet<String>,
    /// Bytes received so far of the files and pictures downloading ([`crate::transfer`]).
    transfers: HashMap<String, crate::transfer::Transfer>,
    /// URLs whose download the user cancelled, until they start it again.
    cancelled: HashSet<String>,
    /// Videos fetched for the in-app player.
    videos: HashMap<String, VideoLoad>,
    /// Zalo addresses that send a download on to another host, not followed unasked.
    moved: HashMap<String, String>,
    /// A one-off message for the user (a file was saved).
    info: Option<String>,
    pub(crate) pins: HashMap<ConvId, crate::pins::PinBoard>,
    /// Starred messages ([`crate::starred`]); local only, kept in the chat cache.
    stars: crate::starred::StarStore,
    /// The Media Box settings, collections and notes ([`crate::organizer`]); local only, kept in
    /// the chat cache.
    organizer: crate::organizer::Organizer,
    /// Folders, the archive and snoozes ([`crate::organizer::arrange`]); local only.
    arrangement: crate::organizer::arrange::Arrangement,
    /// The notification center's lists ([`crate::notices`]); local only, kept in the chat cache.
    notices: crate::notices::NoticeStore,
    pub(crate) pending_reactions: Vec<crate::reactions::PendingReaction>,
    pub(crate) reaction_bursts: crate::reactions::ReactionBursts,
    qr_generation: u64,
    /// Set once the state is saved to disk ([`Self::keep_save_marks`]).
    pub(crate) keeps_save_marks: bool,
    pub(crate) save_marks: Vec<crate::SaveMark>,
    history_log: history_log::HistoryLog,
    /// See [`State::removals_mark`].
    removals: history_log::Removals,
    gallery: crate::gallery::Gallery,
    history_queries: history_query::HistoryQueries,
    photo_texts: photo_text::PhotoTexts,
    /// Recalls of messages that were not here yet, oldest first: they arrive recalled.
    pub(crate) recalled_early: std::collections::VecDeque<(ConvId, crate::MsgId)>,
    /// Ends of live locations whose message is not here yet, oldest first.
    live_ends: std::collections::VecDeque<(ConvId, LiveEnd)>,
    composer: ComposerData,
    /// Messages not yet at the server ([`crate::outbox`]).
    pub(crate) outbox: crate::outbox::Outbox,
    /// Unsent composer text per conversation ([`crate::drafts`]).
    pub(crate) drafts: crate::drafts::Drafts,
    /// Whether what is kept on this device is encrypted; `None` where that is not a question
    /// (the web) or not yet known.
    pub(crate) at_rest: Option<crate::event::AtRest>,
    /// What is kept for writing ([`crate::writing`]).
    pub(crate) writing: crate::writing::Writing,
    /// [`crate::recent_search`].
    pub(crate) recent_searches: Vec<crate::ids::ConvId>,
    pub(crate) search_words: crate::recent_search::SearchWords,
    /// Quick-message manager bookkeeping ([`crate::quick`]).
    pub(crate) quick: crate::quick::QuickManage,
    /// What a retry of an own send needs that the message does not keep.
    pending_quotes: HashMap<LocalId, Quote>,
    pending_stickers: HashMap<LocalId, (StickerInfo, crate::sticker::StickerSource)>,
    /// The attachment sends not yet acknowledged, one item each.
    pending_sends: HashMap<LocalId, crate::attach::AttachCommand>,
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
    pub(crate) group_admin: crate::group_admin::GroupAdmin,
    invites: crate::group_invite::Invites,
    pub(crate) contacts: crate::contacts::Contacts,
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
    /// Whether that list was read (`Some(true)`), could not be, or has not answered yet.
    sharing_read: Option<bool>,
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
    /// Whether a 1-1 chat, and a group, without a status is known not to be encrypted.
    e2ee_listed: (bool, bool),
    /// The chat whose "turn encryption off?" question is open.
    pub(crate) e2ee_offer: Option<ConvId>,
    pub(crate) e2ee_setup: crate::e2ee::E2eeSetup,
    /// Messages of encrypted chats that came in the clear; kept in the snapshot.
    pub(crate) unencrypted: std::collections::BTreeSet<crate::MsgId>,
    /// Notices about keys and encryption, kept by the backend.
    pub(crate) e2ee_notices: HashMap<ConvId, crate::e2ee::SecurityNotice>,
    /// The phone-and-password login form, when open ([`crate::password_login`]).
    pub(crate) password_form: Option<crate::PasswordForm>,
    /// Which stretches of each group's history the cloud verified ([`crate::segments`]).
    pub(crate) segments: crate::segments::SegmentLog,
    /// The newest time any event carried; the clock of [`State::request_older`] (the model
    /// reads no clock).
    pub(crate) clock: Timestamp,
    /// See [`State::changes`].
    changes: u64,
    /// See [`State::data_epoch`].
    data_epoch: u64,
    /// See [`State::take_rejected`].
    rejected: Vec<guard::Rejected>,
    /// See [`State::unshown`].
    unshown: guard::Unshown,
    /// See [`State::signed_out_by_user`].
    signed_out: Option<UserId>,
    /// See [`State::other_accounts`].
    pub(crate) other_accounts: Vec<crate::RememberedAccount>,
    /// See [`State::switching_accounts`].
    pub(crate) switching: bool,
    /// See [`State::on_leave`].
    pub(crate) leave_listener: Option<Arc<dyn Fn(Leaving) + Send + Sync>>,
    /// See [`State::expired_in`].
    expired_in: std::collections::BTreeSet<ConvId>,
    /// See [`State::take_withdrawn`].
    withdrawn: Vec<(ConvId, crate::MsgId)>,
    /// See [`State::on_change`].
    listener: Option<Arc<dyn Fn() + Send + Sync>>,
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

    /// How what is kept on this device stands as to encryption.
    pub fn at_rest(&self) -> Option<crate::event::AtRest> {
        self.at_rest
    }

    pub fn account(&self) -> Option<&Account> {
        match &self.session {
            Session::SignedIn(account) => Some(account),
            _ => None,
        }
    }

    /// How many chats are end-to-end encrypted, and in how many of them this device cannot yet
    /// read or send; hidden chats are not counted. `None` until Zalo has listed both the
    /// one-to-one chats and the groups: a count before that would be short.
    pub fn e2ee_summary(&self) -> Option<(usize, usize)> {
        (self.e2ee_listed == (true, true)).then(|| {
            let shown = || self.e2ee.iter().filter(|(conv, _)| !self.is_hidden(conv));
            let waiting = shown().filter(|(_, status)| !status.is_ready()).count();
            (shown().count(), waiting)
        })
    }

    /// Whether `conv` is end-to-end encrypted, and what this computer can do there.
    /// Encryption state belongs to one account.
    pub(crate) fn forget_e2ee(&mut self) {
        self.e2ee.clear();
        self.e2ee_offer = None;
        self.e2ee_notices.clear();
        self.e2ee_setup = crate::e2ee::E2eeSetup::default();
    }

    pub fn e2ee(&self, conv: &ConvId) -> Option<&crate::E2eeStatus> {
        self.e2ee.get(conv)
    }

    pub fn connection(&self) -> ConnectionState {
        self.connection
    }

    /// Whether [`Self::connection`] is what the client found, not just where it starts.
    pub fn connection_reported(&self) -> bool {
        self.connection_reported
    }

    /// Conversations in chat-list order: pinned first, then by last activity, newest first.
    pub fn conversations(&self) -> impl ExactSizeIterator<Item = &Conversation> {
        #[cfg(any(test, feature = "order-check"))]
        self.check_order();
        self.order.iter().map(|id| &self.conversations[id])
    }

    pub fn conversation(&self, id: &ConvId) -> Option<&Conversation> {
        self.conversations.get(id)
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

    /// `conv` is on screen and the user is looking at it.
    fn reading(&self, conv: &ConvId) -> bool {
        (!self.away && self.active.as_ref() == Some(conv)) || self.watched.as_ref() == Some(conv)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Why the connection ended for good, until the next connection or login
    /// ([`ClientEvent::Terminated`](crate::ClientEvent::Terminated)).
    pub fn terminated(&self) -> Option<&str> {
        self.terminated.as_deref()
    }

    /// Whether the server ended the session ([`ClientEvent::SessionExpired`](crate::ClientEvent::SessionExpired)) and the user still
    /// has to log in again ([`Self::log_in_again`]).
    pub fn session_expired(&self) -> bool {
        self.session_expired
    }

    /// Whether the QR login showing is that of an expired session: the account was not signed
    /// out, and what it had turned on still stands.
    pub fn signing_in_again(&self) -> bool {
        self.kept_account.is_some()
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
        self.mark_changed();
        Some(Command::LogInAgain)
    }

    /// Counts how often an account's data was dropped from the model. What was read into it
    /// from disk before has to be read again.
    pub fn data_epoch(&self) -> u64 {
        self.data_epoch
    }

    /// The account the user signed out ([`ClientEvent::LoggedOut`](crate::ClientEvent::LoggedOut))
    /// and has not signed in to since: the only one whose files may be deleted.
    pub fn signed_out_by_user(&self) -> Option<&UserId> {
        self.signed_out.as_ref()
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

    /// Shows `text` in the info banner.
    pub fn set_info(&mut self, mut text: String) {
        // It may name a file, and a sender chose that name.
        crate::system_line::make_plain(&mut text);
        self.info = Some(text);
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
    pub(crate) fn set_outside_error(&mut self, mut reason: String) {
        // A server's or a library's words: never a kept line, whatever is in them.
        crate::system_line::make_plain(&mut reason);
        self.set_error(reason);
    }

    pub(crate) fn set_error(&mut self, message: String) {
        self.last_error = Some(message);
    }
}
