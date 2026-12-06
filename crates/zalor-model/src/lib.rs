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

pub mod compose;
mod domain;
mod event;
mod ids;
mod state;
pub mod text;
mod window;

pub use compose::{
    ComposerData, ComposerLoad, GroupMembers, Mention, MentionKind, QuickMessage, Quote, RichText,
    StickerInfo, StickerPack, StyleKind, TextStyle,
};
pub use domain::format_duration;
pub use domain::{
    Account, Attachment, AttachmentKind, Call, CallOutcome, CallPhase, CallRecord, ConnectionState,
    Conversation, ConversationKind, DeliveryStatus, IncomingMessage, Message, MessageBody, Preview,
    Profile, QrImage, Reaction, Sticker, SyncPhase, SyncStatus,
};
pub use event::{ClientEvent, Command};
pub use ids::{ConvId, LocalId, MsgId, Timestamp, UserId};
pub use state::{HISTORY_PAGE, Media, QrLogin, QrPhase, Session, State};
pub use window::MessageWindow;

#[cfg(test)]
mod tests;
