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

mod account_security;
pub mod app_lock;
pub mod attach;
pub mod auto_reply;
pub mod busy;
pub mod call;
pub mod compose;
pub mod contacts;
mod content;
mod domain;
pub mod drafts;
pub mod e2ee;
pub mod emoji;
pub mod emoji_set;
mod event;
mod file_types;
pub mod gif;
pub mod group_admin;
pub mod group_create;
pub mod group_invite;
pub mod group_stats;
pub mod group_tools;
mod ids;
pub mod link_preview;
pub mod list_actions;
pub mod maintenance;
pub mod media_hub;
pub mod my_docs;
pub mod my_profile;
pub mod notices;
pub mod password_login;
mod pins;
pub mod privacy;
pub mod quick;
mod reactions;
pub mod recall;
pub mod recent_search;
#[cfg(test)]
mod redaction_tests;
pub mod retention;
pub mod search;
pub mod search_filter;
pub mod segments;
pub mod sharing;
pub mod starred;
mod state;
pub mod sticker;
pub mod storage;
pub mod template;
pub mod text;
pub mod todo;
pub mod transfer;
pub mod translate;
pub mod urgency;
pub mod vanish;
pub mod video;
pub mod viewer;
pub mod voice_text;
mod window;
pub mod zalo_icons;

pub use attach::{AttachCommand, AttachEvent, Bank, BankCard, MediaSource, OutgoingItem, Upload};
pub use auto_reply::{
    AutoReplies, AutoReplyCommand, AutoReplyEvent, ReplyRule, ReplyScope, RuleProblem,
};
pub use call::{
    CallCommand, CallLink, CallMember, CallMemberState, CallProblem, CallUpdate, GroupCall,
    MAX_GROUP_CALL_USERS, OngoingGroupCall, Redial, ScreenSource,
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
pub mod partial_quote;
pub use account_security::{Security, SecurityCommand, SecurityEvent, SecurityOutcome};
pub use content::{Album, ContactCard, LinkPreview, Location, Poll, ReplyQuote};
pub use domain::{
    Account, Attachment, AttachmentKind, Call, CallOutcome, CallPhase, CallRecord, ChatTab,
    ConnectionState, Conversation, ConversationKind, DeliveryStatus, IncomingMessage, ListEntry,
    Message, MessageBody, Preview, Profile, QrImage, SpecialChat, Sticker, SyncPhase, SyncStatus,
    TopMember,
};
pub use domain::{CALL_MARKER, RECALLED_TEXT, VANISHED_TEXT, format_duration, unsupported_text};
pub use drafts::StoredDraft;
pub use e2ee::E2eeStatus;
pub use emoji::EmojiSheet;
pub use event::{ClientEvent, Command};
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
pub use password_login::{
    PasswordCommand, PasswordEvent, PasswordForm, ResetStep, Secret, SecurityQuestion, SignIn,
};
pub use pins::{PinBoard, PinnedMessage};
pub use privacy::{Privacy, PrivacyCommand, PrivacyEvent, PrivacyKey};
pub use quick::{QuickError, QuickOp, QuickOutcome};
pub use reactions::Reactions;
pub use recent_search::SearchWords;
pub use segments::{CloudSegment, SegmentLog};
pub use state::ReactionLine;
pub use state::contacts::direct_conv_id;
pub use state::presence::{
    ACTIVE_MS, Activity, FILE_TTL_MS, LAST_ONLINE_REFRESH_MS, MAX_GROUP_SEEN_MEMBERS, OnlineStatus,
    ReceiptLabel, TYPING_SEND_EVERY_MS, TYPING_TTL_MS, Typer,
};
pub use state::{
    CachedMessages, HISTORY_PAGE, JumpTargets, MAX_CACHED_CONVERSATIONS, MAX_WINDOW_MESSAGES,
    Media, PickedPhoto, PickedVideo, QrLogin, QrPhase, ReceiptRoster, SNAPSHOT_VERSION, SearchHit,
    SendState, Session, Snapshot, State, VideoLoad, forwardable,
};
pub use sticker::StickerSource;
pub use template::{Template, TemplateButton, TemplateItem, TemplateKind};
pub mod card_action;
pub mod catalog;
pub mod links;
pub use card_action::{CardAction, QuickReply};
pub use catalog::{Catalog, CatalogCommand, CatalogEvent, Catalogs, Fetched, Product};
pub use sharing::SharingEvent;
pub use todo::{
    Assignee, LineKind, NewTask, NewTaskProblem, Schedule, Task, TaskCard, TaskDraft, TaskRepeat,
    TodoCommand, TodoEvent, TodoNotice, TodoState, TodoStatus, line_kind,
};
pub use transfer::{Transfer, human_size};
pub use urgency::{Urgency, UrgencyConfig, UrgencyRefused};
pub use vanish::{TtlChange, Vanish, VanishCommand, VanishEvent};
pub use video::{VideoFeed, VideoImage, VideoSource};
pub use viewer::ViewerPicture;
pub use window::MessageWindow;

#[cfg(test)]
mod group_admin_tests;
#[cfg(test)]
mod link_preview_tests;
#[cfg(test)]
mod list_tests;
#[cfg(test)]
mod msg_actions_tests;
#[cfg(test)]
mod recall_tests;
#[cfg(test)]
mod row_extras_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod top_members_tests;

#[cfg(test)]
mod contacts_tests;
pub use voice_text::VoiceText;
