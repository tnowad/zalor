//! What the model asks of the client.

use crate::attach::AttachCommand;
use crate::compose::{Quote, RichText, StickerInfo};
use crate::contacts::ContactsCommand;
use crate::group_admin::AdminCommand;
use crate::group_create::NewGroup;
use crate::group_tools::ToolCommand;
use crate::ids::{ConvId, LocalId, MsgId, UserId};
use crate::my_profile::MyProfileCommand;

/// Something the UI asks the client to do.
#[derive(Clone, PartialEq, Eq)]
pub enum Command {
    /// Request a new login QR code (also used to refresh an expired one).
    StartQrLogin,
    CancelQrLogin,
    Logout,
    /// Removes what the user imported of the signed-in account's history. Signing out keeps it
    /// (it may not be had again) unless this was asked for first; no answer.
    DeleteImportedHistory,
    /// After [`ClientEvent::SessionExpired`](crate::ClientEvent::SessionExpired): forget the stored session (the chat cache stays
    /// until another account signs in) and show a login QR code.
    LogInAgain,
    /// Switch between remembered accounts, add or remove one.
    Accounts(crate::AccountsCommand),
    LoadConversations,
    /// Read the group list again if it was not read lately: something cached of a group is to
    /// be checked against it. Answered by [`ClientEvent::GroupsListed`](crate::ClientEvent::GroupsListed).
    CheckGroups,
    /// Load a page of history older than `before` (the newest page when `None`).
    LoadHistory {
        conv: ConvId,
        before: Option<MsgId>,
        limit: u32,
    },
    /// The page before `before` of a group, of messages that were let go of to save memory:
    /// read from the history on this device, no older than `down_to`. The server is asked
    /// only when that has none.
    LoadTrimmedHistory {
        conv: ConvId,
        before: MsgId,
        down_to: crate::Timestamp,
        limit: u32,
    },
    /// What the user did with a queued message ([`crate::outbox`]).
    Outbox(crate::outbox::OutboxCommand),
    /// Load what the history on this device holds from `target` up to `before` (a jump).
    LoadHistoryUntil {
        conv: ConvId,
        target: crate::HistoryTarget,
        before: Option<MsgId>,
    },
    /// Find the messages of `conv` in the history on this device that match.
    SearchHistory {
        conv: ConvId,
        query: String,
        filter: crate::search_filter::Filter,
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
    /// Load the members of group `conv` (answer: [`ClientEvent::GroupMembersLoaded`](crate::ClientEvent::GroupMembersLoaded)).
    LoadGroupMembers {
        conv: ConvId,
    },
    /// Load the user's sticker packs (answer: [`ClientEvent::StickerPacksLoaded`](crate::ClientEvent::StickerPacksLoaded)).
    LoadStickerPacks,
    /// Save the favourite stickers on this computer.
    SetFavoriteStickers(Vec<StickerInfo>),
    /// Load the sticker store's packs (answer: [`ClientEvent::StickerStoreLoaded`](crate::ClientEvent::StickerStoreLoaded)).
    LoadStickerStore,
    /// Add, remove or move one of the account's sticker packs (answer: the new list as
    /// [`ClientEvent::StickerPacksLoaded`](crate::ClientEvent::StickerPacksLoaded)).
    EditStickerPacks(crate::sticker::PackEdit),
    /// Load the stickers of `pack` (answer: [`ClientEvent::StickersLoaded`](crate::ClientEvent::StickersLoaded)).
    LoadStickers {
        pack: u64,
    },
    /// Search stickers by keyword (answer: [`ClientEvent::StickerSearchLoaded`](crate::ClientEvent::StickerSearchLoaded)).
    SearchStickers {
        keyword: String,
    },
    /// Load a pack's name and size (answer: [`ClientEvent::StickerPackLoaded`](crate::ClientEvent::StickerPackLoaded)).
    LoadStickerPackInfo {
        id: u64,
    },
    /// Load one sticker's detail (answer: [`ClientEvent::StickerLoaded`](crate::ClientEvent::StickerLoaded)).
    LoadSticker {
        cate_id: u64,
        id: u64,
    },
    /// Load the words stickers are suggested for (answer: [`ClientEvent::SuggestKeywordsLoaded`](crate::ClientEvent::SuggestKeywordsLoaded)).
    LoadSuggestKeywords,
    /// Stickers suggested for a typed keyword (answer: [`ClientEvent::StickerSuggestionsLoaded`](crate::ClientEvent::StickerSuggestionsLoaded)).
    SuggestStickers {
        keyword: String,
    },
    /// Load the user's quick messages (answer: [`ClientEvent::QuickMessagesLoaded`](crate::ClientEvent::QuickMessagesLoaded)).
    LoadQuickMessages,
    /// Create (`id` is `None`) or edit a quick message (answer: [`ClientEvent::QuickMessageChanged`](crate::ClientEvent::QuickMessageChanged)).
    SaveQuickMessage {
        id: Option<u64>,
        keyword: String,
        text: String,
    },
    /// Delete a quick message (answer: [`ClientEvent::QuickMessageChanged`](crate::ClientEvent::QuickMessageChanged)).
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
    /// Forget the older draft kept beside `conv`'s ([`crate::drafts::StoredDraft::older`]); no
    /// answer.
    DropOlderDraft {
        conv: ConvId,
    },
    /// Persist what is kept for writing ([`crate::writing`]); answered by
    /// [`crate::ClientEvent::WritingSaved`].
    SaveWriting {
        data: Box<crate::writing::WritingData>,
        /// Told back by [`crate::ClientEvent::WritingSaved`].
        seq: u64,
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
    /// Load the pinned messages of `conv` ([`ClientEvent::PinsLoaded`](crate::ClientEvent::PinsLoaded)).
    /// Moves the pinned message `msg` of group `conv` above the other pins, for everyone.
    /// Answered with [`ClientEvent::PinAdded`](crate::ClientEvent::PinAdded) or [`ClientEvent::PinFailed`](crate::ClientEvent::PinFailed).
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
    /// Look up when `user` was last active; the answer is [`ClientEvent::LastOnline`](crate::ClientEvent::LastOnline).
    LoadLastOnline {
        user: UserId,
    },
    /// Download the picture at `url` (with the session's cookies) and answer with
    /// [`ClientEvent::MediaLoaded`](crate::ClientEvent::MediaLoaded) or [`ClientEvent::MediaFailed`](crate::ClientEvent::MediaFailed).
    FetchMedia {
        url: String,
    },
    /// A photo's bytes from what is on this device already, for reading its words: the first of
    /// `urls` (the full picture first, a thumbnail last) the media cache holds. Nothing is
    /// fetched. Answered with [`ClientEvent::LocalPhoto`](crate::ClientEvent::LocalPhoto).
    ReadLocalPhoto {
        urls: Vec<String>,
    },
    /// The user asked for what `url` sends on to another site
    /// ([`ClientEvent::MediaMoved`](crate::ClientEvent::MediaMoved)): later fetches of it
    /// follow.
    FollowRedirect {
        url: String,
    },
    /// Download `url` (a video, voice message or file) to a temporary file and open it with the
    /// system's default app. Answered with [`ClientEvent::FileDownloaded`](crate::ClientEvent::FileDownloaded) or
    /// [`ClientEvent::FileFailed`](crate::ClientEvent::FileFailed).
    OpenFile {
        url: String,
        name: String,
    },
    /// Download the video at `url` to a temporary file for the in-app player, reporting
    /// [`ClientEvent::VideoProgress`](crate::ClientEvent::VideoProgress) and ending with [`ClientEvent::VideoReady`](crate::ClientEvent::VideoReady) or
    /// [`ClientEvent::VideoFailed`](crate::ClientEvent::VideoFailed). Videos over the player's size cap fail with a reason that
    /// tells the user to open them in the system's player.
    FetchVideo {
        url: String,
    },
    /// Download the file at `url` to where opened files are kept, without opening it or
    /// saying so (the export's "download the rest"). Ends with
    /// [`ClientEvent::FileKept`](crate::ClientEvent::FileKept).
    KeepFile {
        url: String,
        name: String,
    },
    /// Download `url` into the user's downloads folder as `name` (made unique).
    SaveFile {
        url: String,
        name: String,
    },
    /// Stop the [`Command::OpenFile`], [`Command::SaveFile`] or [`Command::FetchVideo`] download
    /// of `url` and delete what arrived. Answered with [`ClientEvent::FileCancelled`](crate::ClientEvent::FileCancelled).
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
    /// Own stickers, GIF favourites and the like, kept on this device.
    MyStickers(crate::my_stickers::MyStickersCommand),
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
    /// The gallery ([`crate::gallery`]).
    Gallery(crate::gallery::GalleryCommand),
    /// Turn end-to-end encryption off with a contact ([`ClientEvent::E2eeDowngradeOffer`](crate::ClientEvent::E2eeDowngradeOffer)).
    DisableE2ee(ConvId),
    /// Set this device up for encrypted chats, or ask the phone again; send it through
    /// [`crate::State::start_e2ee_setup`], only after the user confirmed.
    E2eeSetup(crate::e2ee::SetupCommand),
    /// Close the encryption notice of a chat ([`ClientEvent::E2eeNotice`](crate::ClientEvent::E2eeNotice)):
    /// with `off` (it said encryption was turned off), sends go without it from now on.
    AcknowledgeSecurity {
        conv: ConvId,
        off: bool,
    },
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
    /// [`ClientEvent::GroupCreated`](crate::ClientEvent::GroupCreated) or [`ClientEvent::Error`](crate::ClientEvent::Error).
    CreateGroup(NewGroup),
    /// A chat-list action: pin, mark unread, archive, hide, delete, labels
    /// ([`crate::list_actions`]).
    List(crate::list_actions::ListCommand),
    /// Forward message `msg` of `conv` to each conversation of `targets`, then send `note` (if
    /// any) as a text message to each. Answered with [`ClientEvent::Forwarded`](crate::ClientEvent::Forwarded).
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
    /// [`ClientEvent::Forwarded`](crate::ClientEvent::Forwarded).
    ForwardMany {
        conv: ConvId,
        msgs: Vec<MsgId>,
        targets: Vec<ConvId>,
        note: Option<String>,
        drop_caption: bool,
    },
    /// Recall (delete for everyone) the own messages `msgs` of `conv`: one message goes
    /// through `undo`, several through `multi_undo`. Each one that worked is answered with
    /// [`ClientEvent::MessageRecalled`](crate::ClientEvent::MessageRecalled), a failure with [`ClientEvent::RecallFailed`](crate::ClientEvent::RecallFailed).
    Recall {
        conv: ConvId,
        msgs: Vec<MsgId>,
    },
    /// Delete message `msg` of `conv`. `only_me` removes it for this account only ("delete for
    /// me", answered with [`ClientEvent::MessageDeleted`](crate::ClientEvent::MessageDeleted)); otherwise a group admin deletes
    /// another member's message for everyone (a recall is a separate action), answered with
    /// [`ClientEvent::MessageRecalled`](crate::ClientEvent::MessageRecalled). A failure is [`ClientEvent::DeleteFailed`](crate::ClientEvent::DeleteFailed).
    DeleteMessage {
        conv: ConvId,
        msg: MsgId,
        only_me: bool,
    },
    /// Add `users` to group `conv`. Answered with [`ClientEvent::MembersAdded`](crate::ClientEvent::MembersAdded) or
    /// [`ClientEvent::Error`](crate::ClientEvent::Error).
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
        DeleteImportedHistory,
        LogInAgain,
        Accounts,
        LoadConversations,
        CheckGroups,
        LoadHistory,
        LoadTrimmedHistory,
        LoadHistoryUntil,
        SearchHistory,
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
        DropOlderDraft,
        SaveWriting,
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
        ReadLocalPhoto,
        FollowRedirect,
        OpenFile,
        FetchVideo,
        KeepFile,
        SaveFile,
        CancelDownload,
        Attach,
        Vanish,
        Gallery,
        DisableE2ee,
        AcknowledgeSecurity,
        E2eeSetup,
        VoiceToText,
        Forward,
        ForwardMany,
        Recall,
        DeleteMessage,
        AddMembers,
        Outbox,
        Shutdown,
    },
    nested {
        GroupTools,
        GroupAdmin,
        Contacts,
        Link,
        Gif,
        MyStickers,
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
