//! What flows between the client and the UI.

use crate::attach::{AttachCommand, AttachEvent};
use crate::compose::{
    ComposerLoad, GroupMembers, QuickMessage, Quote, RichText, StickerInfo, StickerPack,
};
use crate::contacts::{ContactsCommand, ContactsEvent};
use crate::domain::{
    Account, CallOutcome, CallPhase, ConnectionState, Conversation, IncomingMessage, Profile,
    QrImage, SyncStatus, TopMember,
};
use crate::emoji::EmojiSheet;
use crate::group_admin::{AdminCommand, AdminEvent};
use crate::group_create::NewGroup;
use crate::group_tools::{ToolCommand, ToolEvent};
use crate::ids::{ConvId, LocalId, MsgId, Timestamp, UserId};
use crate::my_profile::{MyProfileCommand, MyProfileEvent};
use crate::pins::PinnedMessage;
use crate::state::presence::Activity;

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
    LoginFailed {
        reason: String,
    },
    /// What the last run knew, read from disk before any network call: the account, chat list,
    /// names and the latest messages of the conversations that were open. Merged under whatever
    /// the network brings later. Ignored once signed in as another account.
    Restored(Box<crate::state::Snapshot>),
    LoggedIn(Account),
    LoggedOut {
        reason: Option<String>,
    },
    Connection(ConnectionState),
    ProfilesLoaded(Vec<Profile>),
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
    /// [`Command::FetchMedia`] failed. The model does not ask for `url` again this session.
    MediaFailed {
        url: String,
        reason: String,
    },
    /// The sender recalled `msg`: its content is replaced by the recall notice.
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
    /// A device of the contact in `conv` could not take an encrypted message: the user may
    /// turn encryption off for this chat ([`Command::DisableE2ee`]).
    E2eeDowngradeOffer {
        conv: ConvId,
    },
    /// The phone-and-password login ([`crate::password_login`]).
    Password(crate::password_login::PasswordEvent),
    /// Zalo's emoji sheet is ready (from the cache or the web CDN). The UI draws emoji from it;
    /// until then, or if it never comes, emoji are drawn with fonts.
    EmojiSheetLoaded(EmojiSheet),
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
        LoggedOut,
        Connection,
        ProfilesLoaded,
        ConversationsLoaded,
        ConversationsDiscovered,
        HistoryLoaded,
        CloudPageLoaded,
        CloudSegmentsReset,
        MessageReceived,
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
        MessageRecalled,
        NoticeUpdated,
        FileDownloaded,
        FileFailed,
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
        RecentSearchesLoaded,
        ComposerLoadFailed,
        Contacts,
        UrgencyConfig,
        Maintenance,
        VoiceText,
        MyProfile,
        E2eeStatus,
        E2eeDowngradeOffer,
        EmojiSheetLoaded,
        GroupCreated,
        GroupTopMembers,
        MessageDeleted,
        Forwarded,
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
        Catalog,
        Privacy,
        Security,
        Translate,
        Todo,
        Vanish,
        AutoReply,
        Password,
        List,
        Invite
    }
);

/// Something the UI asks the client to do.
#[derive(Clone, PartialEq, Eq)]
pub enum Command {
    /// Request a new login QR code (also used to refresh an expired one).
    StartQrLogin,
    CancelQrLogin,
    Logout,
    /// After [`ClientEvent::SessionExpired`]: forget the stored session (the chat cache stays
    /// until another account signs in) and show a login QR code.
    LogInAgain,
    LoadConversations,
    /// Load a page of history older than `before` (the newest page when `None`).
    LoadHistory {
        conv: ConvId,
        before: Option<MsgId>,
        limit: u32,
    },
    SendText {
        conv: ConvId,
        local_id: LocalId,
        text: String,
    },
    /// Send text with styles or mentions, or a reply (`quote`). Plain text without a quote goes
    /// as [`Command::SendText`].
    SendRich {
        conv: ConvId,
        local_id: LocalId,
        text: RichText,
        quote: Option<Quote>,
    },
    /// Send a text marked important or urgent ([`crate::urgency`]).
    SendUrgent {
        conv: ConvId,
        local_id: LocalId,
        text: RichText,
        quote: Option<Quote>,
        urgency: crate::urgency::Urgency,
    },
    /// Send a catalogue sticker.
    SendSticker {
        conv: ConvId,
        local_id: LocalId,
        sticker: StickerInfo,
        source: crate::sticker::StickerSource,
    },
    /// Load the members of group `conv` (answer: [`ClientEvent::GroupMembersLoaded`]).
    LoadGroupMembers {
        conv: ConvId,
    },
    /// Load the user's sticker packs (answer: [`ClientEvent::StickerPacksLoaded`]).
    LoadStickerPacks,
    /// Save the favourite stickers on this computer.
    SetFavoriteStickers(Vec<StickerInfo>),
    /// Load the sticker store's packs (answer: [`ClientEvent::StickerStoreLoaded`]).
    LoadStickerStore,
    /// Add, remove or move one of the account's sticker packs (answer: the new list as
    /// [`ClientEvent::StickerPacksLoaded`]).
    EditStickerPacks(crate::sticker::PackEdit),
    /// Load the stickers of `pack` (answer: [`ClientEvent::StickersLoaded`]).
    LoadStickers {
        pack: u64,
    },
    /// Search stickers by keyword (answer: [`ClientEvent::StickerSearchLoaded`]).
    SearchStickers {
        keyword: String,
    },
    /// Load a pack's name and size (answer: [`ClientEvent::StickerPackLoaded`]).
    LoadStickerPackInfo {
        id: u64,
    },
    /// Load one sticker's detail (answer: [`ClientEvent::StickerLoaded`]).
    LoadSticker {
        cate_id: u64,
        id: u64,
    },
    /// Load the words stickers are suggested for (answer: [`ClientEvent::SuggestKeywordsLoaded`]).
    LoadSuggestKeywords,
    /// Stickers suggested for a typed keyword (answer: [`ClientEvent::StickerSuggestionsLoaded`]).
    SuggestStickers {
        keyword: String,
    },
    /// Load the user's quick messages (answer: [`ClientEvent::QuickMessagesLoaded`]).
    LoadQuickMessages,
    /// Create (`id` is `None`) or edit a quick message (answer: [`ClientEvent::QuickMessageChanged`]).
    SaveQuickMessage {
        id: Option<u64>,
        keyword: String,
        text: String,
    },
    /// Delete a quick message (answer: [`ClientEvent::QuickMessageChanged`]).
    DeleteQuickMessage {
        id: u64,
    },
    /// Persist the recent searches, newest first; no answer.
    SaveRecentSearches(Vec<ConvId>),
    /// Persist the search keywords; no answer.
    SaveSearchWords(crate::recent_search::SearchWords),
    /// Persist (or with `None` delete) the unsent text of `conv`; no answer.
    SaveDraft {
        conv: ConvId,
        draft: Option<crate::drafts::StoredDraft>,
    },
    MarkRead {
        conv: ConvId,
        up_to: MsgId,
    },
    /// React to `msg` once more with `emoji`, or take all the own reactions back (`None`).
    /// The model already shows the change; a failure answers with `ReactionFailed`.
    React {
        conv: ConvId,
        msg: MsgId,
        emoji: Option<String>,
    },
    /// Load the pinned messages of `conv` ([`ClientEvent::PinsLoaded`]).
    /// Moves the pinned message `msg` of group `conv` above the other pins, for everyone.
    /// Answered with [`ClientEvent::PinAdded`] or [`ClientEvent::PinFailed`].
    PinToTop {
        conv: ConvId,
        msg: MsgId,
    },
    LoadPins {
        conv: ConvId,
    },
    /// Pin the message `msg` of `conv` (answered with `PinAdded` or `PinFailed`).
    Pin {
        conv: ConvId,
        msg: MsgId,
    },
    /// Unpin the message `msg` of `conv` (answered with `PinRemoved` or `PinFailed`).
    Unpin {
        conv: ConvId,
        msg: MsgId,
    },
    /// Copy the message history from the phone (Zalo's "sync messages"). The phone asks the user
    /// to confirm.
    SyncFromPhone,
    /// Stop a running sync.
    CancelSync,
    /// Call `peer` (1-1, voice unless `video`).
    StartCall {
        conv: ConvId,
        peer: UserId,
        video: bool,
    },
    /// Pick up the ringing incoming call.
    AnswerCall,
    /// Decline the ringing incoming call.
    DeclineCall,
    /// End the running call (cancels an outgoing one that has not been answered).
    HangUpCall,
    SetCallMuted {
        muted: bool,
    },
    /// Turns our camera on or off in a video call. Sent before [`Command::AnswerCall`], it
    /// answers a video call without the camera.
    SetCallCamera {
        on: bool,
    },
    /// Group calls and screen sharing.
    Call(crate::call::CallCommand),
    /// Reconnect to Zalo now: skip the wait before the next retry, or take the realtime
    /// connection back after it stopped (another Zalo Web/PC session took it over).
    Reconnect,
    /// The machine woke from sleep or its network came back: a connection that is running (up,
    /// or waiting to retry) reconnects at once instead of waiting for a ping to time out or for
    /// its retry timer. Unlike [`Command::Reconnect`], a connection that stopped (taken over by
    /// another session) stays stopped.
    NetworkChanged,
    /// Tell the others that the account is typing in `conv` (already throttled by
    /// [`crate::State::typing_input`]).
    SendTyping {
        conv: ConvId,
    },
    /// Look up when `user` was last active; the answer is [`ClientEvent::LastOnline`].
    LoadLastOnline {
        user: UserId,
    },
    /// Download the picture at `url` (with the session's cookies) and answer with
    /// [`ClientEvent::MediaLoaded`] or [`ClientEvent::MediaFailed`].
    FetchMedia {
        url: String,
    },
    /// Download `url` (a video, voice message or file) to a temporary file and open it with the
    /// system's default app. Answered with [`ClientEvent::FileDownloaded`] or
    /// [`ClientEvent::FileFailed`].
    OpenFile {
        url: String,
        name: String,
    },
    /// Download the video at `url` to a temporary file for the in-app player, reporting
    /// [`ClientEvent::VideoProgress`] and ending with [`ClientEvent::VideoReady`] or
    /// [`ClientEvent::VideoFailed`]. Videos over the player's size cap fail with a reason that
    /// tells the user to open them in the system's player.
    FetchVideo {
        url: String,
    },
    /// Download `url` into the user's downloads folder as `name` (made unique).
    SaveFile {
        url: String,
        name: String,
    },
    /// Stop the [`Command::OpenFile`], [`Command::SaveFile`] or [`Command::FetchVideo`] download
    /// of `url` and delete what arrived. Answered with [`ClientEvent::FileCancelled`].
    CancelDownload {
        url: String,
    },
    /// Photos, files, contact and bank cards (`crate::attach`).
    Attach(AttachCommand),
    /// Polls, reminders and notes ([`crate::group_tools`]).
    GroupTools(ToolCommand),
    /// Group administration ([`crate::group_admin`]); send it through
    /// [`crate::State::admin_command`], which checks the account's role first.
    GroupAdmin(AdminCommand),
    /// Friend requests, blocking, lookups and profiles ([`crate::contacts`]).
    Contacts(ContactsCommand),
    /// Fetch a link's card or send a link message ([`crate::link_preview`]).
    Link(crate::link_preview::LinkCommand),
    /// Load a page of GIFs or send one ([`crate::gif`]).
    Gif(crate::gif::GifCommand),
    /// Read the account's own product catalogs ([`crate::catalog`]).
    Catalog(crate::catalog::CatalogCommand),
    /// Read or change a privacy setting ([`crate::privacy`]); send it through
    /// [`crate::State::set_privacy`].
    Privacy(crate::privacy::PrivacyCommand),
    Security(crate::account_security::SecurityCommand),
    /// Translate a message ([`crate::translate`]); send it through [`crate::State::translate`].
    Translate(crate::translate::TranslateCommand),
    /// Read or change the To-do board ([`crate::todo`]); send it through the `State` methods
    /// (`request_todos`, `create_task`, `set_task_status`, ...).
    Todo(crate::todo::TodoCommand),
    /// Read or set the disappearing-message time ([`crate::vanish`]); send a change through
    /// [`crate::State::set_conv_ttl`].
    Vanish(crate::vanish::VanishCommand),
    /// Turn end-to-end encryption off with a contact ([`ClientEvent::E2eeDowngradeOffer`]).
    DisableE2ee(ConvId),
    /// Sign in with a phone number and password ([`crate::password_login`]).
    Password(crate::password_login::PasswordCommand),
    /// Convert the voice message at `url` to text; send it through
    /// [`crate::State::request_voice_text`].
    VoiceToText {
        url: String,
    },
    /// Edit the account's own profile, picture or online mode ([`crate::my_profile`]); send it
    /// through [`crate::State::update_my_profile`] and friends.
    MyProfile(MyProfileCommand),
    /// Auto-reply rules.
    AutoReply(crate::auto_reply::AutoReplyCommand),
    /// Create a group (the chat list's "New group"). Answered with
    /// [`ClientEvent::GroupCreated`] or [`ClientEvent::Error`].
    CreateGroup(NewGroup),
    /// A chat-list action: pin, mark unread, archive, hide, delete, labels
    /// ([`crate::list_actions`]).
    List(crate::list_actions::ListCommand),
    /// Forward message `msg` of `conv` to each conversation of `targets`, then send `note` (if
    /// any) as a text message to each. Answered with [`ClientEvent::Forwarded`].
    /// `drop_caption` sends a photo or video without its caption.
    Forward {
        conv: ConvId,
        msg: MsgId,
        targets: Vec<ConvId>,
        note: Option<String>,
        drop_caption: bool,
    },
    /// Forward the messages `msgs` of `conv` (oldest first) to each conversation of
    /// `targets`, one forward per message, then send `note` once to each. Answered with
    /// [`ClientEvent::Forwarded`].
    ForwardMany {
        conv: ConvId,
        msgs: Vec<MsgId>,
        targets: Vec<ConvId>,
        note: Option<String>,
        drop_caption: bool,
    },
    /// Recall (delete for everyone) the own messages `msgs` of `conv`: one message goes
    /// through `undo`, several through `multi_undo`. Each one that worked is answered with
    /// [`ClientEvent::MessageRecalled`], a failure with [`ClientEvent::RecallFailed`].
    Recall {
        conv: ConvId,
        msgs: Vec<MsgId>,
    },
    /// Delete message `msg` of `conv`. `only_me` removes it for this account only ("delete for
    /// me", answered with [`ClientEvent::MessageDeleted`]); otherwise a group admin deletes
    /// another member's message for everyone (a recall is a separate action), answered with
    /// [`ClientEvent::MessageRecalled`]. A failure is [`ClientEvent::DeleteFailed`].
    DeleteMessage {
        conv: ConvId,
        msg: MsgId,
        only_me: bool,
    },
    /// Add `users` to group `conv`. Answered with [`ClientEvent::MembersAdded`] or
    /// [`ClientEvent::Error`].
    AddMembers {
        conv: ConvId,
        users: Vec<UserId>,
    },
    Invite(crate::group_invite::InviteCommand),
    /// The app is closing.
    Shutdown,
}

zalo_redact::redacted_debug!(
    enum Command {
        SaveSearchWords,
        StartQrLogin,
        CancelQrLogin,
        Logout,
        LogInAgain,
        LoadConversations,
        LoadHistory,
        SendText,
        SendRich,
        SendUrgent,
        SendSticker,
        LoadGroupMembers,
        LoadStickerPacks,
        SetFavoriteStickers,
        LoadStickerStore,
        EditStickerPacks,
        LoadStickers,
        SearchStickers,
        LoadStickerPackInfo,
        LoadSticker,
        LoadSuggestKeywords,
        SuggestStickers,
        LoadQuickMessages,
        SaveQuickMessage,
        DeleteQuickMessage,
        SaveRecentSearches,
        SaveDraft,
        MarkRead,
        React,
        PinToTop,
        LoadPins,
        Pin,
        Unpin,
        SyncFromPhone,
        CancelSync,
        StartCall,
        AnswerCall,
        DeclineCall,
        HangUpCall,
        SetCallMuted,
        SetCallCamera,
        Call,
        Reconnect,
        NetworkChanged,
        SendTyping,
        LoadLastOnline,
        FetchMedia,
        OpenFile,
        FetchVideo,
        SaveFile,
        CancelDownload,
        Attach,
        Vanish,
        DisableE2ee,
        VoiceToText,
        Forward,
        ForwardMany,
        Recall,
        DeleteMessage,
        AddMembers,
        Shutdown,
    },
    nested {
        GroupTools,
        GroupAdmin,
        Contacts,
        Link,
        Gif,
        Catalog,
        Privacy,
        Security,
        Translate,
        Todo,
        Password,
        MyProfile,
        AutoReply,
        CreateGroup,
        List,
        Invite
    }
);
