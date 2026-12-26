//! What flows between the client and the UI.

mod command;
pub use command::*;

use crate::MessageBody;
use crate::attach::AttachEvent;
use crate::compose::{ComposerLoad, GroupMembers, QuickMessage, StickerInfo, StickerPack};
use crate::contacts::ContactsEvent;
use crate::domain::{
    Account, CallOutcome, CallPhase, ConnectionState, Conversation, IncomingMessage, Profile,
    QrImage, SyncStatus, TopMember,
};
use crate::emoji::EmojiSheetSource;
use crate::group_admin::AdminEvent;
use crate::group_tools::ToolEvent;
use crate::ids::{ConvId, LocalId, MsgId, Timestamp, UserId};
use crate::my_profile::MyProfileEvent;
use crate::pins::PinnedMessage;
use crate::state::presence::Activity;

/// What has to happen once every event before a [`ClientEvent::SaveMark`] is on disk: the
/// client then tells the server it has them ([`crate::State::take_save_marks`]).
pub trait AfterSave: Send + Sync {
    /// The events before the mark are saved: what they hold in memory can be let go. Called
    /// at once, whether or not an earlier mark still waits.
    fn on_disk(&self) {}

    /// The events before the mark are saved and no earlier mark waits. `false`: something else
    /// of them is not saved yet, so call again later, before any mark that came after this one.
    fn saved(&self) -> bool;
}

/// An [`AfterSave`] travelling among the events.
#[derive(Clone)]
pub struct SaveMark(pub std::sync::Arc<dyn AfterSave>);

impl PartialEq for SaveMark {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SaveMark {}

zalo_redact::redacted_debug!(
    struct SaveMark {}
);

/// Whether what is kept on this device is encrypted (docs/history.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtRest {
    /// Encryption is not turned on: kept readable to this user only.
    Off,
    Encrypted,
    /// There is a key; what was plain is being sealed.
    ChangingOver,
    /// The device has no secret store: kept readable to this user only.
    NoStore,
    /// The secret store gives no key now: what is sealed stays closed, what is new is plain.
    Locked,
}

/// Something the client (network side) reports. Applied with [`crate::State::apply`].
#[derive(Clone, PartialEq, Eq)]
pub enum ClientEvent {
    /// A new login QR code is ready to be scanned.
    QrReady {
        image: QrImage,
        expires_at: Option<Timestamp>,
    },
    /// The phone scanned the QR code and waits for the user to confirm.
    QrScanned {
        display_name: String,
        avatar_url: Option<String>,
    },
    /// The QR code expired before it was confirmed.
    QrExpired,
    /// Everything before this is in the state: see [`AfterSave`]. Dropped, and so never
    /// acknowledged to the server, unless someone saves the state.
    SaveMark(SaveMark),
    LoginFailed {
        reason: String,
    },
    /// What the last run knew, read from disk before any network call: the account, chat list,
    /// names and the latest messages of the conversations that were open. Merged under whatever
    /// the network brings later. Ignored once signed in as another account.
    Restored(Box<crate::state::Snapshot>),
    LoggedIn(Account),
    /// The accounts other than the signed-in one ([`State::other_accounts`](crate::State::other_accounts)).
    Accounts(Vec<crate::RememberedAccount>),
    /// [`Command::Accounts`](crate::Command::Accounts) could not leave the signed-in account: it
    /// stays.
    AccountKept,
    /// Another account takes over: nothing of the one before stays in the model, and nothing of
    /// it is removed. `next` is the one being signed in (`None`: the sign-in screen), `cache`
    /// what was saved of it.
    AccountSwitched {
        next: Option<Account>,
        cache: Option<Box<crate::state::Snapshot>>,
    },
    /// The user signed out: what the account left here is removed.
    LoggedOut {
        reason: Option<String>,
    },
    /// There is no session to sign in with: none is stored, it cannot be read, or the server
    /// refused it. The sign-in screen shows, and nothing of any account is deleted.
    SessionUnavailable {
        reason: Option<String>,
    },
    Connection(ConnectionState),
    /// The whole queue of messages not yet at the server, in sending order
    /// ([`crate::outbox`]).
    Outbox(Vec<crate::outbox::OutboxEntry>),
    /// The answer to [`OutboxCommand::Delete`](crate::outbox::OutboxCommand::Delete), and said
    /// with `removed` false of any message the user took back that was on its way already.
    OutboxRemoved {
        local_id: LocalId,
        removed: bool,
    },
    /// What the user took back could not be written to disk: it is kept, and held.
    OutboxNotSaved,
    /// Another zalor on this computer sends the queue and could not be told to stop.
    OutboxOtherNotTold,
    /// The queue had another message under the id a new one came with, and gave the new one
    /// `to`. Told before the queue that lists it.
    LocalIdChanged {
        conv: ConvId,
        from: LocalId,
        to: LocalId,
    },
    /// The answer to [`OutboxCommand::Edit`](crate::outbox::OutboxCommand::Edit): whether the
    /// message left the queue. Told before the queue without it.
    OutboxTaken {
        local_id: LocalId,
        taken: bool,
    },
    ProfilesLoaded(Vec<Profile>),
    /// Every group the account is in. `fresh`: read from the service just now, not from the
    /// list kept on this device, which may name groups it has left since.
    GroupsListed {
        groups: Vec<ConvId>,
        fresh: bool,
    },
    /// The conversation list (or a page of it). Existing conversations are updated in place.
    ConversationsLoaded(Vec<Conversation>),
    /// Conversations found elsewhere (history synced from the phone). Only the ones the list does
    /// not have yet are added; existing ones are left as they are.
    ConversationsDiscovered(Vec<Conversation>),
    /// A page of history, older than what is loaded, in any order.
    HistoryLoaded {
        conv: ConvId,
        messages: Vec<IncomingMessage>,
        has_older: bool,
    },
    /// A page of a group's history came from the cloud (sent before the
    /// [`ClientEvent::HistoryLoaded`] of the same page). Feeds the cloud segment log
    /// ([`crate::SegmentLog`]): `before` is the cursor the page was requested with (`None` for the
    /// newest page), `ids` its server message ids, `at` the time it arrived.
    CloudPageLoaded {
        conv: ConvId,
        before: Option<MsgId>,
        ids: Vec<MsgId>,
        has_more: bool,
        at: Timestamp,
    },
    /// The `reset_cloud_old` control: the server has older messages for these conversations
    /// after all, so "nothing older" no longer holds.
    CloudSegmentsReset(Vec<ConvId>),
    /// A realtime message, including the echo of one sent from this client.
    MessageReceived {
        conv: ConvId,
        message: IncomingMessage,
    },
    /// The server accepted an optimistic send.
    SendAcked {
        conv: ConvId,
        local_id: LocalId,
        server_id: MsgId,
        ts: Timestamp,
    },
    SendFailed {
        conv: ConvId,
        local_id: LocalId,
        reason: String,
    },
    /// `user` reacted to `msg` once more with `emoji` (`Some`), or took all their reactions on
    /// it back (`None`). Zalo counts every tap, so the same icon can come many times.
    ReactionChanged {
        conv: ConvId,
        msg: MsgId,
        user: UserId,
        emoji: Option<String>,
        /// The server's id of this reaction (or removal), when it has one: one that was
        /// already applied, as after a restart, changes nothing.
        action: Option<String>,
    },
    /// A [`Command::React`] failed: the optimistic change is rolled back and `reason` shown.
    ReactionFailed {
        conv: ConvId,
        msg: MsgId,
        emoji: Option<String>,
        reason: String,
    },
    /// The pinned messages of `conv`, newest pin first (the whole list).
    PinsLoaded {
        conv: ConvId,
        pins: Vec<PinnedMessage>,
    },
    /// A message of `conv` was pinned (here or elsewhere). It goes to the top of the list.
    PinAdded {
        conv: ConvId,
        pin: PinnedMessage,
    },
    /// The message `msg` of `conv` was unpinned.
    PinRemoved {
        conv: ConvId,
        msg: MsgId,
    },
    /// A [`Command::Pin`] or [`Command::Unpin`] failed; `reason` is shown to the user.
    PinFailed {
        conv: ConvId,
        msg: MsgId,
        reason: String,
    },
    /// A delivery (`seen == false`) or read (`seen == true`) receipt for `msg`. Only own
    /// messages change; a receipt never moves a message back from seen to delivered.
    Receipt {
        conv: ConvId,
        msg: MsgId,
        seen: bool,
    },
    /// `user` started or kept going with `activity` in `conv`. `at` is when the news arrived
    /// (the indicator runs out [`crate::TYPING_TTL_MS`] or [`crate::FILE_TTL_MS`] after it).
    Typing {
        conv: ConvId,
        user: UserId,
        activity: Activity,
        /// The `clientId` of a file send, to match [`ClientEvent::TypingStopped`].
        client_id: Option<String>,
        at: Timestamp,
        /// From Zalo on a computer (`isPC`).
        on_pc: bool,
    },
    /// `user` cancelled the file send `client_id` (any send when `None`) in `conv`.
    TypingStopped {
        conv: ConvId,
        user: UserId,
        client_id: Option<String>,
    },
    /// `users` have read `conv` up to and including `msg`. The 1-1 peer or the group members.
    SeenBy {
        conv: ConvId,
        msg: MsgId,
        users: Vec<UserId>,
    },
    /// When users were last active (a friend list, a lookup or a realtime `online_status`).
    LastOnline {
        users: Vec<(UserId, Timestamp)>,
    },
    /// The conversation was read elsewhere (another device of the account): its unread count
    /// goes to zero.
    UnreadCleared {
        conv: ConvId,
    },
    /// History for `conv` cannot be loaded (for example 1-1 history, which needs Sync V2).
    /// `reason` is shown where older messages would be, and no older page is requested.
    HistoryUnavailable {
        conv: ConvId,
        reason: String,
    },
    /// The connection ended for good and will not come back on its own (for example another
    /// Zalo Web/PC session took over). The account stays signed in; the state is offline and
    /// `reason` is kept as [`crate::State::terminated`] until the next connection or login.
    Terminated {
        reason: String,
    },
    /// The server says the stored session is no longer valid (logged out from the phone's
    /// device list, kicked out, expired). Nothing retries it; only a new login helps. The
    /// account's chats stay on screen, offline, behind a prompt ([`crate::State::session_expired`])
    /// whose button is [`crate::State::log_in_again`]. Not the same as [`Self::Terminated`] for a
    /// takeover by another Zalo Web/PC session, which the account survives.
    SessionExpired,
    /// Progress of a "sync messages from phone" run.
    SyncProgress(SyncStatus),
    /// An error to show to the user that is not tied to one request.
    Error {
        message: String,
    },
    /// The client started the outgoing call the user asked for ([`Command::StartCall`]).
    CallStarted {
        call_id: u32,
        conv: ConvId,
        peer: UserId,
        video: bool,
    },
    /// Someone calls us.
    CallIncoming {
        call_id: u32,
        conv: ConvId,
        peer: UserId,
        /// The caller's name as the call announced it (may be empty).
        peer_name: String,
        video: bool,
    },
    /// The running call moved on. `at` is when (for the connected time).
    CallPhase {
        call_id: u32,
        phase: CallPhase,
        at: Timestamp,
    },
    /// The peer muted or unmuted their microphone.
    CallPeerMuted {
        call_id: u32,
        muted: bool,
    },
    /// The peer turned their camera on or off (video calls).
    CallPeerCamera {
        call_id: u32,
        on: bool,
    },
    /// Group calls, screen sharing and joinable calls.
    CallUpdate(crate::call::CallUpdate),
    /// The bytes of a picture asked for with [`Command::FetchMedia`] (an avatar, an image
    /// thumbnail or a sticker), still encoded (PNG, JPEG, WebP, ...).
    MediaLoaded {
        url: String,
        bytes: Vec<u8>,
    },
    /// The answer to [`Command::ReadLocalPhoto`]: `asked` is its first address, `found` the
    /// address the device has and its bytes, or `None` when it has none.
    LocalPhoto {
        asked: String,
        found: Option<(String, Vec<u8>)>,
    },
    /// The Zalo address `url` sends a download on to `host`, which is not Zalo's: it was not
    /// followed ([`Command::FollowRedirect`]). Comes before the failure it explains.
    MediaMoved {
        url: String,
        host: String,
    },
    /// [`Command::FetchMedia`] failed. The model does not ask for `url` again this session.
    MediaFailed {
        url: String,
        reason: String,
    },
    /// The sender recalled `msg`: its content is replaced by the recall notice.
    /// A page read from the history on this device ([`Command::LoadHistory`]): shown like
    /// [`Self::HistoryLoaded`], not stored again.
    LocalHistoryLoaded {
        conv: ConvId,
        messages: Vec<IncomingMessage>,
        has_older: bool,
    },
    /// The server has no message of the group `conv` before `before`.
    HistoryEmptyBefore {
        conv: ConvId,
        before: MsgId,
    },
    /// The stored messages of `conv` that match a search ([`Command::SearchHistory`]), oldest
    /// first.
    HistorySearched {
        conv: ConvId,
        query: String,
        filter: crate::search_filter::Filter,
        hits: Vec<(MsgId, Timestamp)>,
    },
    /// The answer to [`Command::LoadHistoryUntil`], after the messages themselves. `found` is
    /// `None` when this device does not have it.
    HistoryLocated {
        conv: ConvId,
        target: crate::HistoryTarget,
        found: Option<MsgId>,
    },
    MessageRecalled {
        conv: ConvId,
        msg: MsgId,
    },
    /// The system line `msg` now reads `text`: names it was waiting for have arrived.
    NoticeUpdated {
        conv: ConvId,
        msg: MsgId,
        text: String,
    },
    /// The message `msg`, shown as unreadable, was decrypted: a key arrived.
    MessageRevealed {
        conv: ConvId,
        msg: MsgId,
        body: MessageBody,
    },
    /// A file asked for with [`Command::OpenFile`] or [`Command::SaveFile`] is on disk at
    /// `path` (and was handed to the system's default app when `opened`).
    FileDownloaded {
        url: String,
        path: String,
        opened: bool,
    },
    /// [`Command::OpenFile`] or [`Command::SaveFile`] failed.
    FileFailed {
        url: String,
        reason: String,
    },
    /// The end of a [`Command::KeepFile`]: where the file is, `None` if it could not be had.
    FileKept {
        url: String,
        path: Option<String>,
    },
    /// Files of earlier sessions that are still on this computer (url, path), sent after
    /// signing in.
    FilesOnDevice {
        files: Vec<(String, String)>,
    },
    /// `done` of `total` bytes (when the server said) of a [`Command::OpenFile`] or
    /// [`Command::SaveFile`] download have arrived.
    FileProgress {
        url: String,
        done: u64,
        total: Option<u64>,
    },
    /// `done` of `total` bytes (when the server said) of a [`Command::FetchMedia`] have arrived
    /// (a photo, a voice message). Sent for bodies big enough to take a moment.
    MediaProgress {
        url: String,
        done: u64,
        total: Option<u64>,
    },
    /// A [`Command::CancelDownload`] took effect: the download of `url` is stopped and its
    /// partial file is gone.
    FileCancelled {
        url: String,
    },
    /// `done` of `total` bytes (when the server said) of a [`Command::FetchVideo`] are on disk.
    VideoProgress {
        url: String,
        done: u64,
        total: Option<u64>,
    },
    /// The video asked for with [`Command::FetchVideo`] is on disk at `path` (a temporary
    /// file the UI deletes when it is done with it).
    VideoReady {
        url: String,
        path: String,
    },
    /// [`Command::FetchVideo`] failed (or the video is too big to play in the app).
    VideoFailed {
        url: String,
        reason: String,
    },
    /// The call is over. Adds a call line to `conv`. `call_id` is `None` when the call never
    /// started (for example [`Command::StartCall`] was refused).
    CallEnded {
        call_id: Option<u32>,
        conv: ConvId,
        peer: UserId,
        outgoing: bool,
        video: bool,
        outcome: CallOutcome,
        duration_s: u32,
        ts: Timestamp,
    },
    /// The members of group `conv` ([`Command::LoadGroupMembers`]). `profiles` are merged into
    /// the known profiles.
    GroupMembersLoaded {
        conv: ConvId,
        members: GroupMembers,
        profiles: Vec<Profile>,
    },
    /// The user's sticker packs ([`Command::LoadStickerPacks`]).
    StickerPacksLoaded(Vec<StickerPack>),
    /// The stickers of a pack ([`Command::LoadStickers`]).
    StickersLoaded {
        pack: u64,
        stickers: Vec<StickerInfo>,
    },
    /// Stickers found for `keyword` ([`Command::SearchStickers`]).
    StickerSearchLoaded {
        keyword: String,
        stickers: Vec<StickerInfo>,
    },
    /// A pack's name and size ([`Command::LoadStickerPackInfo`]).
    StickerPackLoaded(StickerPack),
    /// One sticker's detail ([`Command::LoadSticker`]): what a received sticker is drawn from.
    StickerLoaded(StickerInfo),
    /// The words stickers are suggested for while typing ([`Command::LoadSuggestKeywords`]);
    /// `max_words` is the most words a text may have.
    SuggestKeywordsLoaded {
        keywords: Vec<String>,
        max_words: u32,
    },
    /// The stickers suggested for `keyword` ([`Command::SuggestStickers`]).
    StickerSuggestionsLoaded {
        keyword: String,
        stickers: Vec<StickerInfo>,
    },
    /// The recently used stickers saved for this account, most recent first.
    RecentStickersLoaded(Vec<StickerInfo>),
    /// The favourite stickers saved on this computer.
    FavoriteStickersLoaded(Vec<StickerInfo>),
    /// The packs the sticker store offers ([`Command::LoadStickerStore`]).
    StickerStoreLoaded(Vec<StickerPack>),
    /// The user's quick messages ([`Command::LoadQuickMessages`]).
    QuickMessagesLoaded(Vec<QuickMessage>),
    /// A quick message was saved or deleted (or the attempt failed); the refreshed list comes as
    /// [`Self::QuickMessagesLoaded`] just before a success.
    QuickMessageChanged {
        op: crate::quick::QuickOp,
        error: Option<crate::quick::QuickError>,
    },
    /// The drafts stored for this account, when it signs in.
    DraftsLoaded(Vec<(ConvId, crate::drafts::StoredDraft)>),
    /// Stored drafts that could be opened only later (their key came late).
    DraftsRecovered(Vec<(ConvId, crate::drafts::StoredDraft)>),
    /// How what is kept on this device stands as to encryption.
    AtRest(AtRest),
    /// What is kept for writing ([`crate::writing`]), when the account signs in.
    WritingLoaded(Box<crate::writing::WritingData>),
    /// The answer to [`crate::Command::SaveWriting`].
    WritingSaved {
        seq: u64,
        ok: bool,
        /// When it was answered.
        at: Timestamp,
    },
    /// The stored recent searches ([`crate::recent_search`]).
    RecentSearchesLoaded(Vec<ConvId>),
    /// The stored search keywords (at sign-in).
    SearchWordsLoaded(crate::recent_search::SearchWords),
    /// A composer load failed; it is asked for again on the next request.
    ComposerLoadFailed {
        what: ComposerLoad,
        reason: String,
    },
    /// Upload progress and the bank list (`crate::attach`).
    Attach(AttachEvent),
    /// Polls, reminders and notes ([`crate::group_tools`]).
    GroupTools(ToolEvent),
    /// Roles, settings, join link and requests, leaving and disbanding ([`crate::group_admin`]).
    GroupAdmin(AdminEvent),
    /// Friend requests, blocking, birthdays and lookups ([`crate::contacts`]).
    Contacts(ContactsEvent),
    /// The card of a link typed in a composer ([`crate::link_preview`]).
    Link(crate::link_preview::LinkEvent),
    /// The GIF tab's lists ([`crate::gif`]).
    Gif(crate::gif::GifEvent),
    /// The answer to a [`Command::MyStickers`].
    MyStickersLoaded(Box<crate::my_stickers::MyStickers>),
    /// The account's own product catalogs ([`crate::catalog`]).
    Catalog(crate::catalog::CatalogEvent),
    /// The server's settings for important and urgent messages.
    UrgencyConfig(crate::urgency::UrgencyConfig),
    /// The privacy settings ([`crate::privacy`]).
    Privacy(crate::privacy::PrivacyEvent),
    /// The login password and two-step verification.
    Security(crate::account_security::SecurityEvent),
    /// A message was translated ([`crate::translate`]).
    Translate(crate::translate::TranslateEvent),
    /// What the server says about maintenance ([`crate::maintenance`]).
    Maintenance(crate::maintenance::Maintenance),
    /// The To-do board ([`crate::todo`]).
    Todo(crate::todo::TodoEvent),
    /// Disappearing messages ([`crate::vanish`]).
    Vanish(crate::vanish::VanishEvent),
    /// The gallery ([`crate::gallery`]).
    Gallery(crate::gallery::GalleryEvent),
    /// Where block sharing is on ([`crate::sharing`]).
    Sharing(crate::sharing::SharingEvent),
    /// The text of a voice message, or that it did not come ([`crate::voice_text`]).
    VoiceText {
        url: String,
        state: crate::voice_text::VoiceText,
    },
    /// The account's own profile and online mode ([`crate::my_profile`]).
    MyProfile(MyProfileEvent),
    /// Auto-reply rules.
    AutoReply(crate::auto_reply::AutoReplyEvent),
    /// A 1-1 chat is (`Some`) or is no longer (`None`) end-to-end encrypted ([`crate::e2ee`]).
    E2eeStatus {
        conv: ConvId,
        status: Option<crate::E2eeStatus>,
    },
    /// Which chats without an [`Self::E2eeStatus`] are now known not to be encrypted: 1-1
    /// chats (`peers`), groups (`groups`).
    E2eeListed {
        peers: bool,
        groups: bool,
    },
    /// A device of the contact in `conv` could not take an encrypted message: the user may
    /// turn encryption off for this chat ([`Command::DisableE2ee`]).
    E2eeDowngradeOffer {
        conv: ConvId,
    },
    /// These messages of encrypted chats came without encryption. Sent before the messages.
    Unencrypted {
        msgs: Vec<MsgId>,
    },
    /// Where setting this device up for encrypted chats stands ([`crate::e2ee`]).
    E2eeSetup(crate::e2ee::E2eeSetup),
    /// What `conv` has to tell about its encryption; empty when there is nothing any more.
    E2eeNotice {
        conv: ConvId,
        notice: crate::e2ee::SecurityNotice,
    },
    /// The phone-and-password login ([`crate::password_login`]).
    Password(crate::password_login::PasswordEvent),
    /// Zalo's emoji sheet is ready (from the cache or the web CDN). The UI draws emoji from it;
    /// until then, or if it never comes, emoji are drawn with fonts.
    EmojiSheetLoaded(EmojiSheetSource),
    /// A group was created from this client ([`Command::CreateGroup`]), or the account was
    /// added to a new group: it joins the chat list. `open` opens it (own creations).
    GroupCreated {
        conversation: Conversation,
        open: bool,
    },
    /// The first members of groups (names and pictures), for the avatar composite of groups
    /// without a picture. Groups the list does not have are ignored; a group's entry replaces
    /// what it had.
    GroupTopMembers(Vec<(ConvId, Vec<TopMember>)>),
    /// News for the chat list: labels, pins, tabs and marks changed here or elsewhere
    /// ([`crate::list_actions`]).
    List(crate::list_actions::ListEvent),
    /// The message `msg` of `conv` was deleted for this account only (here, confirmed, or on
    /// another device of the account): it leaves the log. Not a recall.
    MessageDeleted {
        conv: ConvId,
        msg: MsgId,
    },
    /// The answer of [`Command::Forward`]: where the message arrived and where it did not.
    Forwarded {
        sent: Vec<ConvId>,
        failed: Vec<(ConvId, String)>,
    },
    /// A forwarded photo or video arrived but its caption did not and will not go by itself:
    /// it is in the queue, so that a retry, also after a restart, sends the caption alone.
    CaptionFailed {
        reason: String,
    },
    /// A [`Command::Recall`] failed; `code` is Zalo's `error_code` when it sent one (211: the
    /// recipient's Zalo cannot recall).
    RecallFailed {
        conv: ConvId,
        code: Option<i64>,
        reason: String,
    },
    /// A [`Command::DeleteMessage`] failed; `reason` is shown to the user.
    DeleteFailed {
        conv: ConvId,
        msg: MsgId,
        reason: String,
    },
    /// The answer of [`Command::AddMembers`]: `added` joined group `conv`, `refused` could not
    /// be added (privacy settings, already members, blocked, ...).
    MembersAdded {
        conv: ConvId,
        added: Vec<UserId>,
        refused: Vec<crate::group_invite::Refusal>,
    },
    /// A message of `conv` arrived that could not be read; `raw` is it as it came, to be
    /// set aside ([`crate::State::take_rejected`]).
    MessageUnreadable {
        conv: ConvId,
        msg: MsgId,
        raw: String,
    },
    /// Phone lookups and invitations ([`crate::group_invite`]).
    Invite(crate::group_invite::InviteEvent),
}

zalo_redact::redacted_debug!(
    enum ClientEvent {
        SearchWordsLoaded,
        Sharing,
        QrReady,
        QrScanned,
        QrExpired,
        LoginFailed,
        SaveMark,
        LoggedOut,
        Accounts,
        AccountSwitched,
        AccountKept,
        SessionUnavailable,
        Connection,
        Outbox,
        OutboxTaken,
        OutboxRemoved,
        LocalIdChanged,
        OutboxNotSaved,
        OutboxOtherNotTold,
        ProfilesLoaded,
        GroupsListed,
        ConversationsLoaded,
        ConversationsDiscovered,
        HistoryLoaded,
        CloudPageLoaded,
        CloudSegmentsReset,
        MessageReceived,
        MessageUnreadable,
        SendAcked,
        SendFailed,
        ReactionChanged,
        ReactionFailed,
        PinsLoaded,
        PinAdded,
        PinRemoved,
        PinFailed,
        Receipt,
        Typing,
        TypingStopped,
        SeenBy,
        LastOnline,
        UnreadCleared,
        HistoryUnavailable,
        Terminated,
        SessionExpired,
        Error,
        CallStarted,
        CallIncoming,
        CallPhase,
        CallPeerMuted,
        CallPeerCamera,
        MediaLoaded,
        MediaFailed,
        MediaMoved,
        LocalPhoto,
        LocalHistoryLoaded,
        HistorySearched,
        HistoryEmptyBefore,
        HistoryLocated,
        MessageRecalled,
        NoticeUpdated,
        MessageRevealed,
        FileDownloaded,
        FileFailed,
        FileKept,
        FileKept,
        FilesOnDevice,
        FileProgress,
        MediaProgress,
        FileCancelled,
        VideoProgress,
        VideoReady,
        VideoFailed,
        CallEnded,
        GroupMembersLoaded,
        StickerPacksLoaded,
        StickersLoaded,
        StickerSearchLoaded,
        SuggestKeywordsLoaded,
        StickerSuggestionsLoaded,
        RecentStickersLoaded,
        FavoriteStickersLoaded,
        StickerStoreLoaded,
        QuickMessagesLoaded,
        QuickMessageChanged,
        DraftsLoaded,
        DraftsRecovered,
        AtRest,
        WritingLoaded,
        WritingSaved,
        RecentSearchesLoaded,
        ComposerLoadFailed,
        Contacts,
        UrgencyConfig,
        Maintenance,
        VoiceText,
        MyProfile,
        E2eeStatus,
        E2eeListed,
        E2eeDowngradeOffer,
        Unencrypted,
        E2eeNotice,
        E2eeSetup,
        EmojiSheetLoaded,
        GroupCreated,
        GroupTopMembers,
        MessageDeleted,
        Forwarded,
        CaptionFailed,
        RecallFailed,
        DeleteFailed,
        MembersAdded,
    },
    nested {
        Restored,
        LoggedIn,
        SyncProgress,
        CallUpdate,
        StickerPackLoaded,
        StickerLoaded,
        Attach,
        GroupTools,
        GroupAdmin,
        Link,
        Gif,
        MyStickersLoaded,
        Catalog,
        Privacy,
        Security,
        Translate,
        Todo,
        Vanish,
        Gallery,
        AutoReply,
        Password,
        List,
        Invite
    }
);
