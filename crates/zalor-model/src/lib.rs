//! The zalor app model.
//!
//! Plain data and a reducer, with no egui and no async runtime, so it builds and tests without a
//! display. The app keeps one [`State`], feeds it [`ClientEvent`]s with [`State::apply`] and
//! dispatches the [`Command`]s that the intent methods and `apply` return. Whether the open
//! conversation counts as read depends on [`State::set_attended`] (window shown and focused).
//!
//! This crate deliberately does not depend on `zalo-client`; the mapping from the client's
//! events to [`ClientEvent`] (and from [`Command`] to client calls) lives in the desktop app
//! (`crates/zalor-backend/src/real`).

// The guard of `state/guard.rs` catches a panic; a build that aborts instead would lose it
// without a word. The web build aborts, but it has no queue that sends a message again.
#[cfg(all(panic = "abort", not(target_arch = "wasm32")))]
compile_error!("zalor must be built with panic = \"unwind\" (see state/guard.rs)");

mod account;
pub mod call;
mod chat;
pub mod contacts;
mod domain;
mod event;
pub mod gallery;
mod group;
mod ids;
mod media;
mod message;
pub mod organizer;
pub mod origin;
pub mod planner;
mod state;
pub mod storage;
pub mod text;
pub mod todo;
mod window;

// The modules live in feature folders; each keeps its path at the crate root.
//
// Some small modules were folded into a neighbour. Their old paths stay, with only what they
// used to hold.
/// Working-time statistics, from [`auto_reply`].
/// A text that panics while it is applied, in tests.
#[cfg(any(test, feature = "panic-seam"))]
pub const PANIC_SEAM: &str = "zalor-test: panic here";

pub mod busy {
    pub use crate::chat::auto_reply::{BusyChat, BusyStats};
}
/// The buttons of an action card, from [`template`].
pub mod card_action {
    pub use crate::message::template::{CardAction, QuickReply};
}
/// What creating a group allows, from [`group_admin`].
pub mod group_create {
    pub use crate::group::admin::{INVALID_NAME_CHARS, MAX_NAME_CHARS, MIN_MEMBERS, NewGroup};
}
/// What disappearing messages keep from leaving a chat, from [`vanish`].
pub mod sharing {
    pub use crate::chat::vanish::{SharingEvent, protected};
}
/// The text of a voice message, from [`translate`].
pub mod voice_text {
    pub use crate::message::translate::VoiceText;
}
pub use account::app_lock;
pub use account::catalog;
pub use account::e2ee;
pub use account::maintenance;
pub use account::my_profile;
pub use account::password_login;
pub use account::privacy;
use account::security as account_security;
pub use chat::auto_reply;
pub use chat::drafts;
pub use chat::list_actions;
pub use chat::my_docs;
pub use chat::notices;
pub use chat::outbox;
pub use chat::recent_search;
pub use chat::search;
pub use chat::search_filter;
pub use chat::search_syntax;
pub use chat::search_text;
pub use chat::segments;
pub use chat::starred;
pub use chat::vanish;
pub use chat::writing;
pub use group::admin as group_admin;
pub use group::invite as group_invite;
pub use group::stats as group_stats;
pub use group::tools as group_tools;
pub use media::attach;
pub use media::emoji;
pub use media::emoji_set;
use media::file_types;
pub use media::gif;
pub use media::hub as media_hub;
pub use media::my_stickers;
pub use media::reaction_burst;
pub use media::retention;
pub use media::sticker;
pub use media::transfer;
pub use media::video;
pub use media::viewer;
pub use media::zalo_icons;
pub use message::compose;
use message::content;
pub use message::link_preview;
pub use message::links;
pub use message::partial_quote;
use message::pins;
pub use message::quick;
use message::reactions;
pub use message::recall;
pub use message::system_line;
pub use message::template;
pub use message::translate;
pub use message::urgency;
pub use state::GALLERY_MAX_ACT;
pub use state::SurfaceId;
pub use state::limit_held_media;
pub use state::{AccountsCommand, Leaving, RememberedAccount};

pub use account_security::{Security, SecurityCommand, SecurityEvent, SecurityOutcome};
pub use attach::{AttachCommand, AttachEvent, Bank, BankCard, MediaSource, OutgoingItem, Upload};
pub use auto_reply::{
    AutoReplies, AutoReplyCommand, AutoReplyEvent, ReplyRule, ReplyScope, RuleProblem,
};
pub use call::{
    CallCommand, CallLink, CallMember, CallMemberOutcome, CallMemberState, CallProblem, CallUpdate,
    GroupCall, MAX_GROUP_CALL_USERS, MemberOutcomes, OngoingGroupCall, Redial, ScreenSource,
};
pub use call::{CallFigures, CallNote, MAX_CALL_NOTE, MAX_CALL_NOTES, MAX_PEER_VOLUME};
pub use card_action::{CardAction, QuickReply};
pub use catalog::{
    Catalog, CatalogCommand, CatalogEvent, Catalogs, Fetched, Product, ProductDraft,
};
pub use compose::{
    ComposerData, ComposerLoad, GroupMembers, Mention, MentionKind, QuickMessage, Quote, RichText,
    StickerInfo, StickerPack, StyleKind, TextStyle,
};
pub use contacts::{
    Birthday, BirthdayEntry, BlockedUser, Contacts, ContactsCommand, ContactsEvent, Date, Details,
    FriendRequest, Gender, GroupInvitation, Lookup, OfficialInfo, PersonCard, Relation,
    RequestSource, Resolution, Suggestion,
};
pub use content::{Album, ContactCard, LinkPreview, Live, Location, Poll, ReplyQuote};
pub use domain::{
    Account, Attachment, AttachmentKind, Call, CallOutcome, CallPhase, CallRecord, ChatTab,
    ConnectionState, Conversation, ConversationKind, DeliveryStatus, IncomingMessage, ListEntry,
    Message, MessageBody, Preview, Profile, QrImage, SpecialChat, Sticker, SyncPhase, SyncStatus,
    TopMember,
};
pub use domain::{
    CALL_MARKER, PREVIEW_CHARS, RECALLED_TEXT, VANISHED_TEXT, format_duration, unsupported_text,
};
pub use drafts::{DraftImage, StoredDraft};
pub use e2ee::E2eeStatus;
pub use emoji::{EmojiSheet, EmojiSheetSource};
pub use event::{AfterSave, AtRest, ClientEvent, Command, SaveMark};
pub use gif::{GifCommand, GifEvent, GifItem, Gifs};
pub use group_admin::{AdminCommand, AdminEvent};
pub use group_create::NewGroup;
pub use group_tools::{GroupTools, ToolCommand, ToolEvent};
pub use ids::{ConvId, LocalId, MsgId, Timestamp, UserId};
pub use link_preview::{LinkCommand, LinkEvent, LinkPreviews, OutLink};
pub use list_actions::{
    HiddenPin, Label, LastRef, ListCommand, ListEvent, MUTE_FOREVER, MuteEntry, MuteUpdate,
    ReportReason, ReportState, StoredHit, is_valid_pin, pin_hash,
};
pub use my_profile::{AvatarCursor, AvatarHistory, OldAvatar};
pub use my_profile::{
    AvatarProblem, Crop, EditFailure, EditProblem, MyProfile, MyProfileCommand, MyProfileEvent,
    MyProfileState, ProfileEdit, UserMode,
};
pub use outbox::{OutboxCommand, OutboxEntry, OutboxRow, OutboxState};
pub use password_login::{
    PasswordCommand, PasswordEvent, PasswordForm, ResetStep, Secret, SecurityQuestion, SignIn,
};
pub use pins::{PinBoard, PinPicture, PinnedMessage, topic_pin, topic_pin_id};
pub use privacy::{Privacy, PrivacyCommand, PrivacyEvent, PrivacyKey};
pub use quick::{QuickError, QuickOp, QuickOutcome};
pub use reactions::{BurstSource, ReactionBurst, Reactions};
pub use recent_search::SearchWords;
pub use segments::{CloudSegment, SegmentLog};
pub use sharing::SharingEvent;
pub use state::CallDesk;
pub use state::DueSnooze;
pub use state::ReactionLine;
pub use state::catchup::{
    AwayDigest, CatchUpItem, CatchUpWhy, Summary, Tally, Waiting, WaitingList, chat_key,
    rules as catch_up_rules, waiting_key,
};
pub use state::contacts::direct_conv_id;
pub use state::presence::{
    ACTIVE_MS, Activity, FILE_TTL_MS, LAST_ONLINE_REFRESH_MS, MAX_GROUP_SEEN_MEMBERS, OnlineStatus,
    ReceiptLabel, TYPING_SEND_EVERY_MS, TYPING_TTL_MS, Typer,
};
pub use state::{AgendaItem, AgendaRef, AgendaUndo, PlannerDue};
pub use state::{
    CACHED_MESSAGES, CALL_LOG_LIMIT, CachedMessages, CallLogEntry, HISTORY_PAGE, HistoryOp,
    HistoryTarget, JumpTargets, LiveEnd, LocalPhoto, MAX_CACHED_CONVERSATIONS, MAX_WINDOW_MESSAGES,
    Media, PickedPhoto, PickedVideo, QrLogin, QrPhase, ReceiptRoster, Rejected, SNAPSHOT_VERSION,
    SearchHit, SendState, Session, Snapshot, State, VideoLoad, fold_live_updates, forwardable,
};
pub use state::{MAX_GONE, MAX_PHOTOS, PhotoGone, PhotoText};
pub use state::{local_voice_id, local_voice_url};
pub use sticker::StickerSource;
pub use template::{Template, TemplateButton, TemplateItem, TemplateKind};
pub use todo::{
    Assignee, LineKind, NewTask, NewTaskProblem, Schedule, Task, TaskCard, TaskDraft, TaskRepeat,
    TodoCommand, TodoEvent, TodoNotice, TodoState, TodoStatus, line_kind,
};
pub use transfer::{Transfer, human_size};
pub use urgency::{Urgency, UrgencyConfig, UrgencyRefused};
pub use vanish::{TtlChange, Vanish, VanishCommand, VanishEvent};
pub use video::{VideoFeed, VideoImage, VideoSource};
pub use viewer::ViewerPicture;
pub use voice_text::VoiceText;
pub use window::MessageWindow;

#[cfg(test)]
mod redaction_tests;
#[cfg(test)]
mod tests;
