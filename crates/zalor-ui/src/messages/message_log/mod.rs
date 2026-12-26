//! `MessageLog`: the virtualised, bottom-pinned message list laid out
//! after the official client's message view (docs/ui-message-view.md).
//!
//! - Built on `ScrollArea::vertical().stick_to_bottom(true).show_viewport(..)`; only rows that
//!   intersect the viewport are laid out and painted. The view follows new messages only while it
//!   is at the bottom (or the new message is the user's own).
//! - Row heights are cached by [`HeightKey`] and summed into a [`Geometry`]. Each row's height
//!   includes its separator and the space under it (4 px before the same sender, 8 px before
//!   another, 16 px around system lines), so the geometry gap is zero. The per-row data
//!   ([`Rows`]) is rebuilt only when the conversation's messages or the log's width change, so an
//!   idle frame does no work per message.
//! - Rows are measured lazily: newest first, within a time budget per frame, and always the
//!   visible ones; the rest use an estimate until then. Opening a long history or resizing the
//!   window therefore never lays out thousands of rows in one frame.
//! - When older history is prepended, the row at the top of the viewport is kept in place
//!   ([`Anchor`]), so the view does not jump.
//! - Messages form blocks (one sender, no 30-minute pause, one day). The first incoming row of a
//!   block gets the sender's avatar and, in groups, the name; the last shows the time. Date
//!   separators and time separators after a long pause are pills; the newest outgoing message
//!   gets a delivery-status pill.
//! - Text, files and cards sit in shadowed bubbles; pictures, albums, videos and stickers stand
//!   alone with their time under them.
//! - Reactions ([`crate::reactions`]) are a chip on the bubble's bottom edge (a click lists who
//!   reacted) beside the react button, which shows on hover and on the newest message from
//!   someone else. Hovering a bubble shows round reply and "more" buttons beside it; the
//!   right-click menu offers the same palette, Pin/Unpin, Reply and Copy.
//! - [`MessageLog::jump_to`] scrolls to a message and highlights it (pinned messages).
//! - Links in text are clickable.
//! - Asks for older history when the viewport nears the top.

mod blocks;
mod bubble;
mod file_card;
mod frame;
mod guard;
mod header;
mod hover;
mod layout;
mod menu;
#[cfg(test)]
mod menu_tests;
mod metrics;
mod notice;
mod paint;
mod picture;
mod rows;
mod scroll;
mod swipe_reply;
#[cfg(test)]
pub(crate) mod tests;
mod text;
#[cfg(test)]
mod touch_tests;

use crate::group_tools::cards::PollAction;
use crate::log_extras::Highlight;
use crate::log_geometry::Anchor;
#[cfg(test)]
use chrono::NaiveDate;
use rows::HeightKey;
use rows::Rows;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use zalor_model::ConvId;
use zalor_model::LocalId;
use zalor_model::group_tools::PollId;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use menu::file_icon;
pub(crate) use metrics::FILE_CARD_WIDTH;
pub(crate) use text::{find_links, link_url};

/// What the user asked for while the log was shown.
#[derive(Clone, PartialEq, Eq)]
pub enum LogAction {
    LoadOlder,
    /// Load from the server what may be missing before the message with this row id.
    LoadGap(u64),
    Retry(LocalId),
    /// React to the message with this row id once more with `emoji`, or (`None`) take all the
    /// own reactions on it back.
    React {
        uid: u64,
        emoji: Option<String>,
    },
    /// Show who reacted to the message with this row id.
    ShowReactions(u64),
    /// Mentions of the account (row ids) and reactions on its messages came into view.
    Seen {
        mentions: Vec<u64>,
        reactions: Vec<zalor_model::MsgId>,
    },
    /// Translate the message with this row id ([`crate::translate_ui`]).
    Translate(u64),
    /// Pin (`true`) or unpin the message with this row id.
    SetPinned {
        uid: u64,
        pin: bool,
    },
    /// Star (`true`) or unstar the message with this row id. Local only, see
    /// [`zalor_model::starred`].
    SetStarred {
        uid: u64,
        star: bool,
    },
    /// Add the message with this row id to a collection ([`crate::collections_ui`]).
    Collect(u64),
    /// Play the video in the app (it downloads to a temporary file first).
    PlayVideo {
        url: String,
        name: String,
    },
    /// Download a video, voice message or file and open it with the system's app.
    OpenFile {
        url: String,
        name: String,
    },
    /// Download a file or picture into the downloads folder.
    SaveFile {
        url: String,
        name: String,
    },
    /// Stop the download of this file (the cancel button of a downloading file card).
    CancelDownload {
        url: String,
    },
    /// A desktop file action from the context menu (save as, copy image, show in folder, open with).
    #[cfg(not(target_arch = "wasm32"))]
    FileAction {
        url: String,
        name: String,
        action: crate::files::FileAction,
    },
    /// Reply to the message with this row id (the composer shows a quote chip).
    Reply(u64),
    /// Reply to the selected part of a message (the composer quotes just that part).
    ReplyToSelection {
        uid: u64,
        selected: String,
        /// Where the selection starts, in UTF-16 units.
        at: u32,
    },
    /// A vote, unvote or "details" on a poll bubble (`group_tools::cards::poll_widget`).
    Poll {
        poll: PollId,
        action: PollAction,
    },
    /// Forward the message with this row id (opens the picker).
    Forward(u64),
    /// Delete the message with this row id for this account only.
    DeleteForMe(u64),
    /// An admin asks to delete another member's message for everyone.
    DeleteForAll(u64),
    /// The member list is wanted (who is an admin).
    LoadMembers,
    /// The "Message detail" dialog of this message.
    Details(u64),
    /// Report this message.
    Report(u64),
    /// Copy this message to My Documents.
    SaveToMyDocs(u64),
    /// Open the reminder dialog filled in from this message.
    Remind(u64),
    /// Open the "Assign task" dialog filled in from this message (`selected`: the selected text).
    AssignTask {
        uid: u64,
        selected: Option<String>,
    },
    /// Recall these own messages for everyone, without asking (the context menu's Recall).
    Recall(Vec<u64>),
    /// Selection mode: ask, then recall these rows for everyone.
    RecallSelected(Vec<u64>),
    /// Selection mode: ask, then delete these rows for this account only.
    DeleteSelected(Vec<u64>),
    /// Selection mode: forward these rows (the forward dialog with several messages).
    ForwardSelected(Vec<u64>),
    /// Show who has seen the message with this row id (a group's "Seen by N" pill).
    ShowSeen(u64),
    /// Open the sticker pack with this id (a click on a sticker, "View sticker set").
    ShowStickerPack(u64),
    /// Convert the voice message at this URL to text.
    VoiceToText(String),
}

zalo_redact::redacted_debug!(
    enum LogAction {
        LoadOlder,
        LoadGap,
        Retry,
        React,
        ShowReactions,
        Seen,
        Translate,
        SetPinned,
        SetStarred,
        Collect,
        PlayVideo,
        OpenFile,
        SaveFile,
        CancelDownload,
        #[cfg(not(target_arch = "wasm32"))]
        FileAction,
        Reply,
        ReplyToSelection,
        Poll,
        Forward,
        DeleteForMe,
        DeleteForAll,
        LoadMembers,
        Details,
        Report,
        SaveToMyDocs,
        Remind,
        AssignTask,
        Recall,
        RecallSelected,
        DeleteSelected,
        ForwardSelected,
        ShowSeen,
        ShowStickerPack,
        VoiceToText,
    }
);

/// What the log remembers about one conversation.
#[derive(Default)]
struct View {
    anchor: Option<Anchor>,
    /// The view was at the bottom last frame: it stays there (an explicit offset every frame,
    /// not the scroll area's own `stick_to_bottom`, which acts a frame late) instead of
    /// following the anchor, as rows under the anchor may change height too.
    at_bottom: bool,
    /// A frame with rows has been shown, placed at the bottom.
    placed: bool,
    /// The newest row id in view the last time the log was at the bottom: what the scroll
    /// button's unread count is measured from.
    seen_newest: Option<u64>,
    /// The scroll offset of the last frame, and when it last changed (the sticky day pill shows
    /// only while the user scrolls, like the official client's floating date).
    last_offset: f32,
    /// The last frame was more than two screens above the newest message.
    far_up: bool,
    scrolled_at: Option<f64>,
    /// The scroll area's id, to ask whether it still coasts.
    scroll_id: Option<egui::Id>,
}

/// How far a finger may stray and still count as resting (egui's `max_click_dist`).
const TAP_SLOP: f32 = 6.0;

/// How long the sticky day pill stays after the last scroll movement.
const STICKY_SECS: f64 = 1.2;

/// What the last [`MessageLog::show`] painted.
#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FrameInfo {
    pub offset: f32,
    pub max_offset: f32,
    /// Uids of the painted rows, top to bottom.
    pub painted: Vec<u64>,
    /// The scroll-to-bottom button was drawn, with this unread count.
    pub button: Option<u32>,
    /// The day the sticky pill showed.
    pub sticky: Option<NaiveDate>,
}

#[derive(Default)]
pub struct MessageLog {
    heights: HashMap<HeightKey, f32>,
    /// The text scale [`Self::heights`] were measured with (its bits).
    heights_scale: u32,
    rows: Option<Rows>,
    /// Per conversation, so switching back keeps the place.
    views: HashMap<ConvId, View>,
    /// The places left far up, offered again when their conversation is reopened, and the
    /// conversation shown last.
    last_pos: crate::last_pos::LastPos,
    shown: Option<ConvId>,
    /// The conversation just switched to still has to be placed at its first unread message
    /// ([`crate::chat_prefs::ChatPrefs::open_at_last_seen`]).
    to_unread: Option<ConvId>,
    /// What the last frame painted, for tests.
    #[cfg(test)]
    pub(crate) frame: FrameInfo,
    /// The newest row's uid when the log was last shown, to notice a message just sent.
    newest: Option<(ConvId, u64)>,
    /// A row to scroll to on the next frame ([`MessageLog::jump_to`]).
    jump: Option<u64>,
    /// The row jumped to and when (seconds, egui time), highlighted for [`FLASH_SECS`].
    flash: Option<(u64, f64)>,
    /// "Pick up where you left off" was clicked: go there on the next frame.
    to_last_pos: bool,
    /// The message to hold the view at when its conversation is drawn, after the system ended
    /// the app.
    resume: Option<(ConvId, String, f32)>,
    /// The scroll-to-bottom button was clicked: go to the bottom on the next frame.
    to_bottom: bool,
    /// The buttons to the first unread message, mentions and reactions.
    jumps: crate::jump_buttons::JumpButtons,
    /// The animations of reactions just added.
    bursts: crate::reaction_burst::Bursts,
    /// The open search's matches, painted over the message text.
    highlight: Option<Arc<Highlight>>,
    /// The search moved to this message: scroll to the match in it once it is painted.
    seek: Option<u64>,
    /// Folded poll notices shown in full: the row ids of the last notice of each run, and a
    /// count of changes so the rows are built again ([`fold_poll_events`]).
    expanded: HashSet<u64>,
    expanded_rev: u64,
    /// A long message just folded or unfolded: the next frame stays where the reader is.
    folded: Option<u64>,
    /// Polls whose details were asked for because their card was due and the board lacked them.
    asked_polls: HashSet<PollId>,
    /// The last frame drawn was laid out for a finger: the log took drags, its bubbles did not.
    finger_ready: bool,
    /// The finger dragging a message to reply to it.
    swipe: swipe_reply::SwipeReply,
}

/// Where the log leaves the open search's highlight for the painters of its rows.
fn highlight_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-highlight")
}

/// Where the log leaves the message whose match is still to be scrolled to.
fn seek_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-seek")
}

/// How long a row jumped to stays highlighted.
const FLASH_SECS: f64 = 2.0;

impl MessageLog {
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn place(&self, conv: &ConvId, state: &zalor_model::State) -> Option<(String, f32)> {
        let view = self.views.get(conv).filter(|v| !v.at_bottom)?;
        let anchor = view.anchor?;
        let message = state.messages(conv)?.iter().find(|m| m.uid == anchor.uid)?;
        let id = message.server_id.as_ref()?;
        Some((id.as_str().to_owned(), anchor.delta))
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn resume_at(&mut self, conv: &ConvId, message: String, delta: f32) {
        self.resume = Some((conv.clone(), message, delta));
    }

    /// Whether the newest message of `conv` is what the view follows: not scrolled up.
    pub(crate) fn at_newest(&self, conv: &ConvId) -> bool {
        self.views
            .get(conv)
            .is_none_or(|v| !v.placed || v.at_bottom)
    }

    /// Scrolls to the message with row id `uid` on the next frame and highlights it briefly.
    pub fn jump_to(&mut self, uid: u64) {
        self.jump = Some(uid);
    }

    /// Highlights `query` in the messages shown (`None` ends it); `current` is the message the
    /// search is on.
    pub fn set_highlight(&mut self, highlight: Option<Highlight>) {
        if self.highlight.as_deref() != highlight.as_ref() {
            let current = highlight.as_ref().and_then(|h| h.current);
            if current != self.highlight.as_ref().and_then(|h| h.current) {
                self.seek = current;
            }
            // A match in a folded part of a message has to be seen.
            if let Some(uid) = highlight.as_ref().and_then(|h| h.current)
                && self.expanded.insert(uid)
            {
                self.expanded_rev += 1;
            }
            self.highlight = highlight.map(Arc::new);
        }
    }
}
