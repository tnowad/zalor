//! The zalor app model.
//!
//! Plain data and a reducer, with no egui and no async runtime, so it builds and tests without a
//! display. The app keeps one [`State`], feeds it [`ClientEvent`]s with [`State::apply`] and
//! dispatches the [`Command`]s that the intent methods and `apply` return. Whether the open
//! conversation counts as read depends on [`State::set_attended`] (window shown and focused).
//!
//! This crate deliberately does not depend on `zalo-client`; the mapping from the client's
//! events to [`ClientEvent`] (and from [`Command`] to client calls) lives in the desktop app
//! (`apps/zalor/src/real`).

pub mod attach;
pub mod compose;
mod content;
mod domain;
mod event;
pub mod group_tools;
mod ids;
mod pins;
mod reactions;
mod state;
pub mod text;
mod window;

pub use attach::{AttachCommand, AttachEvent, Bank, BankCard, MediaSource, OutgoingItem, Upload};
pub use compose::{
    ComposerData, ComposerLoad, GroupMembers, Mention, MentionKind, QuickMessage, Quote, RichText,
    StickerInfo, StickerPack, StyleKind, TextStyle,
};
pub use content::{Album, ContactCard, LinkPreview, Location, Poll, ReplyQuote};
pub use domain::{
    Account, Attachment, AttachmentKind, Call, CallOutcome, CallPhase, CallRecord, ChatTab,
    ConnectionState, Conversation, ConversationKind, DeliveryStatus, IncomingMessage, ListEntry,
    Message, MessageBody, Preview, Profile, QrImage, Sticker, SyncPhase, SyncStatus,
};
pub use domain::{RECALLED_TEXT, format_duration, unsupported_text};
pub use event::{ClientEvent, Command};
pub use group_tools::{GroupTools, ToolCommand, ToolEvent};
pub use ids::{ConvId, LocalId, MsgId, Timestamp, UserId};
pub use pins::{PinBoard, PinnedMessage};
pub use reactions::Reactions;
pub use state::presence::{
    ACTIVE_MS, Activity, FILE_TTL_MS, LAST_ONLINE_REFRESH_MS, OnlineStatus, ReceiptLabel,
    TYPING_SEND_EVERY_MS, TYPING_TTL_MS, Typer,
};
pub use state::{HISTORY_PAGE, Media, PickedPhoto, QrLogin, QrPhase, Session, State};
pub use window::MessageWindow;

#[cfg(test)]
mod tests;
