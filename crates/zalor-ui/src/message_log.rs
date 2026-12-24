//! `MessageLog`: the virtualised, bottom-pinned message list (docs/stage2-ui.md §3), laid out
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

use crate::clock::{Duration, Instant};
use crate::i18n::{t, tf};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use chrono::{NaiveDate, NaiveDateTime};
use egui::text::LayoutJob;
use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Pos2, Rect, ScrollArea, Sense, Stroke,
    TextFormat, Ui, Vec2, vec2,
};
use zalor_model::group_tools::PollId;
use zalor_model::{
    AttachmentKind, ConvId, DeliveryStatus, LocalId, Message, MessageBody, MessageWindow,
    ReceiptLabel, SpecialChat, State,
};

use crate::group_tools::cards::{self, PollAction};
use crate::log_extras::{self as extras, DayPill, Highlight};
use crate::log_geometry::{Anchor, Geometry};
use crate::message_parts::{self as parts, CardLayout, QUOTE_GAP, QUOTE_HEIGHT};
use crate::msg_select;
use crate::reactions;
use crate::theme::{self, Palette};
use crate::{avatar, icons, media, time_fmt};

/// What the user asked for while the log was shown.
#[derive(Clone, PartialEq, Eq)]
pub enum LogAction {
    LoadOlder,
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
        Retry,
        React,
        ShowReactions,
        Seen,
        Translate,
        SetPinned,
        SetStarred,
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

// Geometry and type of the official client's message view (docs/ui-message-view.md §2, §3).

const HEADER: f32 = 32.0;
/// The top of a group's log once its whole history is loaded: the name and a grid of members
/// (the official client's "group created" block).
const INTRO_HEIGHT: f32 = 196.0;
/// Avatars in the intro's grid, the last cell being the "+N" count when members are left.
const INTRO_CELLS: usize = 8;
const INTRO_AVATAR: f32 = 56.0;
/// Space under the newest row, so it does not touch the composer.
const BOTTOM_PAD: f32 = 24.0;
/// Inside a framed bubble: 12 px of padding within a 1 px border.
const PAD: Vec2 = vec2(13.0, 13.0);
const RADIUS: u8 = 6;
/// Space between the log's sides and the rows.
const EDGE: f32 = 16.0;
const AVATAR: f32 = 40.0;
/// From a row's left edge to its bubbles, own rows included: the avatar and its gap.
const AVATAR_COLUMN: f32 = 50.0;
/// Room the message wrapper always leaves beside the widest bubble.
const WRAPPER_SLACK: f32 = 88.0;
/// Space under a row: before the same sender's next row, before another sender's, and around
/// system lines. None before a separator, which brings its own.
const GAP_SAME_SENDER: u8 = 4;
const GAP_OTHER_SENDER: u8 = 7;
const GAP_BLOCK: u8 = 16;
/// Text sizes, with the line heights the reference lays them out at.
const BODY_SIZE: f32 = 15.0;
const BODY_LINE: f32 = 22.0;
const NAME_SIZE: f32 = 13.0;
const NAME_LINE: f32 = 19.5;
/// Under the sender name.
const NAME_GAP: f32 = 2.0;
const TIME_SIZE: f32 = 12.0;
/// Spaces before the time of a disappearing message, where the countdown circle is drawn.
const TTL_MARK_PAD: &str = "\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}";
/// What a ttl line's pill adds around its text (the stopwatch, the link), kept off the text's
/// wrap width.
const VANISH_PILL_EXTRA: f32 = 80.0;
const TIME_LINE: f32 = 18.0;
/// Above the send time.
const TIME_GAP: f32 = 4.0;
/// Date and time separators: a pill at least this wide, with this much room above and below.
const PILL_HEIGHT: f32 = 24.0;
const PILL_MIN_WIDTH: f32 = 116.0;
const PILL_TEXT: f32 = 13.0;
const SEPARATOR_MARGIN: f32 = 16.0;
const SEPARATOR: f32 = SEPARATOR_MARGIN + PILL_HEIGHT + SEPARATOR_MARGIN;
/// The react button and the reaction chip straddle the bubble's bottom edge, this far in from
/// its right side; this much room under the bubble keeps them off the next row.
const REACT_SPACE: f32 = 12.0;
/// A reply quote is at least this wide.
const MIN_QUOTE_WIDTH: f32 = 120.0;
const REACT_SIZE: f32 = 24.0;
const REACT_INSET: f32 = 4.0;
const CHIP_HEIGHT: f32 = 22.0;
/// The delivery-status pill under the newest own message.
const STATUS_GAP: f32 = 4.0;
const STATUS_HEIGHT: f32 = 22.0;
/// The round buttons beside a hovered bubble: their size, spacing, distance from the bubble and
/// from its bottom edge.
const MENU_BUTTON: f32 = 24.0;
const MENU_SPACING: f32 = 4.0;
const MENU_OFFSET: f32 = 8.0;
/// The row under a picture that holds its send time.
const MEDIA_TIME: f32 = 26.0;
const MAX_PICTURE: f32 = 320.0;
const PICTURE_RADIUS: u8 = 8;
/// A caption under a picture: its side padding, the space above and below it, and the narrowest
/// it wraps at (a small picture still gets a readable line).
const CAPTION_PAD_X: f32 = 12.0;
const CAPTION_TOP: f32 = 7.0;
const CAPTION_BOTTOM: f32 = 10.0;
const CAPTION_MIN_WIDTH: f32 = 160.0;
const STICKER: f32 = crate::sticker_view::MESSAGE_SIDE;
pub(crate) const FILE_CARD_WIDTH: f32 = 374.0;
const FILE_CARD_HEIGHT: f32 = 48.0;
/// The narrowest text bubble: a 40 px text box in its padding.
const MIN_TEXT_BUBBLE: f32 = 40.0 + 2.0 * PAD.x;
const LOAD_OLDER_WITHIN: f32 = 300.0;
/// A new block, under a time separator, starts after this much silence (the reference's
/// `time_to_break_block_messages`).
const BLOCK_BREAK_MS: i64 = 30 * 60 * 1000;
const MAX_CACHED_HEIGHTS: usize = 20_000;
/// Time spent per frame measuring rows that are not visible yet.
const MEASURE_BUDGET: Duration = Duration::from_millis(3);

/// Everything a row's height depends on besides its content (`uid`, `rev`).
#[expect(clippy::struct_excessive_bools, reason = "a flat, hashable cache key")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct HeightKey {
    uid: u64,
    rev: u64,
    /// 0: none, 1: day, 2: time.
    separator: u8,
    new_run: bool,
    sender: bool,
    avatar: bool,
    time: bool,
    status: bool,
    album: u8,
    hidden: bool,
    /// The space under the row ([`RowSpec::gap`]).
    gap: u8,
    /// `f32::to_bits` of the rounded width.
    width: u32,
    /// The group-tools revision for a live poll bubble (its size follows the board), else 0.
    board: u64,
    /// The "new messages" divider sits above the row.
    divider: bool,
    /// The characters of an album's caption (0: none).
    album_caption: u16,
    /// A "View more" pill sits above the row ([`RowSpec::more`]).
    more: bool,
    /// The poll card under a notice ([`RowSpec::card`]).
    card: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Separator {
    Day(NaiveDate),
    /// A long pause within a day.
    Time(NaiveDateTime),
    /// Disappearing messages turned on (`true`) or off before the line that says so
    /// (`STR_ON_TTL_SEP`, `STR_STOP_TTL_SEP`).
    Vanish(bool),
}

/// Per-row decisions that depend on the neighbours.
#[expect(clippy::struct_excessive_bools, reason = "independent per-row flags")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowSpec {
    separator: Option<Separator>,
    /// First row of a block: same sender, same day, no pause of [`BLOCK_BREAK_MS`].
    new_run: bool,
    /// The sender's name (groups, incoming, first of a block).
    sender: bool,
    /// The sender's avatar beside the row (incoming, first of a block).
    avatar: bool,
    /// The send time: the last row of a block.
    time: bool,
    /// The delivery-status pill: the newest outgoing message.
    status: bool,
    /// The first photo of an album: the number of photos (this and the next rows) its grid
    /// shows; 0 otherwise.
    album: u8,
    /// A later photo of an album, drawn in the first one's grid: no height of its own.
    hidden: bool,
    /// Points under the row before the next one: [`GAP_SAME_SENDER`], [`GAP_OTHER_SENDER`],
    /// [`GAP_BLOCK`], or 0 before a separator and after the newest row.
    gap: u8,
    /// The "new messages" divider is drawn above the row ([`extras::DIVIDER_HEIGHT`]).
    divider: bool,
    /// The first photo of an album: the characters of the caption under the grid (0: none).
    album_caption: u16,
    /// The last of several vote notices on one poll folded together: a "View more" pill above
    /// it shows the others ([`fold_poll_events`]).
    more: bool,
    /// The newest message of this poll: the poll's card is drawn under its notice
    /// ([`latest_poll_messages`]).
    card: Option<PollId>,
}

impl RowSpec {
    fn key(&self, m: &Message, width: f32, board: u64) -> HeightKey {
        HeightKey {
            uid: m.uid,
            rev: m.rev,
            separator: match self.separator {
                None => 0,
                Some(Separator::Day(_)) => 1,
                Some(Separator::Time(_)) => 2,
                Some(Separator::Vanish(false)) => 3,
                Some(Separator::Vanish(true)) => 4,
            },
            new_run: self.new_run,
            sender: self.sender,
            avatar: self.avatar,
            time: self.time,
            status: self.status,
            album: self.album,
            hidden: self.hidden,
            gap: self.gap,
            width: width.round().to_bits(),
            board: if live_poll_id(&m.body).is_some()
                || widget_url(&m.body).is_some()
                || self.card.is_some()
            {
                board
            } else {
                0
            },
            divider: self.divider,
            album_caption: self.album_caption,
            more: self.more,
            card: self.card.is_some(),
        }
    }
}

/// Non-text content of a bubble, sized before any picture loads so row heights stay valid.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Visual {
    Text,
    /// An image thumbnail, or a sticker (drawn without a bubble).
    Picture {
        size: Vec2,
        sticker: bool,
    },
    /// The grid of an album's photos.
    Album {
        size: Vec2,
    },
    /// A video poster with a play button.
    Video {
        size: Vec2,
    },
    /// A file or voice-message card.
    File {
        size: Vec2,
    },
    /// A link, contact, location, poll or to-do card ([`parts::card_layout`]).
    Card {
        size: Vec2,
    },
    /// A centred system line without a bubble.
    Notice,
    /// A later photo of an album, drawn by the album's first row.
    Hidden,
}

impl Visual {
    fn of(body: &MessageBody, spec: RowSpec, max_bubble: f32) -> Self {
        if spec.hidden {
            return Self::Hidden;
        }
        if body.is_notice() {
            return Self::Notice;
        }
        let media_max = max_bubble.min(MAX_PICTURE);
        match body {
            MessageBody::Attachment(_) if spec.album > 1 => Self::Album {
                size: parts::album_size(usize::from(spec.album), max_bubble),
            },
            MessageBody::Attachment(a) => match a.kind {
                AttachmentKind::Image { width, height } => Self::Picture {
                    size: fit_picture(width, height, media_max),
                    sticker: false,
                },
                AttachmentKind::Gif { width, height } => Self::Picture {
                    size: crate::gif_anim::bubble_size(width, height, max_bubble),
                    sticker: false,
                },
                AttachmentKind::Video { width, height } => Self::Video {
                    size: if width == 0 || height == 0 {
                        vec2(media_max, (media_max * 9.0 / 16.0).round())
                    } else {
                        fit_picture(width, height, media_max)
                    },
                },
                AttachmentKind::Voice | AttachmentKind::File => Self::File {
                    size: vec2(
                        (max_bubble - 2.0 * PAD.x).min(FILE_CARD_WIDTH),
                        FILE_CARD_HEIGHT,
                    ),
                },
            },
            MessageBody::Sticker(_) => Self::Picture {
                size: Vec2::splat(STICKER),
                sticker: true,
            },
            MessageBody::Link(_)
            | MessageBody::Contact(_)
            | MessageBody::Location(_)
            | MessageBody::Poll(_)
            | MessageBody::Todo(_)
            | MessageBody::Task(_)
            | MessageBody::Template(_)
            | MessageBody::BankAccount(_) => Self::Card { size: Vec2::ZERO },
            MessageBody::Text(_)
            | MessageBody::RichText(_)
            | MessageBody::Call(_)
            | MessageBody::Notice(_)
            | MessageBody::Recalled
            | MessageBody::Unsupported { .. } => Self::Text,
        }
    }

    /// Pictures, albums, videos and stickers: drawn without a bubble (unless captioned), their
    /// sender name in a pill above and their time in a row below.
    fn is_media(self) -> bool {
        matches!(
            self,
            Self::Picture { .. } | Self::Album { .. } | Self::Video { .. }
        )
    }
}

/// A picture of `width`×`height` scaled to fit a `max`-point square (never enlarged past it).
#[expect(
    clippy::cast_precision_loss,
    reason = "picture sides are far below 2^23"
)]
fn fit_picture(width: u32, height: u32, max: f32) -> Vec2 {
    if width == 0 || height == 0 {
        return vec2(max, max * 0.75).round();
    }
    let size = vec2(width as f32, height as f32);
    let scale = (max / size.x.max(size.y)).min(1.0);
    (size * scale).max(Vec2::splat(48.0)).round()
}

#[expect(clippy::struct_excessive_bools, reason = "independent per-row flags")]
struct RowLayout {
    visual: Visual,
    separator: Option<Arc<Galley>>,
    sender: Option<Arc<Galley>>,
    /// The sender name is a pill above the content (media) rather than a line in the bubble.
    sender_above: bool,
    body: Arc<Galley>,
    /// Character ranges of links in `body`, with their URLs.
    links: Vec<(Range<usize>, String)>,
    /// The send time, or the failure line with its retry target.
    meta: Option<Arc<Galley>>,
    /// The reaction chip's width.
    reactions: Option<f32>,
    /// The text of the status pill (no pill for a read message).
    status: Option<Arc<Galley>>,
    /// What the status says, if any (spec.status and something to show).
    receipt: Option<ReceiptLabel>,
    /// The card of a [`Visual::Card`] body.
    card: Option<CardLayout>,
    /// A reply quote block above the body.
    quote: bool,
    /// `body` is the caption of a photo or video, drawn under the picture.
    caption: bool,
    /// A created poll drawn live from the group board ([`cards::poll_widget`]) in the
    /// [`Visual::Card`] area instead of the static card.
    live_poll: Option<PollId>,
    /// The bubble has a fill and a shadow: text, files, cards and captioned pictures.
    framed: bool,
    /// Padding inside the bubble.
    pad: Vec2,
    bubble: Vec2,
    /// Room under the bubble: the react space, the media time row or the status pill.
    below: f32,
    gap: f32,
    /// The "new messages" divider is drawn above the row.
    divider: bool,
    /// A poll notice: its pill leads with the green chart icon.
    poll_pill: bool,
    /// The "View" link of a poll notice, with the poll it opens.
    poll_link: Option<(Arc<Galley>, PollId)>,
    /// A ttl change line: the stopwatch leads it ([`crate::vanish_ui::event_line`]).
    vanish_line: bool,
    /// The "Change" link at the end of a ttl change line.
    ttl_link: Option<Arc<Galley>>,
    /// The countdown of a disappearing message: the width kept before its time, and its ttl.
    ttl_mark: Option<(f32, i64)>,
    /// The "View more" pill above the row ([`RowSpec::more`]).
    more: Option<Arc<Galley>>,
    /// The card of a poll under its newest notice: the poll, and the width and height of the
    /// content inside the card's padding.
    poll_card: Option<(PollId, Vec2)>,
}

impl RowLayout {
    /// Room above the bubble: the separator and a sender pill.
    fn above(&self) -> f32 {
        let mut h = 0.0;
        if self.separator.is_some() {
            h += SEPARATOR;
        }
        if self.divider {
            h += extras::DIVIDER_HEIGHT;
        }
        if self.more.is_some() {
            h += MORE_BLOCK;
        }
        if self.sender_above && self.sender.is_some() {
            h += NAME_LINE + NAME_GAP;
        }
        h
    }

    fn height(&self) -> f32 {
        if self.visual == Visual::Hidden {
            return 0.0;
        }
        self.above() + self.bubble.y + self.below + self.gap
    }
}

/// The open conversation's rows: what a frame needs per message, kept between frames.
struct Rows {
    conv: ConvId,
    /// [`MessageWindow::rev`] these rows were built from.
    rev: u64,
    group: bool,
    width_bits: u32,
    /// The group-tools revision the poll bubbles were sized for.
    board: u64,
    /// The row id the "new messages" divider sits above.
    divider: Option<u64>,
    /// Height of the block above the first row ([`HEADER`] or [`INTRO_HEIGHT`]).
    header: f32,
    /// The rows that start a day, for the sticky day pill.
    day_starts: Vec<(usize, NaiveDate)>,
    specs: Vec<RowSpec>,
    uids: Vec<u64>,
    keys: Vec<HeightKey>,
    /// Measured heights, or estimates where `measured` is false.
    heights: Vec<f32>,
    measured: Vec<bool>,
    /// Rows below this index have not been looked at by the background measuring yet; it
    /// counts down from the newest row.
    unscanned: usize,
    geometry: Geometry,
}

impl Rows {
    #[expect(clippy::too_many_arguments, reason = "what a row list is built from")]
    fn build(
        conv: &ConvId,
        window: &MessageWindow,
        messages: &[&Message],
        group: bool,
        width: f32,
        board: u64,
        divider: Option<u64>,
        expanded: &HashSet<u64>,
        cache: &HashMap<HeightKey, f32>,
    ) -> Self {
        let specs = row_specs_with(messages, group, divider, expanded);
        let day_starts = specs
            .iter()
            .enumerate()
            .filter_map(|(i, s)| match s.separator {
                Some(Separator::Day(date)) => Some((i, date)),
                _ => None,
            })
            .collect();
        let uids: Vec<u64> = messages.iter().map(|m| m.uid).collect();
        let keys: Vec<HeightKey> = messages
            .iter()
            .zip(&specs)
            .map(|(m, spec)| spec.key(m, width, board))
            .collect();
        let mut measured = Vec::with_capacity(keys.len());
        let heights: Vec<f32> = keys
            .iter()
            .zip(messages.iter().zip(&specs))
            .map(|(key, (m, spec))| {
                let cached = cache.get(key).copied();
                measured.push(cached.is_some());
                cached.unwrap_or_else(|| estimate_height(m, *spec, width))
            })
            .collect();
        let header = header_height(window, group);
        let geometry = Geometry::new(header, heights.iter().copied(), 0.0);
        Self {
            conv: conv.clone(),
            rev: window.rev(),
            group,
            width_bits: width.round().to_bits(),
            board,
            divider,
            header,
            day_starts,
            unscanned: specs.len(),
            specs,
            uids,
            keys,
            heights,
            measured,
            geometry,
        }
    }

    fn is_for(
        &self,
        conv: &ConvId,
        window: &MessageWindow,
        group: bool,
        width: f32,
        board: u64,
        divider: Option<u64>,
    ) -> bool {
        self.divider == divider
            && self.conv == *conv
            && self.rev == window.rev()
            && self.group == group
            && self.width_bits == width.round().to_bits()
            && self.board == board
    }

    /// Records the measured height of `row`. Returns whether it differs from what the geometry
    /// used.
    fn set_measured(
        &mut self,
        row: usize,
        height: f32,
        cache: &mut HashMap<HeightKey, f32>,
    ) -> bool {
        cache.insert(self.keys[row], height);
        self.measured[row] = true;
        let changed = (self.heights[row] - height).abs() > 0.01;
        self.heights[row] = height;
        changed
    }

    fn all_measured(&self) -> bool {
        self.unscanned == 0
    }
}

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
    /// The scroll-to-bottom button was clicked: go to the bottom on the next frame.
    to_bottom: bool,
    /// The buttons to the first unread message, mentions and reactions.
    jumps: crate::jump_buttons::JumpButtons,
    /// The open search's matches, painted over the message text.
    highlight: Option<Arc<Highlight>>,
    /// Folded poll notices shown in full: the row ids of the last notice of each run, and a
    /// count of changes so the rows are built again ([`fold_poll_events`]).
    expanded: HashSet<u64>,
    expanded_rev: u64,
    /// Polls whose details were asked for because their card was due and the board lacked them.
    asked_polls: HashSet<PollId>,
    /// The last frame drawn was laid out for a finger: the log took drags, its bubbles did not.
    finger_ready: bool,
}

/// Where the log leaves the open search's highlight for the painters of its rows.
fn highlight_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-highlight")
}

/// How long a row jumped to stays highlighted.
const FLASH_SECS: f64 = 2.0;

impl MessageLog {
    /// Scrolls to the message with row id `uid` on the next frame and highlights it briefly.
    pub fn jump_to(&mut self, uid: u64) {
        self.jump = Some(uid);
    }

    /// Highlights `query` in the messages shown (`None` ends it); `current` is the message the
    /// search is on.
    pub fn set_highlight(&mut self, highlight: Option<Highlight>) {
        if self.highlight.as_deref() != highlight.as_ref() {
            self.highlight = highlight.map(Arc::new);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one frame of the log: rows, scrolling, jumps and measuring"
    )]
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<LogAction> {
        let mut actions = Vec::new();
        msg_select::sync_conv(ui.ctx(), conv.as_str());
        msg_select::clear_on_press(ui.ctx());
        let Some(window) = state.messages(conv) else {
            ui.centered_and_justified(Ui::spinner);
            return actions;
        };
        if window.is_empty() && window.is_loading_older() {
            // No blank frame, and no "beginning of conversation" before the page arrives.
            ui.centered_and_justified(Ui::spinner);
            return actions;
        }
        let is_group = state
            .conversation(conv)
            .is_some_and(zalor_model::Conversation::is_group);
        let width = ui.available_width();
        let messages: Vec<&Message> = window.iter().collect();

        let prefs = crate::chat_prefs::get(ui.ctx());
        let scale = prefs.text_scale().to_bits();
        if self.heights_scale != scale {
            self.heights_scale = scale;
            self.heights.clear();
            self.rows = None;
        }
        if self.heights.len() > MAX_CACHED_HEIGHTS {
            self.heights.clear();
        }
        // Rows that follow the group board (live polls) or the widget documents that have arrived
        // are measured again when it changes.
        let board = state
            .group_tools()
            .rev()
            .wrapping_add(crate::widget_card::revision() << 40)
            .wrapping_add(self.expanded_rev << 52)
            .wrapping_add(state.voice_text_rev() << 24);
        let divider = state.first_unread(conv);
        if !self
            .rows
            .as_ref()
            .is_some_and(|r| r.is_for(conv, window, is_group, width, board, divider))
        {
            self.rows = Some(Rows::build(
                conv,
                window,
                &messages,
                is_group,
                width,
                board,
                divider,
                &self.expanded,
                &self.heights,
            ));
        }
        // The card under a poll's newest notice needs the poll: ask for the ones the board does
        // not have (PC fetches `poll/detail` when the message renders), the newest first.
        let mut due: Vec<(PollId, usize)> = latest_poll_messages(&messages).into_iter().collect();
        due.sort_by_key(|&(_, at)| std::cmp::Reverse(at));
        for (id, _) in due.into_iter().take(MAX_POLL_FETCHES) {
            if state.group_tools().find_poll(id).is_none() && self.asked_polls.insert(id) {
                actions.push(LogAction::Poll {
                    poll: id,
                    action: PollAction::Load,
                });
            }
        }
        let Some(rows) = self.rows.as_mut() else {
            return actions;
        };
        let viewport_height = ui.available_height();
        if self.shown.as_ref() != Some(conv) {
            self.to_unread = crate::chat_prefs::get(ui.ctx())
                .open_at_last_seen
                .then(|| conv.clone());
            // The conversation being left opens at its newest message next time, and offers
            // the place it was at.
            if let Some(old) = self.shown.replace(conv.clone())
                && let Some(v) = self.views.get_mut(&old)
                && std::mem::take(&mut v.far_up)
                && let Some(anchor) = v.anchor.take()
            {
                v.at_bottom = true;
                v.placed = false;
                let now = ui.input(|i| i.time);
                self.last_pos.leave(old, anchor, now);
            }
        }
        let restore = std::mem::take(&mut self.to_last_pos)
            .then(|| self.last_pos.take_offset(conv, &rows.geometry, &rows.uids))
            .flatten();
        let view = self.views.entry(conv.clone()).or_default();
        // The rows at the bottom are what a view at the bottom shows: measure them whatever the
        // budget, so their heights are exact before the first paint and nothing visible moves
        // when the estimates above them are replaced later.
        let mut changed = if view.at_bottom || !view.placed {
            measure_bottom(
                ui,
                state,
                &messages,
                rows,
                &mut self.heights,
                width,
                viewport_height * 1.5,
            )
        } else {
            false
        };
        // Not while a finger scrolls or its fling coasts: a new height above the view moves the
        // offset to keep the place, and a set offset overrides the drag and ends the fling.
        let scroll_id = view.scroll_id;
        if !finger_scrolls(ui.ctx(), scroll_id) {
            changed |= measure_some(ui, state, &messages, rows, &mut self.heights, width);
        }
        if changed {
            rows.geometry = Geometry::new(rows.header, rows.heights.iter().copied(), 0.0);
        }
        if !rows.all_measured() {
            // Keep measuring in the following frames.
            ui.ctx().request_repaint();
        }
        // Once, on the first frame that has rows.
        let unread_row = (self.to_unread.as_ref() == Some(conv) && !rows.uids.is_empty())
            .then(|| self.to_unread.take())
            .and(divider)
            .and_then(|uid| rows.uids.iter().position(|u| *u == uid));
        let geometry = &rows.geometry;
        let content_height = geometry.total_height() + BOTTOM_PAD;
        let bottom = (content_height - viewport_height).max(0.0);

        // A message the user just sent scrolls the log to the bottom even when it was
        // scrolled up; other new messages leave the view where it is.
        let newest = messages.last().map(|m| (m.uid, m.outgoing));
        let sent = newest.is_some_and(|(uid, outgoing)| {
            outgoing
                && self
                    .newest
                    .as_ref()
                    .is_some_and(|(c, before)| c == conv && *before != uid)
        }) || std::mem::take(&mut self.to_bottom);
        self.newest = newest.map(|(uid, _)| (conv.clone(), uid));

        let mut area = ScrollArea::vertical()
            .id_salt(("zalor-log", conv.as_str()))
            .stick_to_bottom(true)
            .auto_shrink(false);
        if let Some(uid) = self.jump.take()
            && let Some(row) = rows.uids.iter().position(|u| *u == uid)
        {
            // A third of the way down the viewport, like the official client's jump.
            let offset = geometry.top(row) - ui.available_height() / 3.0;
            area = area
                .vertical_scroll_offset(offset.max(0.0))
                .stick_to_bottom(false);
            self.flash = Some((uid, ui.input(|i| i.time)));
        } else if let Some(offset) = restore {
            area = area
                .vertical_scroll_offset(offset.min(bottom))
                .stick_to_bottom(false);
        } else if let Some(row) = unread_row.filter(|_| !sent) {
            area = area
                .vertical_scroll_offset(geometry.top(row).min(bottom))
                .stick_to_bottom(false);
        } else if sent
            || (!geometry.is_empty()
                && (!view.placed || view.at_bottom && !ui.input(egui::InputState::any_touches)))
        {
            // Not while a finger is down: a set offset wins over the drag that would leave the
            // bottom.
            area = area.vertical_scroll_offset(bottom);
        } else if let Some(anchor) = &view.anchor
            && let Some(offset) = anchor.correction(geometry, &rows.uids)
        {
            area = area.vertical_scroll_offset(offset);
        }
        let settled = view.placed;
        let now = ui.input(|i| i.time);
        let sticky_visible = view.scrolled_at.is_some_and(|at| now - at < STICKY_SECS);
        if sticky_visible {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(300));
        }
        let flash = self
            .flash
            .filter(|(_, at)| now - at < FLASH_SECS)
            .map(|(uid, at)| (uid, 1.0 - ((now - at) / FLASH_SECS) as f32));
        if flash.is_some() {
            ui.ctx().request_repaint();
        } else {
            self.flash = None;
        }

        ui.data_mut(|d| d.insert_temp(highlight_id(), self.highlight.clone()));
        // Visible rows measured while painting; applied after the anchor is taken from the
        // geometry this frame was painted with.
        let mut measured_now = Vec::new();
        #[cfg(test)]
        let mut painted = Vec::new();
        #[cfg(test)]
        let mut sticky_day = None;
        let output = area.show_viewport(ui, |ui, viewport| {
            ui.set_min_size(vec2(width, content_height));
            let origin = ui.max_rect().min;
            paint_header(
                ui,
                state,
                conv,
                window,
                Rect::from_min_size(origin, vec2(width, rows.header)),
            );
            let mut buttons = Vec::new();
            for row in geometry.visible(viewport.min.y, viewport.max.y) {
                let rect = Rect::from_min_size(
                    origin + vec2(0.0, geometry.top(row)),
                    vec2(width, geometry.height(row)),
                );
                if rows.specs[row].hidden {
                    continue;
                }
                let m = messages[row];
                if let Some((_, strength)) = flash.filter(|(uid, _)| *uid == m.uid) {
                    let p = theme::palette(ui);
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::ZERO,
                        p.primary.gamma_multiply(0.18 * strength),
                    );
                }
                #[cfg(test)]
                painted.push(m.uid);
                let album = usize::from(rows.specs[row].album).max(1);
                let group = &messages[row..(row + album).min(messages.len())];
                let layout = layout_group(ui, state, group, rows.specs[row], width);
                if !rows.measured[row] {
                    measured_now.push((row, layout.height()));
                }
                actions.extend(paint_row(
                    ui,
                    state,
                    conv,
                    group,
                    rows.specs[row],
                    &layout,
                    rect,
                    &mut buttons,
                ));
            }
            paint_react_buttons(ui, &buttons, &mut actions);
            let shown = if sticky_visible {
                paint_sticky_day(ui, rows, origin, width, viewport.min.y)
            } else {
                None
            };
            #[cfg(test)]
            {
                sticky_day = shown;
            }
            #[cfg(not(test))]
            let _ = shown;
        });

        if !self.finger_ready {
            hand_drag_to_log(ui, &output);
        }
        self.finger_ready =
            msg_select::touch_input(ui.ctx()) && ui.input(egui::InputState::has_touch_screen);
        msg_select::text_bar(ui.ctx(), state, &messages, output.inner_rect);
        msg_select::apply_click(ui.ctx(), &rows.uids);
        if !state.sharing_blocked(conv) {
            msg_select::copy_shortcut(ui.ctx());
        }
        if let Some(bar) = msg_select::action_bar(ui.ctx(), state, &messages, output.inner_rect) {
            actions.push(match bar {
                msg_select::BarAction::Forward(u) => LogAction::ForwardSelected(u),
                msg_select::BarAction::Recall(u) => LogAction::RecallSelected(u),
                msg_select::BarAction::Delete(u) => LogAction::DeleteSelected(u),
            });
        }

        let folded: Vec<u64> = ui
            .data_mut(|d| d.remove_temp::<Vec<u64>>(expand_id()))
            .unwrap_or_default();
        if !folded.is_empty() {
            self.expanded.extend(folded);
            self.expanded_rev += 1;
            ui.ctx().request_repaint();
        }
        let offset = output.state.clamped_offset().y;
        let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
        let view = self.views.entry(conv.clone()).or_default();
        // A finger resting on the bottom keeps the view there: what arrives meanwhile is
        // scrolled to when it lifts.
        let resting = ui.input(|i| {
            i.any_touches()
                && i.pointer
                    .press_origin()
                    .zip(i.pointer.latest_pos())
                    .is_some_and(|(from, at)| from.distance(at) < TAP_SLOP)
        });
        view.at_bottom = offset >= max_offset - 1.0 || resting && view.at_bottom;
        if view.placed && (offset - view.last_offset).abs() > 0.5 {
            view.scrolled_at = Some(now);
        }
        view.last_offset = offset;
        view.scroll_id = Some(output.id);
        view.far_up = crate::last_pos::is_far(max_offset - offset, viewport_height);
        view.anchor = Anchor::take(geometry, &rows.uids, offset);
        view.placed |= !geometry.is_empty();
        if view.at_bottom {
            view.seen_newest = messages.last().map(|m| m.uid);
        }
        if sent {
            self.last_pos.forget(conv);
        } else if self.last_pos.offer(conv, now) {
            if crate::last_pos::button(ui, output.inner_rect) {
                self.to_last_pos = true;
            }
            // Draws the jump, or the button's removal once its time is up.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
            if self.to_last_pos {
                ui.ctx().request_repaint();
            }
        }
        #[cfg(test)]
        let mut button = None;
        // The first frame's place is not yet the real one: nothing counts as seen on it.
        if settled {
            let shown: Vec<u64> = geometry
                .visible(offset, offset + viewport_height)
                .filter_map(|row| rows.uids.get(row).copied())
                .collect();
            let divider = divider.and_then(|uid| {
                let row = rows.uids.iter().position(|u| *u == uid)?;
                Some((uid, geometry.top(row) < offset))
            });
            let outcome = self.jumps.show(
                ui,
                output.inner_rect,
                &crate::jump_buttons::View {
                    conv,
                    targets: state.jump_targets(conv),
                    divider,
                    visible: &shown,
                    above_scroll_button: extras::scroll_button_visible(offset, max_offset),
                },
            );
            if let Some(uid) = outcome.jump {
                self.jump = Some(uid);
                ui.ctx().request_repaint();
            }
            if !outcome.seen_mentions.is_empty() || !outcome.seen_reactions.is_empty() {
                actions.push(LogAction::Seen {
                    mentions: outcome.seen_mentions,
                    reactions: outcome.seen_reactions,
                });
            }
        }
        if extras::scroll_button_visible(offset, max_offset) {
            let unread = extras::unread_below(&messages, view.seen_newest);
            #[cfg(test)]
            {
                button = Some(unread);
            }
            if extras::scroll_button(ui, output.inner_rect, unread) {
                self.to_bottom = true;
                ui.ctx().request_repaint();
            }
        }
        #[cfg(test)]
        {
            self.frame = FrameInfo {
                offset,
                max_offset,
                painted,
                button,
                sticky: sticky_day,
            };
        }
        // Do not page before this conversation has been shown for a frame: the area may not
        // have settled at the bottom yet (`settled`).
        let mut changed = false;
        for (row, height) in measured_now {
            changed |= rows.set_measured(row, height, &mut self.heights);
        }
        if changed {
            rows.geometry = Geometry::new(rows.header, rows.heights.iter().copied(), 0.0);
            ui.ctx().request_repaint();
        }
        if settled && offset < LOAD_OLDER_WITHIN && window.has_older() && !window.is_loading_older()
        {
            actions.push(LogAction::LoadOlder);
        }
        actions
    }
}

/// Measures the newest rows until they cover `height` points, ignoring the frame budget.
/// Returns whether any height changed.
fn measure_bottom(
    ui: &Ui,
    state: &State,
    messages: &[&Message],
    rows: &mut Rows,
    cache: &mut HashMap<HeightKey, f32>,
    width: f32,
    height: f32,
) -> bool {
    let mut changed = false;
    let mut covered = 0.0;
    for row in (0..messages.len()).rev() {
        if covered >= height {
            break;
        }
        if !rows.measured[row] {
            let group = row_group(messages, row, rows.specs[row]);
            let h = layout_group(ui, state, group, rows.specs[row], width).height();
            changed |= rows.set_measured(row, h, cache);
        }
        covered += rows.heights[row];
    }
    changed
}

/// Gives the drag of a finger that just landed on the log to its scroll area, for the first
/// touch after mouse input or none at all ([`MessageLog::finger_ready`] unset). The hit test uses the last frame's widgets, and egui
/// then had no drag-to-scroll yet (no touch screen seen) or had the text bubbles take drags.
fn hand_drag_to_log<R>(ui: &Ui, output: &egui::scroll_area::ScrollAreaOutput<R>) {
    let landed = ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Touch {
                phase: egui::TouchPhase::Start,
                pos,
                ..
            } => Some(*pos),
            _ => None,
        })
    });
    if let Some(pos) = landed
        && output.content_size.y > output.inner_rect.height()
        && output.inner_rect.contains(pos)
        && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
    {
        // The id `ScrollArea` gives its drag-to-scroll background.
        ui.ctx().set_dragged_id(output.id.with("area"));
    }
}

/// Whether a finger is down, or the log `scroll_id` still coasts from one.
fn finger_scrolls(ctx: &egui::Context, scroll_id: Option<egui::Id>) -> bool {
    msg_select::touch_input(ctx)
        // The frame that lifts the finger has no touch left, and starts the fling.
        && (ctx.input(|i| {
            i.any_touches() || i.events.iter().any(|e| matches!(e, egui::Event::Touch { .. }))
        }) || scroll_id
                .and_then(|id| egui::scroll_area::State::load(ctx, id))
                .is_some_and(|s| s.velocity() != Vec2::ZERO))
}

/// Measures rows that still have an estimated height, newest first, until the frame's budget
/// is spent. Returns whether any height changed.
fn measure_some(
    ui: &Ui,
    state: &State,
    messages: &[&Message],
    rows: &mut Rows,
    cache: &mut HashMap<HeightKey, f32>,
    width: f32,
) -> bool {
    let start = Instant::now();
    let mut changed = false;
    while rows.unscanned > 0 {
        let row = rows.unscanned - 1;
        if !rows.measured[row] {
            if start.elapsed() > MEASURE_BUDGET {
                break;
            }
            let group = row_group(messages, row, rows.specs[row]);
            let height = layout_group(ui, state, group, rows.specs[row], width).height();
            changed |= rows.set_measured(row, height, cache);
        }
        rows.unscanned = row;
    }
    changed
}

/// The widest a bubble gets in a log `width` wide: the room right of the avatar column, less
/// the slack the message wrapper keeps (three quarters of the room on a narrow window).
fn max_bubble_width(width: f32) -> f32 {
    let room = width - 2.0 * EDGE - AVATAR_COLUMN;
    (room - WRAPPER_SLACK).max(room * 0.75).max(120.0)
}

/// Room under a bubble: the status pill under the newest own message; else room for the react
/// button (own messages, rows without a time, rows with reactions) and, for media, the row with
/// the send time or failure line.
fn below_height(m: &Message, spec: RowSpec, media: bool) -> f32 {
    if spec.status {
        return STATUS_GAP + STATUS_HEIGHT;
    }
    let react = if m.outgoing || spec.time || !m.reactions.is_empty() {
        REACT_SPACE
    } else {
        0.0
    };
    let time = if media && spec.time { MEDIA_TIME } else { 0.0 };
    react + time
}

/// A height for a row that has not been laid out yet: close enough that measuring it later
/// moves things little. Pictures and files have their exact size already.
#[expect(clippy::cast_precision_loss, reason = "character counts are small")]
fn estimate_height(m: &Message, spec: RowSpec, width: f32) -> f32 {
    let max_bubble = max_bubble_width(width);
    let visual = Visual::of(&m.body, spec, max_bubble);
    let caption = matches!(
        visual,
        Visual::Picture { sticker: false, .. } | Visual::Video { .. }
    ) && picture_caption(&m.body).is_some();
    let album_caption = matches!(visual, Visual::Album { .. }) && spec.album_caption > 0;
    let caption = caption || album_caption;
    let media = visual.is_media() && !caption;
    let mut bubble = match visual {
        Visual::Hidden => return 0.0,
        Visual::Notice => {
            // Wrapped like [`parts::notice_galley`]: about 6.5 px a character, 19.5 px a line.
            let chars = parts::notice_text(&m.body).map_or(1, |t| t.chars().count());
            let per_line = (parts::notice_wrap_width(width) / 6.5).max(1.0);
            let lines = (chars as f32 / per_line).ceil().max(1.0);
            lines * 19.5 + 12.0
        }
        Visual::Text => {
            let (chars, breaks) = match &m.body {
                MessageBody::Text(t)
                | MessageBody::RichText(zalor_model::RichText { text: t, .. }) => {
                    (t.chars().count(), t.matches('\n').count())
                }
                _ => (32, 0),
            };
            let per_line = ((max_bubble - 2.0 * PAD.x) / 7.5).max(1.0);
            let lines = (chars as f32 / per_line).ceil().max(1.0) + breaks as f32;
            lines * BODY_LINE + 2.0 * PAD.y
        }
        // Cards are sized by their content; a typical link or contact card.
        Visual::Card { .. } => 72.0 + 2.0 * PAD.y,
        Visual::File { size } => size.y + 2.0 * PAD.y,
        Visual::Picture { size, .. } | Visual::Album { size } | Visual::Video { size } => size.y,
    };
    if caption {
        let lines = if album_caption {
            let per_line = ((max_bubble - 2.0 * CAPTION_PAD_X) / 7.5).max(1.0);
            (f32::from(spec.album_caption) / per_line).ceil().max(1.0)
        } else {
            1.0
        };
        bubble += CAPTION_TOP + lines * BODY_LINE + CAPTION_BOTTOM;
    }
    if spec.sender {
        bubble += NAME_LINE + NAME_GAP;
    }
    if !media && visual != Visual::Notice && spec.time {
        bubble += TIME_GAP + TIME_LINE;
    }
    let mut h = bubble + f32::from(spec.gap);
    if visual != Visual::Notice {
        h += below_height(m, spec, media);
    }
    if spec.separator.is_some() {
        h += SEPARATOR;
    }
    if spec.divider {
        h += extras::DIVIDER_HEIGHT;
    }
    if spec.more {
        h += MORE_BLOCK;
    }
    if spec.card.is_some() && visual == Visual::Notice {
        // A typical poll card: question, settings, voters, three options and the button.
        h += POLL_CARD_GAP + 250.0;
    }
    h
}

/// Blocks, separators, names, avatars, times, the status pill and the spacing of each row, from
/// the reference's block rules (docs/ui-message-view.md §3): a block is one sender's run, broken
/// by another sender, a system line, a new day or [`BLOCK_BREAK_MS`] of silence; a new day gets
/// a date separator and a long pause a time separator.
#[cfg(test)]
fn row_specs(messages: &[&Message], is_group: bool) -> Vec<RowSpec> {
    row_specs_with(messages, is_group, None, &HashSet::new())
}

/// [`row_specs`] with the "new messages" divider above the message with row id `divider`, and
/// the folded vote notices of `expanded` (the row ids of their last notices) shown in full.
fn row_specs_with(
    messages: &[&Message],
    is_group: bool,
    divider: Option<u64>,
    expanded: &HashSet<u64>,
) -> Vec<RowSpec> {
    let mut specs: Vec<RowSpec> = Vec::with_capacity(messages.len());
    let mut prev: Option<(&Message, Option<NaiveDate>)> = None;
    let mut clock = time_fmt::LocalClock::default();
    for m in messages {
        let date = clock.date(m.ts);
        let new_day = prev.is_none_or(|(_, d)| d != date);
        let pause = prev.map_or(0, |(p, _)| m.ts.millis() - p.ts.millis());
        let separator = if new_day {
            date.map(Separator::Day)
        } else if pause > BLOCK_BREAK_MS {
            clock.naive(m.ts).map(Separator::Time)
        } else {
            // The line that turns disappearing messages on or off brings a pill of its own
            // when no date or time pill is there (`a.vanishMode` of the original).
            crate::vanish_ui::separator_of(m.server_id.as_ref()).map(Separator::Vanish)
        };
        let notice = stands_alone(&m.body);
        // System lines stand alone: they end the block before them and start a new one after.
        let new_run = new_day
            || separator.is_some()
            || pause > BLOCK_BREAK_MS
            || notice
            || prev.is_none_or(|(p, _)| {
                p.sender != m.sender || p.outgoing != m.outgoing || stands_alone(&p.body)
            });
        specs.push(RowSpec {
            separator,
            new_run,
            sender: is_group && !m.outgoing && new_run && !notice,
            avatar: !m.outgoing && new_run && !notice,
            time: !notice,
            status: false,
            album: 0,
            hidden: false,
            gap: 0,
            divider: divider == Some(m.uid),
            album_caption: 0,
            more: false,
            card: None,
        });
        prev = Some((m, date));
    }
    for i in 1..specs.len() {
        // The time shows on the last row of each block.
        if !specs[i].new_run {
            specs[i - 1].time = false;
        }
        let (a, b) = (messages[i - 1], messages[i]);
        specs[i - 1].gap = if specs[i].separator.is_some() {
            0
        } else if stands_alone(&a.body) || stands_alone(&b.body) {
            GAP_BLOCK
        } else if a.sender == b.sender && a.outgoing == b.outgoing {
            GAP_SAME_SENDER
        } else {
            GAP_OTHER_SENDER
        };
    }
    for (id, at) in latest_poll_messages(messages) {
        specs[at].card = Some(id);
    }
    fold_poll_events(messages, &mut specs, expanded);
    group_albums(messages, &mut specs);
    mark_status_rows(messages, &mut specs);
    specs
}

/// Whether the own message `m`, followed by the row `next` (any kind), carries a status under
/// it: the official client's `shouldShowMessageStatus` (module `rJdt`, `J`, char 19214814).
/// A failed message always does. Otherwise, with a row after it, only a message still sending
/// does, and only when that row is not an own message in the same state (the last of a run of
/// sending messages); with nothing after it, the message does. So "Sent", "Received" and the
/// readers' avatars disappear as soon as anything follows, an incoming message included.
fn shows_status(m: &Message, next: Option<&Message>) -> bool {
    if !m.outgoing
        || matches!(m.body, MessageBody::Recalled | MessageBody::Call(_))
        || stands_alone(&m.body)
    {
        return false;
    }
    if matches!(m.status, DeliveryStatus::Failed { .. }) {
        return true;
    }
    match next {
        None => true,
        Some(n) if n.outgoing => m.status == DeliveryStatus::Pending && n.status != m.status,
        Some(_) => m.status == DeliveryStatus::Pending,
    }
}

/// Sets [`RowSpec::status`] by [`shows_status`]. An album is one item: it takes the status of
/// its last photo, and the item after it is the next one.
fn mark_status_rows(messages: &[&Message], specs: &mut [RowSpec]) {
    let mut i = 0;
    while i < messages.len() {
        if specs[i].hidden {
            i += 1;
            continue;
        }
        let end = (i + usize::from(specs[i].album.max(1))).min(messages.len());
        let mut next = end;
        while next < messages.len() && specs[next].hidden {
            next += 1;
        }
        specs[i].status = shows_status(messages[end - 1], messages.get(next).copied());
        i = end;
    }
}

/// Rows with no sender, avatar or time, centred in the log: system lines, and the card of a
/// created poll (Zalo PC shows it on its own, without the creator).
fn stands_alone(body: &MessageBody) -> bool {
    body.is_notice() || live_poll_id(body).is_some()
}

/// The poll a vote, change or close notice names.
fn poll_event_id(body: &MessageBody) -> Option<PollId> {
    match body {
        MessageBody::Poll(zalor_model::Poll {
            event: Some(_),
            poll_id,
            ..
        }) => *poll_id,
        _ => None,
    }
}

/// Poll notices of one poll that follow each other (nothing but notices of that poll between
/// them) and number more than [`FOLDED_POLL_EVENTS`] fold into the last one, which gets a
/// "View more" pill that shows the others. The folded rows have no height and no separator:
/// only the last one's is drawn. Zalo PC does the same (`GroupPollInfoManager`
/// `getContinuosPollInfoSection` / `getPollInfoShowStatus`, `max_info_msg_display` 2); a run
/// that has been expanded stays expanded while it grows.
fn fold_poll_events(messages: &[&Message], specs: &mut [RowSpec], expanded: &HashSet<u64>) {
    let mut i = 0;
    while i < messages.len() {
        let Some(poll) = poll_event_id(&messages[i].body) else {
            i += 1;
            continue;
        };
        let mut end = i + 1;
        while end < messages.len() && poll_event_id(&messages[end].body) == Some(poll) {
            end += 1;
        }
        let last = end - 1;
        let shown = expanded.contains(&messages[last].uid)
            || (last > i && expanded.contains(&messages[last - 1].uid));
        if end - i > FOLDED_POLL_EVENTS && !shown {
            let divider = (i..=last).any(|k| specs[k].divider);
            for spec in &mut specs[i..last] {
                spec.hidden = true;
                spec.separator = None;
                spec.divider = false;
                spec.gap = 0;
                spec.card = None;
            }
            specs[last].divider |= divider;
            specs[last].more = true;
        }
        i = end;
    }
}

/// Polls whose details are fetched at once for their cards (PC's fetch queue runs six).
const MAX_POLL_FETCHES: usize = 6;

/// Runs of at most this many notices of one poll are shown as they are (PC
/// `groupPoll.max_info_msg_display`).
const FOLDED_POLL_EVENTS: usize = 2;

/// The newest message of every poll in `messages`, by row: the poll's card is drawn under it
/// (PC `isShowPollCard`: the last message of the poll in the loaded list).
fn latest_poll_messages(messages: &[&Message]) -> HashMap<PollId, usize> {
    let mut latest = HashMap::new();
    for (at, m) in messages.iter().enumerate() {
        if let Some(id) = poll_event_id(&m.body) {
            latest.insert(id, at);
        }
    }
    latest
}

/// Consecutive photos of one album from one sender become one grid: the first row draws it
/// (`album` = the count), the others are hidden. The grid shows the time, and keeps the space
/// under it, of its last photo.
fn group_albums(messages: &[&Message], specs: &mut [RowSpec]) {
    let mut i = 0;
    while i < messages.len() {
        let Some(id) = parts::album_id(messages[i]) else {
            i += 1;
            continue;
        };
        let mut end = i + 1;
        while end < messages.len()
            && end - i < usize::from(u8::MAX)
            && parts::album_id(messages[end]) == Some(id)
            && messages[end].sender == messages[i].sender
        {
            end += 1;
        }
        if end - i > 1 {
            specs[i].album = u8::try_from(end - i).unwrap_or(u8::MAX);
            specs[i].album_caption = extras::album_caption_chars(&messages[i..end]);
            specs[i].time = specs[end - 1].time;
            specs[i].gap = specs[end - 1].gap;
            for spec in &mut specs[i + 1..end] {
                *spec = RowSpec {
                    separator: None,
                    new_run: false,
                    sender: false,
                    avatar: false,
                    time: false,
                    status: false,
                    album: 0,
                    hidden: true,
                    gap: 0,
                    divider: false,
                    album_caption: 0,
                    more: false,
                    card: None,
                };
            }
        }
        i = end;
    }
}

/// The text of a [`Visual::Text`] body, and whether it is a muted (italic, grey) line.
fn body_text(body: &MessageBody) -> (String, bool) {
    match body {
        MessageBody::Text(t) => (t.clone(), false),
        MessageBody::RichText(r) => (r.text.clone(), false),
        MessageBody::Call(c) => (
            format!("{} {}", icons::PHONE, crate::call_text::describe(c)),
            false,
        ),
        MessageBody::Recalled => (t("recall.placeholder").to_owned(), true),
        MessageBody::Unsupported { msg_type } if msg_type == "chat.vanish" => {
            (t("vanish.deleted").to_owned(), true)
        }
        MessageBody::Unsupported { msg_type } => {
            let known = match msg_type.as_str() {
                "chat.sync.theme" => "msg.theme_changed",
                "chat.video.memo" => "msg.video_memo",
                "chat.video.live.msg" => "msg.live_video",
                "chat.livelocation" => "msg.live_location",
                _ => return (zalor_model::unsupported_text(msg_type), true),
            };
            (t(known).to_owned(), true)
        }
        other => (other.preview_text(), false),
    }
}

pub(crate) use zalor_model::human_size;

/// Byte ranges of the links in `text`: `http://`, `https://` and `www.` up to whitespace, without
/// trailing punctuation.
pub(crate) fn find_links(text: &str) -> Vec<Range<usize>> {
    // Most messages have no link: skip the per-word scan for them.
    let marker = text.contains("://")
        || text
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"www."));
    if !marker {
        return Vec::new();
    }
    let mut links = Vec::new();
    let mut start = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let trimmed = word.trim_end();
        let lower = trimmed.to_ascii_lowercase();
        let offset = ["https://", "http://", "www."]
            .iter()
            .filter_map(|scheme| lower.find(scheme))
            .min();
        if let Some(offset) = offset
            && (offset == 0 || !trimmed.as_bytes()[offset - 1].is_ascii_alphanumeric())
        {
            let link = trimmed[offset..]
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"', '>']);
            let bare = ["https://", "http://", "www."]
                .iter()
                .any(|s| link.eq_ignore_ascii_case(s));
            if !bare {
                links.push(start + offset..start + offset + link.len());
            }
        }
        start += word.len();
    }
    links
}

/// The URL to open for a link found by [`find_links`].
pub(crate) fn link_url(link: &str) -> String {
    if link
        .get(..4)
        .is_some_and(|w| w.eq_ignore_ascii_case("www."))
    {
        format!("https://{link}")
    } else {
        link.to_owned()
    }
}

fn text_format(font: FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font,
        color,
        ..Default::default()
    }
}

/// Applies the "Text size in conversations" setting: every section's font and line height.
fn scale_text(job: &mut LayoutJob, scale: f32) {
    if (scale - 1.0).abs() < f32::EPSILON {
        return;
    }
    for section in &mut job.sections {
        let f = &mut section.format;
        f.font_id.size *= scale;
        f.line_height = f.line_height.map(|h| h * scale);
    }
}

/// The body as a layout job (15 px on 22 px lines), with links in the accent colour. Returns the job and
/// the links' character ranges.
fn body_job(text: &str, p: &Palette, max_width: f32) -> (LayoutJob, Vec<(Range<usize>, String)>) {
    let normal = TextFormat {
        line_height: Some(BODY_LINE),
        ..text_format(theme::regular(BODY_SIZE), p.text)
    };
    // Links in the accent colour; the reference underlines them only on hover.
    let link = TextFormat {
        color: p.primary,
        ..normal.clone()
    };
    let mut job = LayoutJob::default();
    let mut links = Vec::new();
    let mut at = 0;
    for range in find_links(text) {
        crate::emoji_art::append_text(&mut job, &text[at..range.start], 0.0, &normal);
        // Counted in the laid-out text: an emoticon takes more characters than its spelling.
        let chars_before = job.text.chars().count();
        job.append(&text[range.clone()], 0.0, link.clone());
        let chars = text[range.clone()].chars().count();
        links.push((
            chars_before..chars_before + chars,
            link_url(&text[range.clone()]),
        ));
        at = range.end;
    }
    crate::emoji_art::append_text(&mut job, &text[at..], 0.0, &normal);
    job.wrap.max_width = max_width;
    (job, links)
}

/// Font size at which a sprite is 40 points (sprites are 1.25 times the font: 40 px, `.emoji-sizer.larger`).
const BIG_EMOJI_FONT: f32 = 32.0;

/// The layout of a message that is only emoji (Unicode or emoticons) and whitespace, drawn large;
/// `None` for any other body.
fn big_emoji_job(body: &MessageBody, p: &Palette, max_width: f32) -> Option<LayoutJob> {
    let text = match body {
        MessageBody::Text(t) => t.as_str(),
        MessageBody::RichText(r) => r.text.as_str(),
        _ => return None,
    };
    crate::emoji_art::only_emoji(text)?;
    let format = TextFormat {
        line_height: Some(BIG_EMOJI_FONT * BODY_LINE / BODY_SIZE),
        ..text_format(theme::regular(BIG_EMOJI_FONT), p.text)
    };
    let mut job = LayoutJob::default();
    crate::emoji_art::append_text(&mut job, text.trim(), 0.0, &format);
    job.wrap.max_width = max_width;
    Some(job)
}

/// Gives every section of `job` the reference's line height for its size (CSS `line-height`:
/// egui centres the glyphs in it, like CSS half-leading), and drops the underline of links,
/// which the reference only shows on hover.
fn css_lines(job: &mut LayoutJob, p: &Palette) {
    for section in &mut job.sections {
        let f = &mut section.format;
        f.line_height = Some(f.font_id.size * BODY_LINE / BODY_SIZE);
        if f.color == p.primary && f.underline.color == p.primary {
            f.underline = Stroke::NONE;
        }
    }
}

/// A one-line label with a CSS line height.
fn line_job(text: &str, font: FontId, color: Color32, line: f32) -> LayoutJob {
    let mut job = crate::emoji_art::single_line(text, font, color);
    for section in &mut job.sections {
        section.format.line_height = Some(line);
    }
    job
}

/// The messages a row draws: its own, and for an album the photos its grid shows.
fn row_group<'a, 'b>(messages: &'a [&'b Message], row: usize, spec: RowSpec) -> &'a [&'b Message] {
    let album = usize::from(spec.album).max(1);
    &messages[row..(row + album).min(messages.len())]
}

/// [`layout_group`] for a single message.
#[cfg(test)]
fn layout_row(ui: &Ui, state: &State, m: &Message, spec: RowSpec, width: f32) -> RowLayout {
    layout_group(ui, state, &[m], spec, width)
}

#[expect(
    clippy::too_many_lines,
    reason = "measures every part of a row in one place"
)]
fn layout_group(
    ui: &Ui,
    state: &State,
    group: &[&Message],
    spec: RowSpec,
    width: f32,
) -> RowLayout {
    let m = group[0];
    let painter = ui.painter();
    let p = theme::palette(ui);
    let scale = crate::chat_prefs::get(ui.ctx()).text_scale();
    let max_bubble = max_bubble_width(width);
    let inner_max = max_bubble - 2.0 * PAD.x;

    let separator = spec.separator.map(|sep| {
        let today = time_fmt::local_date(time_fmt::now());
        let label = match (sep, today) {
            (Separator::Day(date), Some(today)) => time_fmt::day_label(date, today),
            (Separator::Day(date), None) => date.format("%d/%m/%Y").to_string(),
            (Separator::Time(at), Some(today)) => time_fmt::time_separator(at, today),
            (Separator::Time(at), None) => at.format("%H:%M %d/%m/%Y").to_string(),
            (Separator::Vanish(true), _) => t("vanish.sep_on").to_owned(),
            (Separator::Vanish(false), _) => t("vanish.sep_off").to_owned(),
        };
        painter.layout_no_wrap(label, theme::regular(PILL_TEXT), p.day_pill_text)
    });
    let mut visual = Visual::of(&m.body, spec, max_bubble);
    let album_caption = if matches!(visual, Visual::Album { .. }) {
        extras::album_caption(group)
    } else {
        None
    };
    let caption = (matches!(
        visual,
        Visual::Picture { sticker: false, .. } | Visual::Video { .. }
    ) && picture_caption(&m.body).is_some())
        || album_caption.is_some();
    let media = visual.is_media() && !caption;
    let sender_above = visual.is_media();
    let sender = spec.sender.then(|| {
        let mut job = line_job(
            state.display_name(&m.sender),
            theme::regular(NAME_SIZE),
            p.text_secondary,
            NAME_LINE,
        );
        job.wrap.max_width = if sender_above {
            max_bubble - 16.0
        } else {
            inner_max
        };
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        painter.layout_job(job)
    });
    let ttl_line = (visual == Visual::Notice)
        .then(|| crate::vanish_ui::event_line(state, m))
        .flatten();
    let (body, links) = match (visual, &m.body) {
        (Visual::Notice, body) if is_poll_event(body) => {
            let asked = match body {
                MessageBody::Poll(p) => p.question.as_str(),
                _ => "",
            };
            let (text, question) =
                poll_event_text(parts::notice_text(body).unwrap_or_default(), asked);
            let mut bold = Vec::new();
            let name = state.display_name(&m.sender);
            let you = t("chats.you");
            if !name.is_empty() && text.starts_with(name) {
                bold.push(0..name.len());
            } else if m.outgoing && text.starts_with(you) {
                bold.push(0..you.len());
            } else if m.outgoing && text.starts_with("You") {
                bold.push(0.."You".len());
            }
            bold.extend(question);
            (
                parts::notice_galley(painter, p, &text, width - POLL_PILL_EXTRA, &bold),
                Vec::new(),
            )
        }
        (Visual::Notice, _) if let Some(line) = &ttl_line => {
            let bold: Vec<_> = line.bold.clone().into_iter().collect();
            (
                parts::notice_galley(painter, p, &line.text, width - VANISH_PILL_EXTRA, &bold),
                Vec::new(),
            )
        }
        (Visual::Notice, body) => {
            let text = parts::notice_text(body).unwrap_or_default();
            let bold = notice_bold(state, m, text);
            (
                parts::notice_galley(painter, p, text, width, &bold),
                Vec::new(),
            )
        }
        // A message of only emoji (`card--emoji`): the pictures at 40 px, with no limit on how
        // many (`MessageTextContent._countEmoji`, docs/re/emoji.md).
        (Visual::Text, body) if let Some(mut job) = big_emoji_job(body, p, inner_max) => {
            css_lines(&mut job, p);
            scale_text(&mut job, scale);
            (painter.layout_job(job), Vec::new())
        }
        // Text bodies, plain or formatted: styles, mentions, links and emoticons, drawn by the
        // composer's renderer (composer::styled) so sent and received text look the same.
        (Visual::Text, body)
            if let Some((mut job, links)) = crate::composer::styled::message_job(
                body,
                p,
                ui.visuals().dark_mode,
                inner_max,
            ) =>
        {
            css_lines(&mut job, p);
            scale_text(&mut job, scale);
            (painter.layout_job(job), links)
        }
        (Visual::Text, body) => {
            let (text, muted) = body_text(body);
            if muted {
                let mut job = parts::muted_job(&text, p, inner_max);
                css_lines(&mut job, p);
                scale_text(&mut job, scale);
                (painter.layout_job(job), Vec::new())
            } else {
                let (mut job, links) = body_job(&text, p, inner_max);
                scale_text(&mut job, scale);
                (painter.layout_job(job), links)
            }
        }
        // An album's caption, under the grid and as wide as it.
        (Visual::Album { size }, _) if let Some(text) = album_caption => {
            let (mut job, links) = body_job(
                text,
                p,
                (size.x.max(CAPTION_MIN_WIDTH) - 2.0 * CAPTION_PAD_X).min(inner_max),
            );
            scale_text(&mut job, scale);
            (painter.layout_job(job), links)
        }
        // A photo's or video's caption, under the picture and as wide as it.
        (Visual::Picture { size, .. } | Visual::Video { size }, body) if caption => {
            let (mut job, links) = body_job(
                picture_caption(body).unwrap_or_default(),
                p,
                (size.x.max(CAPTION_MIN_WIDTH) - 2.0 * CAPTION_PAD_X).min(inner_max),
            );
            scale_text(&mut job, scale);
            (painter.layout_job(job), links)
        }
        _ => (painter.layout_job(LayoutJob::default()), Vec::new()),
    };
    // A poll the group board has is drawn live (votes, results); otherwise the static card.
    let live = live_poll_id(&m.body).and_then(|id| state.group_tools().find_poll(id));
    let live_poll = live.map(|poll| poll.id);
    let card = if let Some(poll) = live {
        let w = (cards::CARD_WIDTH - 2.0 * cards::CARD_PAD)
            .min(max_bubble - 2.0 * cards::CARD_PAD)
            .max(160.0);
        let h = cards::poll_widget_height(ui, poll, time_fmt::now(), w);
        visual = Visual::Card { size: vec2(w, h) };
        None
    } else if let Visual::Card { .. } = visual {
        let card = parts::card_layout(painter, p, &m.body, inner_max);
        visual = Visual::Card {
            size: card.as_ref().map_or(Vec2::ZERO, |c| c.size),
        };
        card
    } else {
        None
    };
    let voice_text = crate::voice_text_ui::layout(painter, p, state, &m.body, inner_max);
    if let (Visual::File { size }, Some(g)) = (&mut visual, &voice_text) {
        size.y += crate::voice_text_ui::GAP + g.size().y;
    }
    let quote = visual == Visual::Text && parts::quote_of(&m.body).is_some();
    let urgency = m
        .body
        .urgency()
        .filter(|_| visual == Visual::Text || caption);
    let poll_pill = visual == Visual::Notice && is_poll_event(&m.body);
    let poll_link = (visual == Visual::Notice)
        .then(|| poll_event_id(&m.body))
        .flatten()
        .map(|id| {
            (
                painter.layout_no_wrap(t("parts.view").to_owned(), theme::regular(13.0), p.primary),
                id,
            )
        });
    let change_link = ttl_line.as_ref().filter(|l| l.change).map(|_| {
        painter.layout_no_wrap(
            t("vanish.change").to_owned(),
            theme::regular(13.0),
            p.primary,
        )
    });
    let more = spec.more.then(|| {
        painter.layout_no_wrap(
            t("parts.view_more").to_owned(),
            theme::regular(14.0),
            p.primary,
        )
    });
    // The poll's card under its newest notice, when the poll is known.
    let poll_card = (visual == Visual::Notice)
        .then_some(spec.card)
        .flatten()
        .and_then(|id| {
            let poll = state.group_tools().find_poll(id)?;
            let w = (cards::CARD_WIDTH - 2.0 * cards::CARD_PAD)
                .min(max_bubble - 2.0 * cards::CARD_PAD)
                .max(160.0);
            Some((id, vec2(w, cards::poll_card_height(ui, poll, w))))
        });
    if matches!(visual, Visual::Notice | Visual::Hidden) {
        let bubble = if visual == Visual::Notice {
            if poll_pill {
                let link = poll_link
                    .as_ref()
                    .map_or(0.0, |(g, _)| POLL_LINK_GAP + g.size().x);
                vec2(
                    POLL_PILL_LEAD + body.size().x + link + POLL_PILL_TRAIL,
                    body.size().y + 12.0,
                )
            } else if ttl_line.is_some() {
                let link = change_link
                    .as_ref()
                    .map_or(0.0, |g| POLL_LINK_GAP + g.size().x);
                vec2(
                    POLL_PILL_LEAD + body.size().x + link + POLL_PILL_TRAIL,
                    body.size().y + 12.0,
                )
            } else if notice_avatar(state, m) {
                // The actor's avatar: 8 px in, 24 px wide, 8 px before the text, 14 px after.
                vec2(
                    body.size().x + 54.0,
                    (body.size().y + 12.0).max(NOTICE_AVATAR_HEIGHT),
                )
            } else {
                // 6 px above and below, 8 px left and 12 px right of the text.
                body.size() + vec2(20.0, 12.0)
            }
        } else {
            Vec2::ZERO
        };
        return RowLayout {
            visual,
            separator,
            sender: None,
            sender_above: false,
            body,
            links,
            meta: None,
            reactions: None,
            status: None,
            receipt: None,
            card: None,
            quote: false,
            caption: false,
            live_poll: None,
            framed: false,
            pad: Vec2::ZERO,
            bubble,
            below: poll_card.map_or(0.0, |(_, s)| POLL_CARD_GAP + s.y + 2.0 * cards::CARD_PAD),
            gap: f32::from(spec.gap),
            divider: spec.divider,
            poll_pill,
            poll_link,
            vanish_line: ttl_line.is_some(),
            ttl_link: change_link,
            ttl_mark: None,
            more,
            poll_card,
        };
    }
    // A disappearing message keeps room before its time for the countdown circle.
    let ttl = state.message_ttl(m);
    let mark_gap = if ttl > 0 && spec.time {
        painter
            .layout_no_wrap(
                TTL_MARK_PAD.to_owned(),
                theme::regular(TIME_SIZE),
                p.time_text,
            )
            .size()
            .x
    } else {
        0.0
    };
    let ttl_mark = (mark_gap > 0.0).then_some((mark_gap, ttl));
    let meta = spec.time.then(|| {
        painter.layout_job(line_job(
            &format!(
                "{}{}",
                if mark_gap > 0.0 { TTL_MARK_PAD } else { "" },
                time_fmt::clock(m.ts)
            ),
            theme::regular(TIME_SIZE),
            p.time_text,
            TIME_LINE,
        ))
    });
    let reactions = reactions::chip_width(ui, &m.reactions);
    let receipt = if spec.status {
        crate::presence::status_kind(state, m)
    } else {
        None
    };
    let status = receipt.and_then(crate::presence::status_text).map(|text| {
        let color = if receipt == Some(ReceiptLabel::Failed) {
            Color32::WHITE
        } else {
            p.day_pill_text
        };
        painter.layout_job(line_job(&text, theme::regular(TIME_SIZE), color, TIME_LINE))
    });

    let framed = !media;
    let pad = match visual {
        Visual::Card { .. } if live_poll.is_some() => Vec2::splat(cards::CARD_PAD),
        Visual::Text | Visual::File { .. } | Visual::Card { .. } => PAD,
        _ => Vec2::ZERO,
    };
    let mut inner = match visual {
        Visual::Text => body.size(),
        Visual::Picture { size, .. }
        | Visual::Album { size }
        | Visual::Video { size }
        | Visual::File { size }
        | Visual::Card { size } => size,
        Visual::Notice | Visual::Hidden => Vec2::ZERO,
    };
    if caption {
        inner.x = inner.x.max(body.size().x + 2.0 * CAPTION_PAD_X);
        inner.y += CAPTION_TOP + body.size().y + CAPTION_BOTTOM;
        if let Some(meta) = &meta {
            inner.x = inner.x.max(meta.size().x + 2.0 * CAPTION_PAD_X);
            inner.y += TIME_GAP + meta.size().y;
        }
    }
    if let Some(u) = urgency {
        inner.x = inner.x.max(crate::urgency_ui::width(painter, u));
        inner.y += crate::urgency_ui::HEIGHT + crate::urgency_ui::GAP;
    }
    if quote {
        inner.x = inner
            .x
            .max(inner_max.min(quote_width(painter, state, &m.body)));
        inner.y += QUOTE_HEIGHT + QUOTE_GAP;
    }
    if !sender_above && let Some(s) = &sender {
        inner.x = inner.x.max(s.size().x);
        inner.y += s.size().y + NAME_GAP;
    }
    if framed
        && !caption
        && let Some(meta) = &meta
    {
        inner.x = inner.x.max(meta.size().x);
        inner.y += TIME_GAP + meta.size().y;
    }
    let mut bubble = inner + 2.0 * pad;
    if visual == Visual::Text {
        bubble.x = bubble.x.max(MIN_TEXT_BUBBLE);
    }
    RowLayout {
        visual,
        separator,
        sender,
        sender_above,
        body,
        links,
        meta,
        reactions,
        status,
        receipt,
        card,
        quote,
        caption,
        live_poll,
        framed,
        pad,
        bubble,
        below: below_height(m, spec, media),
        gap: f32::from(spec.gap),
        divider: spec.divider,
        poll_pill: false,
        poll_link: None,
        vanish_line: false,
        ttl_link: None,
        ttl_mark,
        more,
        poll_card: None,
    }
}

/// The width the quote block of a reply needs: its text left (11), the longer of the quoted
/// name and line, and 8 on the right (an attached picture takes 48 more).
fn quote_width(painter: &egui::Painter, state: &State, body: &MessageBody) -> f32 {
    let Some(quote) = parts::quote_of(body) else {
        return 0.0;
    };
    let name = quote
        .sender
        .as_ref()
        .map_or(t("common.reply"), |s| state.display_name(s));
    let first = quote.text.lines().next().unwrap_or_default();
    let head = painter
        .layout_no_wrap(name.to_owned(), theme::semibold(13.0), Color32::BLACK)
        .size()
        .x;
    let line = painter
        .layout_no_wrap(first.to_owned(), theme::regular(13.0), Color32::BLACK)
        .size()
        .x;
    let thumb = if quote.thumb_url.is_some() { 48.0 } else { 0.0 };
    (11.0 + thumb + head.max(line) + 8.0).max(MIN_QUOTE_WIDTH)
}

/// Corner radius of a poll's card.
const POLL_CARD_RADIUS: u8 = 12;
/// Between a poll notice and the card under it (PC `mt-16`).
const POLL_CARD_GAP: f32 = 16.0;

/// Where the "View more" clicks of the frame are left for [`MessageLog::show`].
fn expand_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-expand")
}

/// The chart icon of a poll notice: three outlined bars in green, 14 px wide, whose left edge is
/// at `left_centre.x` and whose baseline is 5 px under `left_centre.y`.
fn paint_poll_icon(painter: &egui::Painter, left_centre: Pos2) {
    let green = Color32::from_rgb(0x34, 0xb7, 0x63);
    let base = left_centre.y + 4.8;
    for (dx, width, height) in [(0.0, 3.8, 10.8), (5.4, 4.0, 14.6), (11.1, 3.4, 7.8)] {
        let bar = Rect::from_min_size(
            Pos2::new(left_centre.x + dx, base - height),
            vec2(width, height),
        );
        painter.rect_stroke(
            bar,
            CornerRadius::same(2),
            Stroke::new(1.2, green),
            egui::StrokeKind::Inside,
        );
    }
}

/// The pill of a notice that names who did it is 36 px tall with their avatar in it.
const NOTICE_AVATAR_HEIGHT: f32 = 36.0;

/// A poll notice's pill: the green chart icon 10 px in and 14 wide, 11 px before the text; the
/// "View" link 10 px after it; 10 px after the link. The text wraps this much narrower than a
/// plain notice.
const POLL_PILL_LEAD: f32 = 35.0;
const POLL_LINK_GAP: f32 = 10.0;
const POLL_PILL_TRAIL: f32 = 10.0;
const POLL_PILL_EXTRA: f32 = 80.0;
/// A question longer than this is cut in a poll notice and ends in an ellipsis (PC
/// `groupPoll.max_info_msg_question_length`) ...
const POLL_NOTICE_QUESTION: usize = 50;
/// ... as is one with more lines than this (`max_info_msg_lines`).
const POLL_NOTICE_LINES: usize = 2;
/// The "View more" pill above a folded poll notice: its height, and with the room under it.
const MORE_HEIGHT: f32 = 30.0;
const MORE_BLOCK: f32 = MORE_HEIGHT + 17.0;

/// A vote, change or close notice of a poll.
fn is_poll_event(body: &MessageBody) -> bool {
    matches!(
        body,
        MessageBody::Poll(zalor_model::Poll { event: Some(_), .. })
    )
}

/// A poll question as a notice shows it (PC `getDisplayEllipsisText(question, 2, 50)`): at
/// most [`POLL_NOTICE_LINES`] lines; one longer than [`POLL_NOTICE_QUESTION`] characters is cut
/// at a word and ends in " ...".
fn poll_question_text(question: &str) -> String {
    let lines: Vec<&str> = question.split('\n').collect();
    let mut shown = if lines.len() > POLL_NOTICE_LINES {
        lines[..POLL_NOTICE_LINES].join("\n")
    } else {
        question.to_owned()
    };
    if shown.chars().count() > POLL_NOTICE_QUESTION {
        let mut kept = String::new();
        for word in shown.split(' ') {
            if kept.chars().count() + word.chars().count() >= POLL_NOTICE_QUESTION {
                break;
            }
            kept.push(' ');
            kept.push_str(word);
        }
        shown = if kept.is_empty() {
            shown.chars().take(POLL_NOTICE_QUESTION).collect()
        } else {
            kept.trim().to_owned()
        };
    }
    if shown.len() == question.len() {
        shown
    } else {
        format!("{shown} ...")
    }
}

/// A poll notice's text with its question (`question`, else what follows the first ": ") cut
/// as [`poll_question_text`] does, and the byte range of the question in the result.
fn poll_event_text(text: &str, question: &str) -> (String, Option<Range<usize>>) {
    let at = if question.is_empty() {
        text.find(": ").map(|i| i + 2)
    } else {
        text.find(question)
    };
    let Some(at) = at else {
        return (text.to_owned(), None);
    };
    let full = if question.is_empty() {
        text[at..].trim()
    } else {
        question
    };
    let shown = poll_question_text(full);
    let end = if question.is_empty() {
        text.len()
    } else {
        at + question.len()
    };
    let out = format!("{}{shown}{}", &text[..at], &text[end..]);
    (out, Some(at..at + shown.len()))
}

/// Whether a notice leads with its actor (the sender's name, or "You" for the account): it then
/// gets the actor's avatar in its pill.
fn notice_avatar(state: &State, m: &Message) -> bool {
    if m.sender.as_str().is_empty()
        || is_poll_event(&m.body)
        || m.server_id
            .as_ref()
            .is_some_and(|id| zalor_model::vanish::parse_event_id(id).is_some())
    {
        return false;
    }
    let Some(text) = parts::notice_text(&m.body) else {
        return false;
    };
    text.starts_with(state.display_name(&m.sender))
        || (m.outgoing && text.starts_with(t("chats.you")))
}

/// The picture of a notice's actor: their profile's, or the account's own.
fn notice_avatar_url<'a>(state: &'a State, m: &Message) -> Option<&'a str> {
    state
        .profile(&m.sender)
        .and_then(|p| p.avatar_url.as_deref())
        .or_else(|| {
            state
                .account()
                .filter(|a| a.user_id == m.sender)
                .and_then(|a| a.avatar_url.as_deref())
        })
}

/// Byte ranges of a notice that are names, drawn semibold: the actor at the start and whoever
/// follows the last " by ".
fn notice_bold(state: &State, m: &Message, text: &str) -> Vec<std::ops::Range<usize>> {
    let mut bold = Vec::new();
    let name = state.display_name(&m.sender);
    if !name.is_empty() && text.starts_with(name) {
        bold.push(0..name.len());
    }
    if let Some(at) = text.rfind(" by ") {
        let from = at + 4;
        if from < text.len() {
            bold.push(from..text.len());
        }
    }
    bold
}

/// Whether the top of the log is the group intro: a group whose history starts on screen.
fn has_intro(window: &MessageWindow, group: bool) -> bool {
    group && !window.has_older() && !window.is_loading_older() && window.notice().is_none()
}

fn header_height(window: &MessageWindow, group: bool) -> f32 {
    if has_intro(window, group) {
        INTRO_HEIGHT
    } else {
        HEADER
    }
}

fn paint_header(ui: &Ui, state: &State, conv: &ConvId, window: &MessageWindow, rect: Rect) {
    let group = state
        .conversation(conv)
        .filter(|c| c.is_group())
        .map(|c| (c.name.clone(), c.kind.clone()));
    if let Some((name, kind)) = group
        && has_intro(window, true)
    {
        paint_intro(ui, state, conv, &name, &kind, rect);
        return;
    }
    let text = if let Some(notice) = window.notice() {
        notice
    } else if window.is_loading_older() {
        t("conv.loading_older")
    } else if window.has_older() {
        ""
    } else {
        t("conv.beginning")
    };
    if !text.is_empty() {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            theme::regular(12.0),
            theme::palette(ui).text_secondary,
        );
    }
}

/// The group's name and up to seven member avatars in two rows of four, the last cell being
/// "+N" when there are more members than cells.
fn paint_intro(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    name: &str,
    kind: &zalor_model::ConversationKind,
    rect: Rect,
) {
    let p = theme::palette(ui);
    let total = match kind {
        zalor_model::ConversationKind::Group { member_count } => *member_count as usize,
        zalor_model::ConversationKind::Direct { .. } => 0,
    };
    ui.painter().text(
        Pos2::new(rect.center().x, rect.min.y + 26.0),
        Align2::CENTER_CENTER,
        name,
        theme::semibold(22.0),
        p.text,
    );
    // Who to show: the loaded member list, else the first members the chat list carries.
    let people: Vec<(String, String, Option<String>)> =
        if let Some(members) = state.composer().members(conv) {
            members
                .members
                .iter()
                .take(INTRO_CELLS)
                .map(|u| {
                    (
                        state.display_name(u).to_owned(),
                        u.as_str().to_owned(),
                        state.profile(u).and_then(|p| p.avatar_url.clone()),
                    )
                })
                .collect()
        } else {
            state
                .conversation(conv)
                .map(|c| {
                    c.top_members
                        .iter()
                        .map(|m| {
                            (
                                m.name.clone(),
                                m.user_id.as_str().to_owned(),
                                m.avatar_url.clone(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
    let shown = if total > INTRO_CELLS || total == 0 {
        people.len().min(INTRO_CELLS - 1)
    } else {
        people.len().min(INTRO_CELLS)
    };
    let more = total.saturating_sub(shown);
    let cells = shown + usize::from(more > 0 && shown < INTRO_CELLS);
    let pitch = 70.0;
    for i in 0..cells {
        let (row, col) = (i / 4, i % 4);
        #[expect(clippy::cast_precision_loss, reason = "four columns")]
        let center = Pos2::new(
            rect.center().x + (col as f32 - 1.5) * pitch,
            rect.min.y + 84.0 + row as f32 * 71.0,
        );
        if let Some((name, id, url)) = people.get(i).filter(|_| i < shown) {
            avatar::Avatar::new(name, id).url(url.as_deref()).paint(
                ui,
                state,
                center,
                INTRO_AVATAR,
            );
        } else {
            ui.painter()
                .circle_filled(center, INTRO_AVATAR / 2.0, p.input_bg);
            ui.painter().circle_stroke(
                center,
                INTRO_AVATAR / 2.0 - 0.5,
                Stroke::new(1.0, p.divider),
            );
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                format!("+{more}"),
                theme::regular(26.0),
                p.text_secondary,
            );
        }
    }
}

/// A pill `height` tall and at least `min_width` wide, centred on `center`.
fn paint_pill(
    ui: &Ui,
    galley: &Arc<Galley>,
    center: Pos2,
    height: f32,
    min_width: f32,
    fill: Color32,
) -> Rect {
    let size = vec2((galley.size().x + 2.0 * 10.0).max(min_width), height);
    // The translucent fill, pre-blended over the page: a translucent shape would come out with
    // a darker line along its top and bottom edge. On whole pixels.
    let fill = theme::palette(ui).page_bg.blend(fill);
    let ppp = ui.pixels_per_point();
    let min = Rect::from_center_size(center, size).min;
    let pill = Rect::from_min_size(
        Pos2::new((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp),
        size,
    );
    ui.painter()
        .rect_filled(pill, CornerRadius::from(height / 2.0), fill);
    ui.painter().galley(
        pill.center() - galley.size() / 2.0,
        galley.clone(),
        Color32::PLACEHOLDER,
    );
    pill
}

/// A bubble's fill with the reference's shadow: a faint halo and a 1 px line under it (and the
/// dark theme's inset ring).
fn paint_bubble_frame(ui: &Ui, rect: Rect, fill: Color32, corner: u8) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let radius = CornerRadius::same(corner);
    painter.rect_filled(
        rect.expand(1.0),
        CornerRadius::same(corner + 1),
        p.bubble_halo,
    );
    painter.rect_filled(rect.translate(vec2(0.0, 1.0)), radius, p.bubble_shadow);
    painter.rect_filled(rect, radius, fill);
    if let Some(inset) = p.bubble_inset {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, inset),
            egui::StrokeKind::Inside,
        );
    }
}

/// Paints the row of `group[0]`; `group` is the row's message and, for an album, the rows its
/// grid shows.
#[expect(clippy::too_many_lines, reason = "every kind of row")]
#[expect(clippy::too_many_arguments, reason = "one row's paint inputs")]
fn paint_row(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    group: &[&Message],
    spec: RowSpec,
    layout: &RowLayout,
    rect: Rect,
    buttons: &mut Vec<ReactButton>,
) -> Vec<LogAction> {
    let m = group[0];
    let p = theme::palette(ui);
    let painter = ui.painter();
    let mut y = rect.min.y;
    if let Some(sep) = &layout.separator {
        paint_pill(
            ui,
            sep,
            Pos2::new(rect.center().x, y + SEPARATOR_MARGIN + PILL_HEIGHT / 2.0),
            PILL_HEIGHT,
            PILL_MIN_WIDTH,
            p.day_pill,
        );
        y += SEPARATOR;
    }
    if layout.divider {
        extras::paint_divider(
            ui,
            Rect::from_min_size(
                Pos2::new(rect.min.x, y),
                vec2(rect.width(), extras::DIVIDER_HEIGHT),
            ),
        );
        y += extras::DIVIDER_HEIGHT;
    }
    if let Some(more) = &layout.more {
        // Folded poll notices: a white pill that shows them.
        let pill = Rect::from_center_size(
            Pos2::new(rect.center().x, y + MORE_HEIGHT / 2.0),
            vec2(more.size().x + 28.0, MORE_HEIGHT),
        );
        painter.rect_filled(pill, CornerRadius::from(MORE_HEIGHT / 2.0), p.notice_bg);
        painter.galley(
            pill.center() - more.size() / 2.0,
            more.clone(),
            Color32::PLACEHOLDER,
        );
        let click = ui
            .interact(pill, ui.scope_id().with(("more", m.uid)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if click.clicked() {
            ui.data_mut(|d| {
                d.get_temp_mut_or_default::<Vec<u64>>(expand_id())
                    .push(m.uid);
            });
            ui.ctx().request_repaint();
        }
        y += MORE_BLOCK;
    }
    match layout.visual {
        Visual::Hidden => return Vec::new(),
        Visual::Notice => {
            let mut actions = Vec::new();
            let pill = Rect::from_center_size(
                Pos2::new(rect.center().x, y + layout.bubble.y / 2.0),
                layout.bubble,
            );
            painter.rect_filled(
                pill,
                CornerRadius::same(if pill.height() <= NOTICE_AVATAR_HEIGHT + 0.5 {
                    18
                } else {
                    16
                }),
                p.notice_bg,
            );
            let mut center = pill.center();
            if notice_avatar(state, m) {
                // The actor's avatar, with the text to its right.
                let at = Pos2::new(pill.min.x + 8.0 + 12.0, pill.center().y);
                avatar::Avatar::new(state.display_name(&m.sender), m.sender.as_str())
                    .url(notice_avatar_url(state, m))
                    .paint(ui, state, at, 24.0);
                center.x = pill.min.x + 40.0 + layout.body.size().x / 2.0;
            }
            if layout.poll_pill {
                paint_poll_icon(painter, Pos2::new(pill.min.x + 10.0, pill.center().y));
                center.x = pill.min.x + POLL_PILL_LEAD + layout.body.size().x / 2.0;
            }
            if layout.vanish_line {
                crate::widgets::thin_glyph(
                    painter,
                    Pos2::new(pill.min.x + 16.0, pill.center().y),
                    crate::vanish_ui::STOPWATCH,
                    16.0,
                    p.text_secondary,
                );
                center.x = pill.min.x + POLL_PILL_LEAD + layout.body.size().x / 2.0;
            }
            // A centred galley's rect is not anchored at its origin: place its centre, not its
            // top-left, on the pill's centre.
            let notice_at = center - layout.body.rect.center().to_vec2();
            painter.galley(notice_at, layout.body.clone(), Color32::PLACEHOLDER);
            crate::emoji_art::paint(painter, &layout.body, notice_at, p.text_secondary);
            if let Some(link) = &layout.ttl_link {
                let at = Rect::from_min_size(
                    Pos2::new(
                        pill.min.x + POLL_PILL_LEAD + layout.body.size().x + POLL_LINK_GAP,
                        pill.center().y - link.size().y / 2.0,
                    ),
                    link.size(),
                );
                painter.galley(at.min, link.clone(), Color32::PLACEHOLDER);
                let click = ui
                    .interact(
                        at.expand(4.0),
                        ui.scope_id().with(("ttl-change", m.uid)),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if click.clicked() {
                    crate::vanish_ui::request(ui.ctx(), conv);
                }
            }
            if let Some((link, poll)) = &layout.poll_link {
                let at = Rect::from_min_size(
                    Pos2::new(
                        pill.min.x + POLL_PILL_LEAD + layout.body.size().x + POLL_LINK_GAP,
                        pill.center().y - link.size().y / 2.0,
                    ),
                    link.size(),
                );
                painter.galley(at.min, link.clone(), Color32::PLACEHOLDER);
                let click = ui
                    .interact(
                        at.expand(4.0),
                        ui.scope_id().with(("poll-view", m.uid)),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if click.clicked() {
                    actions.push(LogAction::Poll {
                        poll: *poll,
                        action: PollAction::Details,
                    });
                }
            }
            if let Some((id, size)) = layout.poll_card
                && let Some(poll) = state.group_tools().find_poll(id)
            {
                let outer =
                    Rect::from_center_size(Pos2::ZERO, size + Vec2::splat(2.0 * cards::CARD_PAD));
                let outer = outer.translate(
                    Pos2::new(rect.center().x, pill.max.y + POLL_CARD_GAP).to_vec2()
                        + vec2(0.0, outer.height() / 2.0),
                );
                paint_bubble_frame(ui, outer, p.bubble_other, POLL_CARD_RADIUS);
                actions.extend(paint_live_poll(
                    ui,
                    m,
                    poll,
                    outer.shrink(cards::CARD_PAD),
                    true,
                ));
            }
            return actions;
        }
        _ => {}
    }

    let x = if layout.live_poll.is_some() || live_poll_id(&m.body).is_some() {
        // The poll's card stands in the middle of the log.
        rect.center().x - layout.bubble.x / 2.0
    } else if m.outgoing {
        rect.max.x - EDGE - layout.bubble.x
    } else {
        rect.min.x + EDGE + AVATAR_COLUMN
    };
    let admin = admin_role(state, conv, m).filter(|_| live_poll_id(&m.body).is_none());
    if spec.avatar {
        let center = Pos2::new(rect.min.x + EDGE + AVATAR / 2.0, y + AVATAR / 2.0);
        avatar::Avatar::new(state.display_name(&m.sender), m.sender.as_str())
            .url(
                state
                    .profile(&m.sender)
                    .and_then(|p| p.avatar_url.as_deref()),
            )
            .badge(admin.and_then(crate::group_admin::badge_of))
            .paint(ui, state, center, AVATAR);
    }
    if layout.sender_above
        && let Some(sender) = &layout.sender
    {
        let pill = Rect::from_min_size(Pos2::new(x, y), vec2(sender.size().x + 16.0, NAME_LINE));
        painter.rect_filled(pill, CornerRadius::from(NAME_LINE / 2.0), p.notice_bg);
        crate::emoji_art::paint_galley(
            painter,
            Pos2::new(x + 8.0, pill.center().y - sender.size().y / 2.0),
            sender,
            p.text_secondary,
        );
        y += NAME_LINE + NAME_GAP;
    }

    let bubble = Rect::from_min_size(Pos2::new(x, y), layout.bubble);
    if layout.framed {
        let fill = if m.outgoing {
            p.bubble_own
        } else {
            p.bubble_other
        };
        paint_bubble_frame(
            ui,
            bubble,
            fill,
            if live_poll_id(&m.body).is_some() {
                POLL_CARD_RADIUS
            } else {
                RADIUS
            },
        );
    }
    if admin.is_some() {
        // `.card.admin`: a 1 px `--border-highlight` outline around the bubble or the media.
        painter.rect_stroke(
            bubble,
            CornerRadius::same(RADIUS),
            Stroke::new(1.0, p.admin_border),
            egui::StrokeKind::Outside,
        );
    }
    // Text bubbles also take drags (selecting text); the rest only clicks. A finger's drag
    // scrolls, except in the bubble "Select text" is on.
    let drag_selects = !msg_select::touch_input(ui.ctx())
        || msg_select::text_mode(ui.ctx()).is_some_and(|(_, uid)| uid == m.uid);
    let sense = if matches!(layout.visual, Visual::Text) && drag_selects {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    // Under the bubble, so only the row's free space beside it is left to this.
    let beside = ui.interact(rect, ui.scope_id().with(("beside", m.uid)), Sense::click());
    if beside.clicked() {
        set_tapped(ui.ctx(), None);
    }
    let response = ui.interact(bubble, ui.scope_id().with(("bubble", m.uid)), sense);
    let mut actions = paint_bubble_text(ui, state, conv, group, layout, bubble, &response);
    actions.extend(paint_below(ui, state, m, spec, layout, bubble));
    if msg_select::multi_active(ui.ctx()) {
        // Selection mode: the whole row toggles; no hover buttons or menu.
        msg_select::row_overlay(ui, m.uid, rect, bubble);
        return actions;
    }
    if response.clicked() && msg_select::touch_input(ui.ctx()) {
        set_tapped(ui.ctx(), Some(m.uid));
    }
    actions.extend(hover_actions(
        ui, state, conv, m, bubble, &response, buttons,
    ));
    // "Double click near a message to reply": beside the bubble, or in a text bubble off its
    // text (a double click on the text selects a word).
    let off_text = matches!(layout.visual, Visual::Text)
        && response.double_clicked()
        && response
            .interact_pointer_pos()
            .is_some_and(|p| !text_area(layout, bubble).contains(p));
    if (beside.double_clicked() || off_text)
        && m.server_id.is_some()
        && !matches!(m.body, MessageBody::Recalled)
        && crate::msg_menu::double_click_reply(ui.ctx())
    {
        actions.push(LogAction::Reply(m.uid));
    }
    actions
}

fn tapped_id() -> egui::Id {
    egui::Id::unique("zalor-tapped-bubble")
}

/// The bubble a finger last tapped, which shows its react button as a hovered one does.
fn tapped(ctx: &egui::Context) -> Option<u64> {
    ctx.data(|d| d.get_temp::<Option<u64>>(tapped_id()))
        .flatten()
}

fn set_tapped(ctx: &egui::Context, uid: Option<u64>) {
    ctx.data_mut(|d| d.insert_temp(tapped_id(), uid));
}

/// Where a text bubble's words are painted: under the sender name and the quote.
fn text_area(layout: &RowLayout, bubble: Rect) -> Rect {
    let mut y = bubble.min.y + layout.pad.y;
    if !layout.sender_above
        && let Some(sender) = &layout.sender
    {
        y += sender.size().y + NAME_GAP;
    }
    if layout.quote {
        y += QUOTE_HEIGHT + QUOTE_GAP;
    }
    Rect::from_min_size(
        Pos2::new(bubble.min.x + layout.pad.x, y),
        layout.body.size(),
    )
}

/// The role of `m`'s sender when `conv` highlights the owner's and admins' messages
/// (`signAdminMsg`) and the sender is one of them; `None` otherwise. The official log then
/// outlines the bubble and puts the role's key on the avatar (`groupKey creator` / `admin`).
fn admin_role(state: &State, conv: &ConvId, m: &Message) -> Option<zalor_model::group_admin::Role> {
    if !state.group_settings(conv).sign_admin_msg {
        return None;
    }
    let role = state.role_of(conv, &m.sender);
    role.is_admin().then_some(role)
}

/// The layout document a widget message points at, if any.
fn widget_url(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Template(t) if t.kind == zalor_model::TemplateKind::Widget => {
            t.data_url.as_deref()
        }
        _ => None,
    }
}

/// The id of the poll a created-poll message names, if any.
fn live_poll_id(body: &MessageBody) -> Option<PollId> {
    match body {
        MessageBody::Poll(zalor_model::Poll {
            event: None,
            poll_id: Some(id),
            ..
        }) => Some(*id),
        _ => None,
    }
}

/// A poll bubble's live widget in `rect`, in a child ui of its own.
fn paint_live_poll(
    ui: &Ui,
    m: &Message,
    poll: &zalor_model::group_tools::Poll,
    rect: Rect,
    card: bool,
) -> Option<LogAction> {
    let mut child = Ui::new(
        ui.ctx().clone(),
        ui.scope_id().with(("poll", m.uid)),
        egui::UiBuilder::new()
            .layer_id(ui.layer_id())
            .max_rect(rect),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let id = poll.id;
    let action = if card {
        cards::poll_card(&mut child, poll, time_fmt::now())
    } else {
        cards::poll_widget(&mut child, poll, time_fmt::now())
    };
    action.map(|action| LogAction::Poll { poll: id, action })
}

/// The sender name, quote, body (text with clickable links, a picture, a file or a card),
/// caption and time or retry line inside `bubble`.
#[expect(clippy::too_many_lines, reason = "one arm per kind of body")]
fn paint_bubble_text(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    group: &[&Message],
    layout: &RowLayout,
    bubble: Rect,
    response: &egui::Response,
) -> Vec<LogAction> {
    let m = group[0];
    let painter = ui.painter();
    let pad = layout.pad;
    let mut actions = Vec::new();
    let mut y = bubble.min.y + pad.y;
    if !layout.sender_above
        && let Some(sender) = &layout.sender
    {
        crate::emoji_art::paint_galley(
            painter,
            Pos2::new(bubble.min.x + pad.x, y),
            sender,
            theme::palette(ui).text_secondary,
        );
        y += sender.size().y + NAME_GAP;
    }
    if let Some(u) = m.body.urgency()
        && (layout.visual == Visual::Text || layout.caption)
    {
        crate::urgency_ui::paint(ui, Pos2::new(bubble.min.x + pad.x.max(CAPTION_PAD_X), y), u);
        y += crate::urgency_ui::HEIGHT + crate::urgency_ui::GAP;
    }
    if layout.quote
        && let Some(quote) = parts::quote_of(&m.body)
    {
        let rect = Rect::from_min_size(
            Pos2::new(bubble.min.x + pad.x, y),
            vec2(bubble.width() - 2.0 * pad.x, QUOTE_HEIGHT),
        );
        parts::paint_quote(ui, state, quote, rect, m.outgoing);
        y += QUOTE_HEIGHT + QUOTE_GAP;
    }
    let body_pos = Pos2::new(bubble.min.x + pad.x, y);
    match layout.visual {
        Visual::Text => {
            msg_select::text_gestures(ui, m.uid, &layout.body, body_pos, response, &layout.links);
            paint_highlight(ui, &layout.body, body_pos, m.uid);
            painter.galley(body_pos, layout.body.clone(), Color32::PLACEHOLDER);
            crate::emoji_art::paint(painter, &layout.body, body_pos, theme::palette(ui).text);
            y += layout.body.size().y;
            open_links(ui, layout, body_pos, response);
        }
        Visual::Picture { size, .. } => {
            let radius = if layout.caption {
                CornerRadius {
                    nw: RADIUS,
                    ne: RADIUS,
                    sw: 0,
                    se: 0,
                }
            } else {
                CornerRadius::same(PICTURE_RADIUS)
            };
            let rect = Rect::from_min_size(body_pos, size);
            actions.extend(paint_picture(ui, state, m, rect, radius, response));
            y += size.y;
        }
        Visual::Album { size } => {
            parts::paint_album(ui, state, group, Rect::from_min_size(body_pos, size), m.uid);
            y += size.y;
        }
        Visual::Video { size } => {
            let rect = Rect::from_min_size(body_pos, size);
            actions.extend(parts::paint_video(ui, state, m, rect, response));
            y += size.y;
        }
        Visual::File { size } => {
            let card = Rect::from_min_size(body_pos, vec2(size.x, FILE_CARD_HEIGHT));
            actions.extend(crate::voice_text_ui::paint(ui, state, m, card, size.y));
            actions.extend(paint_file_card(
                ui,
                state,
                m,
                card,
                response,
                state
                    .conversation(conv)
                    .is_some_and(|c| c.special == SpecialChat::MyCloud),
            ));
            y += size.y;
        }
        Visual::Card { size } => {
            let rect = Rect::from_min_size(body_pos, size);
            if let Some(id) = layout.live_poll
                && let Some(poll) = state.group_tools().find_poll(id)
            {
                actions.extend(paint_live_poll(ui, m, poll, rect, false));
            } else if let Some(card) = &layout.card {
                parts::paint_card(ui, state, card, rect, response);
                if let MessageBody::Link(l) = &m.body
                    && let Some(pack) = l.sticker_pack
                    && response.hovered()
                {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        actions.push(LogAction::ShowStickerPack(pack));
                    }
                }
            }
            y += size.y;
        }
        Visual::Notice | Visual::Hidden => {}
    }
    let mut meta_x = bubble.min.x + pad.x;
    if layout.caption {
        let pos = Pos2::new(bubble.min.x + CAPTION_PAD_X, y + CAPTION_TOP);
        paint_highlight(ui, &layout.body, pos, m.uid);
        painter.galley(pos, layout.body.clone(), Color32::PLACEHOLDER);
        crate::emoji_art::paint(painter, &layout.body, pos, theme::palette(ui).text);
        open_links(ui, layout, pos, response);
        y = pos.y + layout.body.size().y;
        meta_x = bubble.min.x + CAPTION_PAD_X;
    }
    if layout.framed
        && let Some(meta) = &layout.meta
    {
        let meta_pos = Pos2::new(meta_x, y + TIME_GAP);
        painter.galley(meta_pos, meta.clone(), Color32::PLACEHOLDER);
        paint_ttl_mark(ui, layout, m, meta_pos, meta.size().y);
    }
    actions
}

/// The countdown circle of a disappearing message, in the room its time keeps before it
/// ([`TTL_MARK_PAD`]); hovering it says how long is left.
fn paint_ttl_mark(ui: &Ui, layout: &RowLayout, m: &Message, meta_pos: Pos2, meta_height: f32) {
    let Some((room, ttl)) = layout.ttl_mark else {
        return;
    };
    let size = (room - 3.0).clamp(6.0, TIME_LINE - 6.0);
    let rect = Rect::from_min_size(
        Pos2::new(meta_pos.x + 1.0, meta_pos.y + (meta_height - size) / 2.0),
        Vec2::splat(size),
    );
    crate::vanish_ui::countdown_mark(
        ui,
        ui.scope_id().with(("ttl-mark", m.uid)),
        rect,
        ttl,
        m.ts,
        theme::palette(ui).time_text,
    );
}

/// The click target of a failed message's "Failed" pill at `rect`: a click sends it again.
fn retry_target(ui: &Ui, m: &Message, rect: Rect) -> Option<LogAction> {
    let (DeliveryStatus::Failed { reason }, Some(local_id)) = (&m.status, m.local_id) else {
        return None;
    };
    let retry = ui
        .interact(rect, ui.scope_id().with(("retry", m.uid)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tf("msg.not_sent_tip", &[("reason", reason)]));
    retry.clicked().then_some(LogAction::Retry(local_id))
}

/// The caption of a photo or video body.
fn picture_caption(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Attachment(a) => a.caption(),
        _ => None,
    }
}

/// Where the pointer is over the widget, or was when it clicked: the lift of a finger takes
/// the pointer away in the same frame as the click.
fn pointed_at(response: &egui::Response) -> Option<Pos2> {
    response.hover_pos().or_else(|| {
        response
            .clicked()
            .then(|| response.interact_pointer_pos())
            .flatten()
    })
}

/// Links in a text body: pointer cursor on hover, open on click.
fn open_links(ui: &Ui, layout: &RowLayout, body_pos: Pos2, response: &egui::Response) {
    if !layout.links.is_empty()
        && let Some(pointer) = pointed_at(response)
        && Rect::from_min_size(body_pos, layout.body.size()).contains(pointer)
    {
        let index = layout.body.cursor_from_pos(pointer - body_pos).index.0;
        if let Some((_, url)) = layout.links.iter().find(|(r, _)| r.contains(&index)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if response.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }
}

/// The picture a picture body shows inline.
fn media_url(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Attachment(a) => a.preview_url(),
        MessageBody::Sticker(s) => s.url.as_deref(),
        _ => None,
    }
}

/// An image, GIF or sticker: the picture once loaded, a placeholder until then. A click on a
/// photo opens the image viewer.
fn paint_picture(
    ui: &Ui,
    state: &State,
    m: &Message,
    rect: Rect,
    radius: CornerRadius,
    response: &egui::Response,
) -> Option<LogAction> {
    if let MessageBody::Sticker(s) = &m.body {
        return paint_sticker(ui, state, m, s, rect, response);
    }
    let p = theme::palette(ui);
    let url = media_url(&m.body);
    if let Some(url) = url
        && state.is_expired(url)
    {
        crate::expired_ui::picture(ui, rect, radius, response);
        return None;
    }
    // A GIF plays at once and for good, with no click action (`gif_anim`); the still (the
    // thumbnail) shows until the file is loaded and decoded.
    let animated = match &m.body {
        MessageBody::Attachment(a) if matches!(a.kind, AttachmentKind::Gif { .. }) => {
            a.url.as_deref().filter(|u| {
                // Asks for the file; the animation appears once decoded.
                let _ = media::texture(ui, state, u);
                crate::gif_anim::paint(ui, u, rect, radius, false)
            })
        }
        _ => None,
    };
    if animated.is_some() {
        return None;
    }
    if let Some(texture) = url.and_then(|u| media::texture(ui, state, u)) {
        egui::Image::new(&texture)
            .corner_radius(radius)
            .paint_at(ui, rect);
    } else {
        // Stickers load on the log's background; pictures get a placeholder card.
        let fill = if matches!(m.body, MessageBody::Sticker(_)) {
            Color32::TRANSPARENT
        } else {
            p.surface
        };
        ui.painter().rect_filled(rect, radius, fill);
        let failed = url.is_some_and(|u| media::failed(ui.ctx(), state, u));
        let icon = if failed {
            icons::WARNING_CIRCLE
        } else if matches!(m.body, MessageBody::Sticker(_)) {
            icons::STICKER
        } else {
            icons::IMAGE
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(28.0),
            p.text_secondary,
        );
        // A big picture on its way shows how much has come.
        if let Some(transfer) = url.and_then(|u| state.transfer(u)) {
            crate::transfer_ui::ring(ui, rect.center(), 24.0, Some(transfer), p.primary);
        }
    }
    if let MessageBody::Attachment(a) = &m.body
        && !matches!(a.kind, AttachmentKind::Gif { .. })
        && a.viewer_url().is_some()
        && response.hovered()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            parts::open_viewer(ui, state, a);
        }
    }
    None
}

/// A sticker: 130 px, no bubble. It plays its sprite five rounds when it shows and again when the
/// pointer enters it (`StickerMessage`, compact-app-pc.js @3112000); a click opens its pack.
fn paint_sticker(
    ui: &Ui,
    state: &State,
    m: &Message,
    s: &zalor_model::Sticker,
    rect: Rect,
    response: &egui::Response,
) -> Option<LogAction> {
    // The detail (sprite sheet, frame count) is asked for once; until it is known the picture
    // of the message itself shows.
    let mut info = zalor_model::StickerInfo {
        id: s.id,
        cate_id: s.category,
        url: s.url.clone(),
        ..zalor_model::StickerInfo::default()
    };
    if let Some(detail) = crate::sticker_view::want_detail(ui.ctx(), state, s.category, s.id) {
        info = zalor_model::StickerInfo {
            url: info.url.or(detail.url.clone()),
            ..detail
        };
    }
    let over = pointed_at(response).is_some_and(|p| rect.contains(p));
    let key = egui::Id::unique("zalor-message-sticker").with(m.uid);
    crate::sticker_view::paint(
        ui,
        state,
        rect,
        &info,
        key,
        crate::sticker_view::Play::Auto,
        over,
    );
    if over && s.category != 0 {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            return Some(LogAction::ShowStickerPack(s.category));
        }
    }
    None
}

/// The gradient `(top, bottom)` of a file-type tile, by extension: audio light blue, video
/// purple, documents and archives in their own hue, anything else blue.
fn file_tile_colors(ext: &str) -> (Color32, Color32) {
    let (top, bottom) = match ext {
        "mp3" | "aac" | "m4a" | "wav" | "ogg" => ((0x1a, 0xa7, 0xea), (0x5e, 0xcf, 0xf6)),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => ((0x8d, 0x5f, 0xf2), (0x6a, 0x3d, 0xe0)),
        "pdf" => ((0xf0, 0x5a, 0x5a), (0xd9, 0x2e, 0x2e)),
        "doc" | "docx" => ((0x4a, 0x86, 0xf5), (0x2a, 0x5f, 0xe0)),
        "xls" | "xlsx" | "csv" => ((0x3a, 0xc0, 0x6c), (0x1c, 0x9a, 0x4c)),
        "ppt" | "pptx" => ((0xf5, 0x84, 0x4a), (0xe8, 0x5f, 0x1c)),
        "zip" | "rar" | "7z" | "gz" => ((0x9a, 0x78, 0x6a), (0x75, 0x52, 0x46)),
        _ => ((0x4d, 0x8f, 0xff), (0x1f, 0x6b, 0xf0)),
    };
    let c = |(r, g, b)| Color32::from_rgb(r, g, b);
    (c(top), c(bottom))
}

/// "☁ In cloud" after a file's size on the My Cloud chat, clipped at `max_x`.
fn paint_in_cloud(painter: &egui::Painter, detail: Rect, max_x: f32, color: Color32) {
    let text = t("parts.in_cloud");
    let icon = painter.text(
        Pos2::new(detail.max.x + 8.0, detail.center().y),
        Align2::LEFT_CENTER,
        extras::icons::CLOUD_CHECK,
        FontId::proportional(16.0),
        color,
    );
    if icon.max.x + 4.0 < max_x {
        painter.text(
            Pos2::new(icon.max.x + 4.0, detail.center().y),
            Align2::LEFT_CENTER,
            text,
            theme::regular(13.0),
            color,
        );
    }
}

/// A file or voice-message card: type tile, name, size or duration, and a save button. A click
/// on the card downloads the file and opens it with the system's app (a voice message plays in
/// the default player).
#[expect(
    clippy::too_many_lines,
    reason = "one card: tile, name, detail and two click targets"
)]
fn paint_file_card(
    ui: &Ui,
    state: &State,
    m: &Message,
    rect: Rect,
    response: &egui::Response,
    cloud: bool,
) -> Vec<LogAction> {
    let mut actions = Vec::new();
    let MessageBody::Attachment(a) = &m.body else {
        return actions;
    };
    let p = theme::palette(ui);
    let painter = ui.painter();
    let voice = a.kind == AttachmentKind::Voice;
    let ext = a
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| e.len() <= 4 && !a.folder)
        .unwrap_or_default();
    // A 38×48 file-type tile, as tall as the card.
    let tile = Rect::from_min_size(rect.min, vec2(38.0, rect.height()));
    if let Some(url) = &a.url
        && state.is_expired(url)
        && state.downloaded_path(url).is_none()
    {
        crate::expired_ui::file_card(ui, a, rect, tile, response);
        return actions;
    }
    let voice_look = a
        .url
        .as_deref()
        .filter(|_| voice)
        .map_or(crate::voice::Look::Idle, |u| crate::voice::look(ui, u));
    let downloading = voice_look == crate::voice::Look::Loading
        || a.url.as_deref().is_some_and(|u| state.is_downloading(u));
    // The original client's picture of the file type stands for tile and label; not under the
    // progress ring, which is white.
    let pictured =
        !voice && !downloading && crate::zalo_icons::paint_file(painter, tile, &ext, a.folder);
    if voice {
        painter.circle_filled(tile.center(), tile.width() / 2.0, p.primary);
    } else if !pictured {
        extras::paint_file_tile(painter, tile, file_tile_colors(&ext));
    }
    let progress = a.url.as_deref().and_then(|u| state.transfer(u));
    if downloading {
        crate::transfer_ui::ring(ui, tile.center(), 11.0, progress, Color32::WHITE);
    } else if !pictured {
        let (label, font) = if voice {
            let icon = if voice_look == crate::voice::Look::Playing {
                extras::icons::PAUSE
            } else {
                icons::PLAY
            };
            (icon.to_owned(), FontId::proportional(18.0))
        } else if a.folder {
            (icons::FOLDER.to_owned(), FontId::proportional(20.0))
        } else if ext.is_empty() {
            (icons::FILE.to_owned(), FontId::proportional(18.0))
        } else {
            (
                ext.to_uppercase(),
                theme::regular(if ext.len() > 3 { 11.0 } else { 13.0 }),
            )
        };
        painter.text(
            tile.center(),
            Align2::CENTER_CENTER,
            label,
            font,
            Color32::WHITE,
        );
    }
    let text_left = tile.max.x + 8.0;
    let text_width = (rect.max.x - 32.0 - text_left).max(20.0);
    if voice {
        actions.extend(crate::voice::paint(
            ui,
            rect,
            tile,
            rect.max.x - 32.0,
            m.uid,
            // Kept for the desktop's media controls, which a hidden chat stays out of.
            if state.active().is_some_and(|c| state.is_hidden(c)) {
                ""
            } else {
                state.display_name(&m.sender)
            },
            a,
        ));
    } else {
        let mut name = crate::emoji_art::single_line(a.title(), theme::semibold(14.0), p.text);
        name.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        let name = painter.layout_job(name);
        crate::emoji_art::paint_galley(
            painter,
            Pos2::new(text_left, rect.min.y + 2.0),
            &name,
            p.text,
        );
        // "Downloading 45% · 1.20 MB / 2.66 MB" while it comes, "Cancelled" after a cancel.
        let line = a
            .url
            .as_deref()
            .and_then(|u| crate::transfer_ui::status_line(state, u))
            .unwrap_or_else(|| {
                let detail = parts::file_detail(a);
                // PC `STR_FILE_DOWNLOAD_SUCCESS_STATUS`, for what was saved or opened.
                match &a.url {
                    Some(u) if state.downloaded_path(u).is_some() => {
                        format!("{detail} · {}", t("parts.on_device"))
                    }
                    Some(_) if !cloud && !a.folder => {
                        match parts::expiry_note(m.ts, a.size, crate::time_fmt::now()) {
                            // A narrow card keeps the date and drops the size.
                            Some(note) => {
                                let both = format!("{detail} · {note}");
                                let font = theme::regular(13.0);
                                let wide = painter
                                    .layout_no_wrap(both.clone(), font, p.text_secondary)
                                    .size()
                                    .x;
                                if wide > text_width { note } else { both }
                            }
                            None => detail,
                        }
                    }
                    _ => detail,
                }
            });
        let job = |size: f32| {
            egui::text::LayoutJob::simple_singleline(
                line.clone(),
                theme::regular(size),
                p.text_secondary,
            )
        };
        // A line a little too long for a narrow card is set smaller before it is cut.
        let fits = painter.layout_job(job(13.0)).size().x <= text_width;
        let mut job = job(if fits { 13.0 } else { 11.0 });
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        let line = painter.layout_job(job);
        let detail =
            Align2::LEFT_BOTTOM.anchor_size(Pos2::new(text_left, rect.max.y - 4.0), line.size());
        painter.galley(detail.min, line, p.text_secondary);
        if cloud {
            paint_in_cloud(painter, detail, text_left + text_width, p.text_secondary);
        } else if a
            .url
            .as_deref()
            .is_some_and(|u| state.downloaded_path(u).is_none())
            && response.hovered()
            && ui.rect_contains_pointer(detail)
        {
            let days = zalor_model::retention::keep_days(a.size).to_string();
            response
                .clone()
                .on_hover_text(tf("parts.expiry_tip", &[("days", &days)]));
        }
    }
    let Some(url) = &a.url else {
        return actions;
    };
    // A 24 px framed button at the card's bottom-right corner.
    let button = Rect::from_min_max(rect.max - Vec2::splat(24.0), rect.max);
    // While the file downloads the button cancels it, as on the PC.
    let running = !voice && state.is_downloading(url);
    let save = ui
        .interact(button, ui.scope_id().with(("save", m.uid)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if running {
            t("transfer.cancel")
        } else {
            t("common.save_downloads")
        });
    painter.rect(
        button,
        CornerRadius::same(6),
        if save.hovered() {
            p.row_hover
        } else {
            p.surface
        },
        Stroke::new(1.0, p.divider),
        egui::StrokeKind::Inside,
    );
    painter.text(
        button.center(),
        Align2::CENTER_CENTER,
        if running {
            icons::X
        } else {
            icons::DOWNLOAD_SIMPLE
        },
        FontId::proportional(if running { 18.0 } else { 24.0 }),
        if save.hovered() { p.primary } else { p.text },
    );
    if save.clicked() && running {
        actions.push(LogAction::CancelDownload { url: url.clone() });
    } else if save.clicked() {
        actions.push(LogAction::SaveFile {
            url: url.clone(),
            name: a.name.clone(),
        });
    } else if !voice
        && response.hovered()
        && ui.rect_contains_pointer(rect)
        && !ui.rect_contains_pointer(button)
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            actions.push(LogAction::OpenFile {
                url: url.clone(),
                name: a.name.clone(),
            });
        }
    }
    actions
}

/// Where the react button sits: straddling the bubble's bottom edge, near its right side.
fn react_rect(bubble: Rect) -> Rect {
    Rect::from_center_size(
        Pos2::new(bubble.max.x - REACT_INSET - REACT_SIZE / 2.0, bubble.max.y),
        Vec2::splat(REACT_SIZE),
    )
}

/// The hover menu's buttons, left to right: beside the bubble (right of others' bubbles, left of
/// own ones), their bottom [`MENU_OFFSET`] above the bubble's.
fn menu_rects(bubble: Rect, outgoing: bool, count: usize) -> Vec<Rect> {
    #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
    let width = count as f32 * MENU_BUTTON + (count.saturating_sub(1)) as f32 * MENU_SPACING;
    let left = if outgoing {
        bubble.min.x - MENU_OFFSET - width
    } else {
        bubble.max.x + MENU_OFFSET
    };
    let top = (bubble.max.y - MENU_OFFSET - MENU_BUTTON).max(bubble.min.y);
    (0..count)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
            let x = left + i as f32 * (MENU_BUTTON + MENU_SPACING);
            Rect::from_min_size(Pos2::new(x, top), Vec2::splat(MENU_BUTTON))
        })
        .collect()
}

/// One round button of the hover menu.
fn menu_button(ui: &Ui, id: egui::Id, rect: Rect, icon: &str, hint: &str) -> egui::Response {
    let p = theme::palette(ui);
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    let painter = ui.painter();
    let r = rect.width() / 2.0;
    painter.circle_filled(rect.center(), r + 1.0, p.bubble_halo);
    painter.circle_filled(rect.center() + vec2(0.0, 1.0), r, p.bubble_shadow);
    painter.circle_filled(rect.center(), r, p.reaction_bg);
    painter.circle_filled(rect.center(), r, p.floating_menu);
    let color = if response.hovered() {
        p.primary
    } else {
        p.text_secondary
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.0),
        color,
    );
    response
}

/// Under the bubble: the reaction chip left of the react button's place on the bottom edge, the
/// send time row of media, and the delivery-status pill.
fn paint_below(
    ui: &Ui,
    state: &State,
    m: &Message,
    spec: RowSpec,
    layout: &RowLayout,
    bubble: Rect,
) -> Vec<LogAction> {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let mut actions = Vec::new();
    if layout.reactions.is_some()
        && let Some(chip) = reactions::paint_chip(
            ui,
            state,
            ui.scope_id().with(("reactions", m.uid)),
            &m.reactions,
            react_rect(bubble).min.x - 4.0,
            bubble.max.y,
            CHIP_HEIGHT,
        )
        && chip.clicked()
    {
        actions.push(LogAction::ShowReactions(m.uid));
    }
    let media_meta = layout.meta.as_ref().filter(|_| !layout.framed);
    if let Some(label) = layout.receipt {
        // The right edge of the bubble: the pill (6 px left and 8 px right of the label), or
        // for a read message the readers' avatars alone.
        let row = Rect::from_min_size(
            Pos2::new(bubble.min.x, bubble.max.y + STATUS_GAP),
            vec2(bubble.width(), STATUS_HEIGHT),
        );
        let hit = if let Some(status) = &layout.status {
            let size = vec2(status.size().x + 14.0, STATUS_HEIGHT);
            let pill = Rect::from_min_size(Pos2::new(row.max.x - size.x, row.min.y), size);
            let fill = if label == ReceiptLabel::Failed {
                p.error
            } else {
                p.day_pill
            };
            painter.rect_filled(pill, CornerRadius::from(STATUS_HEIGHT / 2.0), fill);
            painter.galley(
                Pos2::new(pill.min.x + 6.0, pill.center().y - status.size().y / 2.0),
                status.clone(),
                Color32::PLACEHOLDER,
            );
            pill
        } else {
            crate::presence::paint_seen_avatars(ui, state, m, row)
        };
        if label == ReceiptLabel::Failed {
            actions.extend(retry_target(ui, m, hit));
        } else if hit.width() > 0.0 {
            let click = ui
                .interact(
                    hit,
                    ui.scope_id().with(("seen-pill", m.uid)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if click.clicked() {
                actions.push(LogAction::ShowSeen(m.uid));
            }
        }
        if let Some(meta) = media_meta {
            let pos = Pos2::new(bubble.min.x, row.center().y - meta.size().y / 2.0);
            painter.galley(pos, meta.clone(), Color32::PLACEHOLDER);
            paint_ttl_mark(ui, layout, m, pos, meta.size().y);
        }
        return actions;
    }
    if let Some(meta) = media_meta {
        let mut top = bubble.max.y;
        if m.outgoing || spec.time || !m.reactions.is_empty() {
            top += REACT_SPACE;
        }
        let x = if m.outgoing {
            bubble.max.x - meta.size().x
        } else {
            bubble.min.x
        };
        let pos = Pos2::new(x, top + (MEDIA_TIME - meta.size().y) / 2.0);
        painter.galley(pos, meta.clone(), Color32::PLACEHOLDER);
        paint_ttl_mark(ui, layout, m, pos, meta.size().y);
    }
    actions
}

/// The newest message from someone else: its react button always shows.
fn last_incoming(state: &State, conv: &ConvId) -> Option<u64> {
    state
        .messages(conv)?
        .iter()
        .rev()
        .find(|m| !m.outgoing && !m.body.is_notice())
        .map(|m| m.uid)
}

/// A react button still to be painted. It hangs below its bubble, into the next row, so it is
/// painted after all the rows: on top of that row and taking its clicks.
struct ReactButton {
    uid: u64,
    rect: Rect,
    current: Option<String>,
    has_mine: bool,
}

fn paint_react_buttons(ui: &Ui, buttons: &[ReactButton], actions: &mut Vec<LogAction>) {
    for b in buttons {
        if let Some(pick) =
            reactions::react_button(ui, b.uid, b.rect, b.current.as_deref(), b.has_mine)
        {
            actions.push(LogAction::React {
                uid: b.uid,
                emoji: pick.icon().map(str::to_owned),
            });
        }
    }
}

/// The react button on the bubble's bottom edge (shown on hover, and always on the newest
/// message from someone else; a click reacts, hovering opens the palette), the round reply and
/// "more" buttons beside a hovered bubble, and the context menu.
fn hover_actions(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    bubble: Rect,
    response: &egui::Response,
    react_buttons: &mut Vec<ReactButton>,
) -> Vec<LogAction> {
    let mut actions = Vec::new();
    // Reacting, replying and pinning need the server id: pending and failed sends have none.
    let reactable = m.server_id.is_some();
    let me = state.account().map(|a| a.user_id.clone());
    let current = me.as_ref().and_then(|me| m.reactions.last_of(me));
    let has_mine = current.is_some();
    let like = react_rect(bubble);
    let buttons = menu_rects(bubble, m.outgoing, 2);
    let more_id = ui.scope_id().with(("more", m.uid));
    let more_open = egui::Popup::is_id_open(ui.ctx(), more_id.with("popup"));
    let mut area = bubble.union(like);
    for b in &buttons {
        area = area.union(*b);
    }
    // A finger resting or scrolling is not a hover: it has the long-press menu instead of the
    // buttons beside the bubble, and a tap instead of the hover for the react button.
    let touch = msg_select::touch_input(ui.ctx());
    let hovered = !touch && ui.rect_contains_pointer(area);
    if reactable
        && crate::chat_prefs::react_button(ui.ctx())
        && (hovered
            || touch && tapped(ui.ctx()) == Some(m.uid)
            || response.context_menu_opened()
            || reactions::palette_open(ui, m.uid)
            || !m.reactions.is_empty()
            || last_incoming(state, conv) == Some(m.uid))
    {
        react_buttons.push(ReactButton {
            uid: m.uid,
            rect: like,
            current: current.map(str::to_owned),
            has_mine,
        });
    }
    if (hovered || more_open) && !reactions::palette_open(ui, m.uid) {
        if reactable
            && menu_button(
                ui,
                ui.scope_id().with(("reply", m.uid)),
                buttons[0],
                icons::ARROW_BEND_UP_LEFT,
                t("common.reply"),
            )
            .clicked()
        {
            actions.push(LogAction::Reply(m.uid));
        }
        let more = menu_button(ui, more_id, buttons[1], icons::DOTS_THREE, t("common.more"));
        egui::Popup::menu(&more)
            .align(egui::RectAlign::TOP_START)
            .show(|ui| menu_items(ui, state, conv, m, has_mine, false, &mut actions));
    }
    response.context_menu(|ui| menu_items(ui, state, conv, m, has_mine, true, &mut actions));
    actions
}

/// The menu's Star / Unstar item (`STR_TOOLTIP_STAR_MSG`, `STR_TOOLTIP_UNSTAR_MSG`), right after
/// Pin like the original; `couldStarMessage` decides whether Star is offered.
fn star_item(ui: &mut Ui, state: &State, conv: &ConvId, m: &Message, actions: &mut Vec<LogAction>) {
    let starred = m
        .server_id
        .as_ref()
        .is_some_and(|id| state.is_starred(conv, id));
    if !(starred || zalor_model::starred::starrable(m)) {
        return;
    }
    let label = if starred {
        t("msg.unstar")
    } else {
        t("msg.star")
    };
    if ui.button(format!("{} {label}", icons::STAR)).clicked() {
        actions.push(LogAction::SetStarred {
            uid: m.uid,
            star: !starred,
        });
        ui.close();
    }
}

/// The bubble's menu: the reaction palette, Pin/Unpin, Reply, Copy text, and Save / Open / Copy link
/// for attachments.
#[allow(clippy::too_many_lines)]
fn menu_items(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    has_mine: bool,
    right_click: bool,
    actions: &mut Vec<LogAction>,
) {
    let reactable = m.server_id.is_some();
    // What was under the pointer at the right-click: a link, or the selected text.
    let found = if right_click {
        msg_select::menu_ctx(ui.ctx(), m.uid)
    } else {
        msg_select::MenuCtx::default()
    };
    let pinned = m
        .server_id
        .as_ref()
        .is_some_and(|id| state.is_pinned(conv, id));
    if reactable {
        if let Some(pick) = reactions::palette(ui, has_mine) {
            actions.push(LogAction::React {
                uid: m.uid,
                emoji: pick.icon().map(str::to_owned),
            });
            ui.close();
        }
        ui.separator();
        let label = if pinned {
            format!("{} {}", icons::PUSH_PIN, t("msg.unpin"))
        } else {
            format!("{} {}", icons::PUSH_PIN, t("msg.pin"))
        };
        // A group may reserve pinning to its owner and admins (`setTopicOnly`).
        if ui
            .add_enabled(
                state.may(conv, zalor_model::group_admin::Action::PinMessage),
                egui::Button::new(label),
            )
            .on_disabled_hover_text(t("gadmin.err_permission"))
            .clicked()
        {
            actions.push(LogAction::SetPinned {
                uid: m.uid,
                pin: !pinned,
            });
            ui.close();
        }
        star_item(ui, state, conv, m, actions);
    }
    // With part of the text selected, "Quote" takes the place of "Reply".
    let part = found.selected.as_deref().filter(|selected| {
        crate::msg_menu::partial_quote_of(state, conv, m, selected, found.selected_at).is_some()
    });
    if let Some(selected) = part.filter(|_| reactable) {
        if ui.button(t("msg.quote_selected")).clicked() {
            actions.push(LogAction::ReplyToSelection {
                uid: m.uid,
                selected: selected.to_owned(),
                at: found.selected_at,
            });
            ui.close();
        }
    } else if reactable && ui.button(t("common.reply")).clicked() {
        actions.push(LogAction::Reply(m.uid));
        ui.close();
    }
    // Block sharing: forwarding shows disabled; nothing that copies or saves is offered.
    let blocked = state.sharing_blocked(conv);
    if reactable
        && zalor_model::forwardable(&m.body)
        && ui
            .add_enabled(
                !blocked,
                egui::Button::new(format!(
                    "{} {}",
                    extras::icons::ARROW_BEND_UP_RIGHT,
                    t("chat.forward")
                )),
            )
            .on_disabled_hover_text(t("sharing.on"))
            .clicked()
    {
        actions.push(LogAction::Forward(m.uid));
        ui.close();
    }
    if reactable
        && !blocked
        && zalor_model::forwardable(&m.body)
        && zalor_model::my_docs::cloud_conv(state).is_some_and(|c| c != *conv)
        && ui.button(t("msg.save_to_my_docs")).clicked()
    {
        actions.push(LogAction::SaveToMyDocs(m.uid));
        ui.close();
    }
    if let Some(url) = &found.link {
        if ui.button(t("msg.open_link")).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            ui.close();
        }
        if !blocked && ui.button(t("common.copy_link")).clicked() {
            ui.ctx().copy_text(url.clone());
            ui.close();
        }
    }
    if let Some(text) = &found.selected
        && !blocked
        && ui.button(t("msg.copy_selected")).clicked()
    {
        ui.ctx().copy_text(text.clone());
        ui.close();
    }
    if let MessageBody::Attachment(a) = &m.body
        && !blocked
        && let Some(caption) = a.caption()
        && ui.button(t("msg.copy_caption")).clicked()
    {
        ui.ctx().copy_text(caption.to_owned());
        ui.close();
    }
    if let Some(text) = m.body.text()
        && ui
            .add_enabled(!blocked, egui::Button::new(t("parts.copy_text")))
            .on_disabled_hover_text(t("sharing.on"))
            .clicked()
    {
        ui.ctx().copy_text(text.to_owned());
        ui.close();
    }
    // With a finger: dragging selects in this bubble until the bar's Done.
    if right_click
        && !blocked
        && m.body.text().is_some()
        && msg_select::touch_input(ui.ctx())
        && ui.button(t("msg.select_text")).clicked()
    {
        msg_select::begin_text(ui.ctx(), conv.as_str(), m.uid);
        ui.close();
    }
    if reactable
        && !blocked
        && state.e2ee(conv).is_none()
        && m.body
            .text()
            .is_some_and(|text| zalor_model::translate::detect(text).is_some())
        && ui.button(t("translate.menu")).clicked()
    {
        actions.push(LogAction::Translate(m.uid));
        ui.close();
    }
    sticker_items(ui, m, actions);
    if !matches!(m.body, MessageBody::Notice(_)) && ui.button(t("msg.select")).clicked() {
        msg_select::begin(ui.ctx(), conv.as_str(), m.uid);
        ui.close();
    }
    attachment_items(ui, m, blocked, actions);
    crate::msg_menu::items(ui, state, conv, m, found.selected.as_deref(), actions);
    if reactable {
        ui.separator();
        // `RecallMessage` (danger) comes before "Delete for me" in the original's menu order
        // (`menu.context.message.recallMessage`, 19357185) and shows while `canRecall` holds.
        if state.can_recall(conv, m.uid, time_fmt::now().millis())
            && ui.button(t("recall.menu")).clicked()
        {
            actions.push(LogAction::Recall(vec![m.uid]));
            ui.close();
        }
        if !m.outgoing
            && state
                .conversation(conv)
                .is_some_and(zalor_model::Conversation::is_group)
            && state.composer().members(conv).is_none()
        {
            actions.push(LogAction::LoadMembers);
        }
        if state.can_delete_for_all(conv, m.uid, time_fmt::now().millis())
            && ui.button(t("recall.delete_all")).clicked()
        {
            actions.push(LogAction::DeleteForAll(m.uid));
            ui.close();
        }
        if ui
            .button(format!(
                "{} {}",
                extras::icons::TRASH,
                t("chat.delete_for_me")
            ))
            .clicked()
        {
            actions.push(LogAction::DeleteForMe(m.uid));
            ui.close();
        }
    }
}

/// A sticker's menu item: "View sticker set".
fn sticker_items(ui: &mut Ui, m: &Message, actions: &mut Vec<LogAction>) {
    if let MessageBody::Sticker(s) = &m.body
        && s.category != 0
        && ui.button(t("sticker.view_pack")).clicked()
    {
        actions.push(LogAction::ShowStickerPack(s.category));
        ui.close();
    }
}

/// An attachment's menu items: Play / Open, Save, Open in the browser and Copy link. With
/// block sharing a photo or video only plays, and no link is copied.
fn attachment_items(ui: &mut Ui, m: &Message, blocked: bool, actions: &mut Vec<LogAction>) {
    let MessageBody::Attachment(a) = &m.body else {
        return;
    };
    let Some(url) = a.viewer_url() else {
        return;
    };
    let name = if a.name.is_empty() || a.kind.picture_size().is_some() {
        url.split(['?', '#'])
            .next()
            .and_then(|p| p.rsplit('/').next())
            .filter(|n| n.contains('.'))
            .unwrap_or("download")
            .to_owned()
    } else {
        a.name.clone()
    };
    let kept = blocked && zalor_model::sharing::protected(a.kind);
    if matches!(a.kind, AttachmentKind::Video { .. }) {
        video_menu(ui, url, &name, !kept, actions);
    }
    if kept {
        return;
    }
    if ui.button(t("common.save_downloads")).clicked() {
        actions.push(LogAction::SaveFile {
            url: url.to_owned(),
            name: name.clone(),
        });
        ui.close();
    }
    #[cfg(not(target_arch = "wasm32"))]
    file_items(ui, url, &name, a.kind, actions);
    if ui.button(t("common.open_browser")).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        ui.close();
    }
    if !blocked && ui.button(t("common.copy_link")).clicked() {
        ui.ctx().copy_text(url.to_owned());
        ui.close();
    }
}

/// Save as..., Copy image, Show in folder and Open with... (they work on the downloaded copy).
#[cfg(not(target_arch = "wasm32"))]
fn file_items(
    ui: &mut Ui,
    url: &str,
    name: &str,
    kind: AttachmentKind,
    actions: &mut Vec<LogAction>,
) {
    use crate::files::FileAction;
    let copyable = matches!(
        kind,
        AttachmentKind::Image { .. } | AttachmentKind::Gif { .. }
    );
    let mut items = vec![(FileAction::SaveAs, "files.save_as")];
    if copyable {
        items.push((FileAction::CopyImage, "files.copy_image"));
        items.push((FileAction::ScanQr, "qr.scan"));
    }
    // A phone has no folder to show; its menu has "Share" (`msg_menu`).
    if crate::platform::get().is_none() {
        items.push((FileAction::ShowInFolder, "files.show_in_folder"));
    }
    items.push((FileAction::OpenWith, "files.open_with"));
    for (action, key) in items {
        if ui.button(t(key)).clicked() {
            actions.push(LogAction::FileAction {
                url: url.to_owned(),
                name: name.to_owned(),
                action,
            });
            ui.close();
        }
    }
}

/// A video's "Play" and "Open in system player" menu items.
fn video_menu(ui: &mut Ui, url: &str, name: &str, external: bool, actions: &mut Vec<LogAction>) {
    if ui.button(t("video.play")).clicked() {
        actions.push(LogAction::PlayVideo {
            url: url.to_owned(),
            name: name.to_owned(),
        });
        ui.close();
    }
    if external && ui.button(t("video.open_system")).clicked() {
        actions.push(LogAction::OpenFile {
            url: url.to_owned(),
            name: name.to_owned(),
        });
        ui.close();
    }
}

/// The sticky day pill: the day whose separator has scrolled off the top, drawn over the rows.
fn paint_sticky_day(
    ui: &Ui,
    rows: &Rows,
    origin: Pos2,
    width: f32,
    scroll_top: f32,
) -> Option<NaiveDate> {
    if rows.day_starts.is_empty() {
        return None;
    }
    let pills: Vec<DayPill> = rows
        .day_starts
        .iter()
        .map(|(row, date)| DayPill {
            top: rows.geometry.top(*row) + SEPARATOR_MARGIN,
            date: *date,
        })
        .collect();
    let (date, y) = extras::sticky_day(&pills, scroll_top, PILL_HEIGHT)?;
    let p = theme::palette(ui);
    let label = match time_fmt::local_date(time_fmt::now()) {
        Some(today) => time_fmt::day_label(date, today),
        None => date.format("%d/%m/%Y").to_string(),
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label, theme::regular(PILL_TEXT), p.day_pill_text);
    paint_pill(
        ui,
        &galley,
        Pos2::new(origin.x + width / 2.0, origin.y + y + PILL_HEIGHT / 2.0),
        PILL_HEIGHT,
        PILL_MIN_WIDTH,
        p.day_pill,
    );
    Some(date)
}

/// Paints the open search's matches behind the text of `galley` drawn at `pos`.
fn paint_highlight(ui: &Ui, galley: &Galley, pos: Pos2, uid: u64) {
    let Some(Some(highlight)) = ui.data(|d| d.get_temp::<Option<Arc<Highlight>>>(highlight_id()))
    else {
        return;
    };
    if highlight.query.trim().is_empty() {
        return;
    }
    let color = extras::highlight_colors(ui, highlight.current == Some(uid));
    for rect in extras::highlight_rects(galley, &highlight.query) {
        ui.painter().rect_filled(
            rect.translate(pos.to_vec2()).expand2(vec2(1.0, 0.0)),
            3.0,
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Reactions, Timestamp, UserId};

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(36_490), "36.49 KB");
        assert_eq!(human_size(3_190_000), "3.19 MB");
        assert_eq!(human_size(30_000_000), "30.00 MB");
        assert_eq!(human_size(2_500_000_000), "2.50 GB");
    }

    fn msg(uid: u64, sender: &str, minutes: i64, outgoing: bool) -> Message {
        // Noon local time on a fixed day, so the minutes never cross midnight.
        let base = chrono::NaiveDate::from_ymd_opt(2026, 12, 1)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .earliest()
            .unwrap()
            .timestamp_millis();
        Message {
            uid,
            local_id: None,
            server_id: Some(zalor_model::MsgId::new(format!("m{uid}"))),
            sender: UserId::new(sender),
            outgoing,
            ts: Timestamp(base + minutes * 60_000),
            body: MessageBody::Text(format!("message {uid}")),
            status: DeliveryStatus::Sent,
            reactions: Reactions::default(),
            rev: 0,
        }
    }

    fn specs(messages: &[Message], group: bool) -> Vec<RowSpec> {
        let refs: Vec<&Message> = messages.iter().collect();
        row_specs(&refs, group)
    }

    #[test]
    fn clusters_show_the_time_once_at_their_end() {
        let messages = [
            msg(1, "lan", 0, false),
            msg(2, "lan", 1, false),
            msg(3, "lan", 3, false),
            // Another sender: new block.
            msg(4, "an", 4, false),
            // The same sender ten minutes later: still the same block (the break is 30 min).
            msg(5, "an", 14, false),
            msg(6, "me", 15, true),
            msg(7, "me", 16, true),
        ];
        let s = specs(&messages, true);
        let time: Vec<bool> = s.iter().map(|s| s.time).collect();
        assert_eq!(time, [false, false, true, false, true, false, true]);
        let new_run: Vec<bool> = s.iter().map(|s| s.new_run).collect();
        assert_eq!(new_run, [true, false, false, true, false, true, false]);
        // Names (groups) and avatars only on the first incoming row of a block.
        let sender: Vec<bool> = s.iter().map(|s| s.sender).collect();
        assert_eq!(sender, [true, false, false, true, false, false, false]);
        let avatar: Vec<bool> = s.iter().map(|s| s.avatar).collect();
        assert_eq!(avatar, sender);
        // No names in 1-1 chats, but avatars all the same.
        let direct = specs(&messages, false);
        assert!(direct.iter().all(|s| !s.sender));
        assert!(direct[0].avatar);
        // The first row gets a day separator, nothing else does.
        assert!(matches!(s[0].separator, Some(Separator::Day(_))));
        assert!(s[1..].iter().all(|s| s.separator.is_none()));
    }

    /// The space under a row: 4 px before the same sender, 8 px before another, 16 px around a
    /// system line, none before a separator or after the newest row.
    #[test]
    fn rows_are_spaced_by_their_neighbours() {
        let mut messages = vec![
            msg(1, "lan", 0, false),
            msg(2, "lan", 1, false),
            msg(3, "an", 2, false),
            msg(4, "an", 3, false),
            msg(5, "me", 4, true),
            msg(6, "me", 40, true),
        ];
        messages[3].body = MessageBody::Notice("An renamed the group".into());
        let gaps: Vec<u8> = specs(&messages, true).iter().map(|s| s.gap).collect();
        assert_eq!(
            gaps,
            [
                GAP_SAME_SENDER,
                GAP_OTHER_SENDER,
                GAP_BLOCK,
                GAP_BLOCK,
                0,
                0
            ]
        );
    }

    #[test]
    fn long_pauses_get_a_time_separator() {
        let messages = [
            msg(1, "lan", 0, false),
            msg(2, "lan", 29, false),
            msg(3, "lan", 61, false),
        ];
        let s = specs(&messages, false);
        assert!(
            s[1].separator.is_none() && !s[1].new_run,
            "29 min: same block"
        );
        assert!(matches!(s[2].separator, Some(Separator::Time(_))));
        assert!(s[2].new_run && s[2].avatar);
        assert!(s[1].time && !s[0].time);
    }

    fn status_rows(messages: &[Message]) -> Vec<bool> {
        specs(messages, false).iter().map(|s| s.status).collect()
    }

    #[test]
    fn status_only_when_nothing_follows_the_own_message() {
        // `shouldShowMessageStatus`: sent, received and seen show on the last item of the list
        // only, so an incoming message after the own one hides it.
        let mut messages = vec![
            msg(1, "me", 0, true),
            msg(2, "me", 1, true),
            msg(3, "lan", 2, false),
        ];
        assert_eq!(status_rows(&messages), [false, false, false]);
        messages.pop();
        assert_eq!(status_rows(&messages), [false, true]);
        // A system line after it hides it too.
        let mut notice = msg(3, "lan", 2, false);
        notice.body = MessageBody::Notice("Lan joined".into());
        messages.push(notice);
        assert_eq!(status_rows(&messages), [false, false, false]);
        // The status is in the height key, so the pill moving re-measures both rows.
        let a = specs(&messages[..1], false)[0].key(&messages[0], 500.0, 0);
        let b = RowSpec {
            status: false,
            ..specs(&messages[..1], false)[0]
        }
        .key(&messages[0], 500.0, 0);
        assert_ne!(a, b);
    }

    #[test]
    fn sending_status_ends_each_run_and_failed_shows_everywhere() {
        let sending = |uid, outgoing| {
            let mut m = msg(uid, "me", i64::try_from(uid).unwrap(), outgoing);
            m.status = DeliveryStatus::Pending;
            m
        };
        // Two sending messages then an incoming one: "Sending" on the second only (the first's
        // next is an own message in the same state), and on any sending one before a reply.
        let mut messages = vec![sending(1, true), sending(2, true), msg(3, "lan", 2, false)];
        assert_eq!(status_rows(&messages), [false, true, false]);
        // A sent message before a sending one shows nothing (the next is mine, and it is sent).
        messages = vec![msg(1, "me", 0, true), sending(2, true)];
        assert_eq!(status_rows(&messages), [false, true]);
        // Sending, then the same-status own message, then a different one.
        messages = vec![sending(1, true), msg(2, "me", 1, true)];
        assert_eq!(status_rows(&messages), [true, true]);
        // Failed messages show their status wherever they are.
        let mut failed = msg(1, "me", 0, true);
        failed.status = DeliveryStatus::Failed {
            reason: "offline".into(),
        };
        messages = vec![failed, msg(2, "lan", 1, false), msg(3, "me", 2, true)];
        assert_eq!(status_rows(&messages), [true, false, true]);
    }

    #[test]
    fn no_status_for_incoming_recalled_or_call_messages() {
        let last = |m: Message| shows_status(&m, None);
        assert!(last(msg(1, "me", 0, true)));
        assert!(!last(msg(1, "lan", 0, false)));
        let mut recalled = msg(1, "me", 0, true);
        recalled.body = MessageBody::Recalled;
        assert!(!last(recalled));
        // Even a failed one that was recalled.
        let mut recalled = msg(1, "me", 0, true);
        recalled.body = MessageBody::Recalled;
        recalled.status = DeliveryStatus::Failed { reason: "x".into() };
        assert!(!last(recalled));
    }

    #[test]
    fn pictures_fit_their_box_and_keep_their_ratio() {
        assert_eq!(fit_picture(1600, 1200, 320.0), vec2(320.0, 240.0));
        assert_eq!(fit_picture(600, 1200, 320.0), vec2(160.0, 320.0));
        assert_eq!(
            fit_picture(100, 50, 320.0),
            vec2(100.0, 50.0),
            "not enlarged"
        );
        assert_eq!(
            fit_picture(4000, 10, 320.0),
            vec2(320.0, 48.0),
            "a minimum height"
        );
        assert_eq!(fit_picture(0, 0, 320.0), vec2(320.0, 240.0));
    }

    /// One message of every body type, for the render tests.
    #[expect(clippy::too_many_lines, reason = "one literal per body type")]
    fn every_body() -> Vec<Message> {
        use zalor_model::{
            Album, Attachment, CallOutcome, CallRecord, ContactCard, LinkPreview, Location,
            Mention, MentionKind, Poll, ReplyQuote, RichText, Sticker, StyleKind, TextStyle,
        };
        let photo = |i: u32| {
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Image {
                    width: 800,
                    height: 600,
                },
                url: Some(format!("https://cdn.test/{i}.jpg")),
                album: Some(Album {
                    id: "al".into(),
                    index: i,
                    total: 3,
                }),
                ..Attachment::default()
            })
        };
        let bodies = vec![
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Image {
                    width: 800,
                    height: 600,
                },
                name: "a.jpg".into(),
                url: Some("https://cdn.test/a.jpg".into()),
                ..Attachment::default()
            }),
            MessageBody::Sticker(Sticker {
                id: 1,
                category: 2,
                url: None,
            }),
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::File,
                name: "báo cáo.pdf".into(),
                size: 3 * 1024 * 1024,
                url: Some("https://cdn.test/b.pdf".into()),
                ..Attachment::default()
            }),
            photo(0),
            photo(1),
            photo(2),
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Video {
                    width: 1080,
                    height: 1920,
                },
                name: "v.mp4".into(),
                url: Some("https://cdn.test/v".into()),
                thumb_url: Some("https://cdn.test/v.jpg".into()),
                duration_ms: 65_000,
                ..Attachment::default()
            }),
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Gif {
                    width: 400,
                    height: 300,
                },
                url: Some("https://cdn.test/g.gif".into()),
                ..Attachment::default()
            }),
            MessageBody::Attachment(Attachment {
                kind: AttachmentKind::Voice,
                name: "voice.m4a".into(),
                url: Some("https://cdn.test/voice".into()),
                duration_ms: 4_000,
                ..Attachment::default()
            }),
            MessageBody::RichText(RichText {
                quick_replies: Vec::new(),
                text: "Chào @Lan, xem https://ví.dụ".into(),
                styles: vec![TextStyle {
                    start: 0,
                    len: 4,
                    kind: StyleKind::Bold,
                }],
                mentions: vec![Mention {
                    uid: "lan".into(),
                    pos: 5,
                    len: 4,
                    kind: MentionKind::User,
                }],
                quote: Some(ReplyQuote {
                    sender: Some(UserId::new("an")),
                    msg: None,
                    text: "[Photo]".into(),
                    thumb_url: Some("https://cdn.test/q.jpg".into()),
                }),
                urgency: None,
            }),
            MessageBody::Link(LinkPreview {
                url: "https://example.vn/a".into(),
                title: "Tin mới".into(),
                description: "Mô tả".into(),
                thumb_url: Some("https://cdn.test/t.jpg".into()),
                site: "example.vn".into(),
                sticker_pack: None,
            }),
            MessageBody::Contact(ContactCard {
                user_id: Some(UserId::new("77")),
                name: "Lan".into(),
                avatar_url: None,
                detail: "0900".into(),
            }),
            MessageBody::Location(Location {
                lat: "21.02".into(),
                lng: "105.85".into(),
                label: "Hồ Gươm".into(),
            }),
            MessageBody::Poll(Poll {
                question: "Ăn gì?".into(),
                event: None,
                poll_id: Some(1),
            }),
            MessageBody::Poll(Poll {
                question: String::new(),
                event: Some("An voted".into()),
                poll_id: Some(1),
            }),
            MessageBody::Todo("Mua sữa".into()),
            MessageBody::Notice("Lan added An to the group".into()),
            MessageBody::Recalled,
            MessageBody::Unsupported {
                msg_type: "chat.zinstant".into(),
            },
            MessageBody::Call(CallRecord {
                outgoing: true,
                video: false,
                outcome: CallOutcome::Completed,
                duration_s: 30,
            }),
        ];
        bodies
            .into_iter()
            .enumerate()
            .map(|(i, body)| {
                let i = i as u64 + 1;
                let mut m = msg(i, "lan", i.cast_signed(), false);
                m.body = body;
                m
            })
            .collect()
    }

    /// A created poll the group board has is drawn live (`poll_widget`) and sized to it; the
    /// board changing (a new option) re-sizes the row. Without the board it is the static card.
    #[test]
    fn poll_bubble_is_live_when_the_board_has_it() {
        use zalor_model::group_tools::{Poll as BoardPoll, PollOption, ToolEvent};
        let conv = ConvId::new("g");
        let mut m = msg(1, "lan", 1, false);
        m.body = MessageBody::Poll(zalor_model::Poll {
            question: "Ăn gì?".into(),
            event: None,
            poll_id: Some(7),
        });
        let spec = specs(std::slice::from_ref(&m), true)[0];
        let option = |id: i64| PollOption {
            id,
            content: format!("Món {id}"),
            ..PollOption::default()
        };
        let board = |options: Vec<PollOption>| {
            zalor_model::ClientEvent::GroupTools(ToolEvent::Loaded {
                conv: conv.clone(),
                polls: Some(vec![BoardPoll {
                    id: 7,
                    conv: conv.clone(),
                    question: "Ăn gì?".into(),
                    options,
                    ..BoardPoll::default()
                }]),
                reminders: None,
                notes: None,
            })
        };
        let mut state = State::new();
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut heights = Vec::new();
        for step in 0..3 {
            match step {
                1 => drop(state.apply(board(vec![option(1), option(2)]))),
                2 => drop(state.apply(board(vec![option(1), option(2), option(3)]))),
                _ => {}
            }
            let key = spec.key(&m, 600.0, state.group_tools().rev());
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let layout = layout_row(ui, &state, &m, spec, 600.0);
                assert_eq!(layout.live_poll.is_some(), step > 0);
                assert_eq!(
                    layout.card.is_some(),
                    step == 0,
                    "the static card without a board"
                );
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, layout.height()));
                assert!(
                    paint_row(
                        ui,
                        &state,
                        &conv,
                        &[&m],
                        spec,
                        &layout,
                        rect,
                        &mut Vec::new()
                    )
                    .is_empty()
                );
                heights.push((key, layout.height()));
            });
            out.textures_delta.clear();
        }
        // One more option is one more row; each board revision has its own height key.
        assert!(heights[2].1 > heights[1].1);
        assert_ne!(heights[1].0, heights[2].0);
    }

    /// Every body type is sized before anything loads, and lays out and paints headless in both
    /// themes; album photos fold into one grid row and notices into centred lines.
    #[test]
    fn every_body_type_is_sized_and_drawn() {
        let messages = every_body();
        let specs = specs(&messages, true);
        // The three album photos (rows 3..6): the first draws a grid of three.
        assert_eq!(specs[3].album, 3);
        assert!(specs[4].hidden && specs[5].hidden);
        // Notices stand alone: no avatar or name, and the row after starts a new run.
        let notice = messages
            .iter()
            .position(|m| matches!(m.body, MessageBody::Notice(_)))
            .unwrap();
        assert!(!specs[notice].avatar && !specs[notice].sender);
        assert!(specs[notice + 1].new_run);
        let state = State::new();
        let conv = ConvId::new("g");
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let layouts: Vec<RowLayout> = messages
                    .iter()
                    .zip(&specs)
                    .map(|(m, spec)| layout_row(ui, &state, m, *spec, 900.0))
                    .collect();
                let visual = |i: usize| layouts[i].visual;
                assert_eq!(
                    visual(0),
                    Visual::Picture {
                        size: vec2(320.0, 240.0),
                        sticker: false
                    }
                );
                // A named photo is captioned: the picture on top of a framed caption box.
                assert!(layouts[0].caption && layouts[0].framed);
                assert_eq!(
                    layouts[0].bubble,
                    vec2(320.0, 240.0 + CAPTION_TOP + BODY_LINE + CAPTION_BOTTOM)
                );
                // A picture without a caption (the GIF) stands without a bubble.
                assert!(!layouts[7].framed && layouts[7].pad == Vec2::ZERO);
                assert!(matches!(visual(7), Visual::Picture { size, .. } if size == layouts[7].bubble));
                assert!(matches!(visual(1), Visual::Picture { size, .. } if size == Vec2::splat(STICKER)));
                // A file card is framed, 374×48 inside 13 px of padding.
                assert!((layouts[2].bubble.x - (FILE_CARD_WIDTH + 2.0 * PAD.x)).abs() < 0.01);
                assert!(layouts[2].framed);
                assert!(matches!(visual(1), Visual::Picture { sticker: true, .. }));
                assert!(matches!(visual(2), Visual::File { .. }));
                assert!(matches!(visual(3), Visual::Album { size } if size.x > size.y));
                assert_eq!((visual(4), layouts[4].height()), (Visual::Hidden, 0.0));
                // A portrait video keeps its ratio.
                assert!(matches!(visual(6), Visual::Video { size } if size.y > size.x));
                assert!(matches!(visual(7), Visual::Picture { sticker: false, .. }));
                assert!(matches!(visual(8), Visual::File { .. }));
                assert!(visual(9) == Visual::Text && layouts[9].quote);
                assert!(layouts[9].bubble.y > QUOTE_HEIGHT);
                assert_eq!(layouts[9].links.len(), 1);
                for i in 10..=13 {
                    assert!(
                        matches!(visual(i), Visual::Card { size } if size.y > 0.0),
                        "row {i} is a card"
                    );
                }
                assert_eq!(visual(14), Visual::Notice, "a poll vote is a notice");
                assert!(matches!(visual(15), Visual::Card { .. }));
                assert_eq!(visual(16), Visual::Notice);
                for i in 17..=19 {
                    assert_eq!(visual(i), Visual::Text);
                }
                let mut y = 0.0;
                for (row, ((spec, layout), m)) in
                    specs.iter().zip(&layouts).zip(&messages).enumerate()
                {
                    let rect = Rect::from_min_size(Pos2::new(0.0, y), vec2(900.0, layout.height()));
                    let album = usize::from(spec.album).max(1);
                    let group: Vec<&Message> = messages[row..(row + album).min(messages.len())]
                        .iter()
                        .collect();
                    assert_eq!(group[0].uid, m.uid);
                    assert!(paint_row(ui, &state, &conv, &group, *spec, layout, rect, &mut Vec::new()).is_empty());
                    y += layout.height();
                }
            });
            out.textures_delta.clear();
        }
    }

    /// Recalled and unsupported rows read as muted lines, never as raw tags.
    #[test]
    fn recalled_and_unsupported_texts() {
        assert_eq!(
            body_text(&MessageBody::Recalled),
            (zalor_model::RECALLED_TEXT.to_owned(), true)
        );
        let (text, muted) = body_text(&MessageBody::Unsupported {
            msg_type: "chat.x".into(),
        });
        assert_eq!(text, "Unsupported message (type chat.x)");
        assert!(muted);
    }

    #[test]
    fn links_are_found() {
        let text = "xem https://example.com/a?b=1, và www.zalor.io. (http://x.y) không";
        let links: Vec<&str> = find_links(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(
            links,
            ["https://example.com/a?b=1", "www.zalor.io", "http://x.y"]
        );
        assert_eq!(link_url("www.zalor.io"), "https://www.zalor.io");
        assert!(find_links("no links, just https:// and awww.x").is_empty());
    }

    #[test]
    fn the_text_size_setting_scales_fonts_and_line_heights() {
        let (mut job, _) = body_job("hello", &theme::LIGHT, 300.0);
        scale_text(&mut job, 1.0);
        assert!((job.sections[0].format.font_id.size - BODY_SIZE).abs() < f32::EPSILON);
        scale_text(&mut job, 1.4);
        let f = &job.sections[0].format;
        assert!((f.font_id.size - BODY_SIZE * 1.4).abs() < 1e-3);
        assert!((f.line_height.unwrap_or_default() - BODY_LINE * 1.4).abs() < 1e-3);
    }

    #[test]
    fn body_job_marks_link_characters() {
        let text = "Đây: https://ví.dụ ok";
        let (job, links) = body_job(text, &theme::LIGHT, 300.0);
        assert_eq!(job.text, text);
        assert_eq!(links.len(), 1);
        let chars: Vec<char> = text.chars().collect();
        let linked: String = chars[links[0].0.clone()].iter().collect();
        assert_eq!(linked, "https://ví.dụ");
    }

    /// Lays out and paints every row variant headless, in both themes, and checks that the
    /// measured height covers what is painted.
    #[test]
    fn rows_draw_headless() {
        let mut messages = vec![
            msg(1, "lan", 0, false),
            msg(2, "lan", 1, false),
            msg(3, "me", 2, true),
            msg(4, "me", 70, true),
        ];
        messages[1].reactions.add("👍", &UserId::new("me"), 1);
        messages[1].reactions.add("❤", &UserId::new("an"), 2);
        messages[1].body = MessageBody::Text("see https://example.com".into());
        messages[2].status = DeliveryStatus::Failed {
            reason: "offline".into(),
        };
        let specs = specs(&messages, true);
        let state = State::new();
        let conv = ConvId::new("g");
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut y = 0.0;
                for (m, spec) in messages.iter().zip(&specs) {
                    let layout = layout_row(ui, &state, m, *spec, 600.0);
                    let height = layout.height();
                    assert!(height >= layout.above() + layout.bubble.y + layout.gap);
                    let rect = Rect::from_min_size(Pos2::new(0.0, y), vec2(600.0, height));
                    assert!(
                        paint_row(
                            ui,
                            &state,
                            &conv,
                            &[m],
                            *spec,
                            &layout,
                            rect,
                            &mut Vec::new()
                        )
                        .is_empty()
                    );
                    y += height;
                }
                // The reaction chip and the status pill add room under their bubbles.
                let plain = layout_row(ui, &state, &messages[0], specs[0], 600.0);
                let reacted = layout_row(ui, &state, &messages[1], specs[1], 600.0);
                assert!(reacted.reactions.is_some() && plain.reactions.is_none());
                assert_eq!(reacted.links.len(), 1);
                let last = layout_row(ui, &state, &messages[3], specs[3], 600.0);
                assert!(last.status.is_some() && last.separator.is_some());
                // The first bubble: a name and one line of text with its time in 13 px of
                // padding (the reference's 12 px inside a 1 px border).
                assert!(plain.framed && plain.sender.is_some() && plain.meta.is_none());
                assert!(
                    (plain.bubble.y - (2.0 * PAD.y + NAME_LINE + NAME_GAP + BODY_LINE)).abs()
                        <= 1.0,
                    "{:?}",
                    plain.bubble
                );
                // Others' rows without a time or reactions need no room under them.
                assert!(plain.below.abs() < 0.01);
                // The reacted row ends its block: time inside, room for its chip below.
                assert!(reacted.meta.is_some() && (reacted.below - REACT_SPACE).abs() < 0.01);
                // The newest own row carries the status pill instead.
                assert!((last.below - (STATUS_GAP + STATUS_HEIGHT)).abs() < 0.01);
                assert!((last.above() - SEPARATOR).abs() < 0.01);
            });
            out.textures_delta.clear();
        }
    }

    /// Paints one notice in a pane `width` wide; returns the pill, the text's rect and the
    /// row's rect, from the shapes actually drawn.
    fn painted_notice(text: &str, width: f32) -> (Rect, Rect, Rect) {
        let mut m = msg(1, "lan", 0, false);
        m.body = MessageBody::Notice(text.into());
        let messages = [m];
        let specs = specs(&messages, true);
        let (state, conv) = (State::new(), ConvId::new("g"));
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        ctx.set_theme(egui::Theme::Dark);
        let fill = theme::palette_of(true).notice_bg;
        let mut rects = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let layout = layout_row(ui, &state, &messages[0], specs[0], width);
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, layout.height()));
            paint_row(
                ui,
                &state,
                &conv,
                &[&messages[0]],
                specs[0],
                &layout,
                rect,
                &mut Vec::new(),
            );
            rects = Some((layout.height(), layout.bubble, rect));
        });
        out.textures_delta.clear();
        let (_, _, row) = rects.unwrap();
        let mut pill = None;
        let mut text_rect = None;
        for clipped in &out.shapes {
            match &clipped.shape {
                egui::Shape::Rect(r) if r.fill == fill => pill = Some(r.rect),
                egui::Shape::Text(t) => {
                    text_rect = Some(t.galley.rect.translate(t.pos.to_vec2()));
                }
                _ => {}
            }
        }
        (pill.expect("a pill"), text_rect.expect("text"), row)
    }

    #[test]
    fn a_short_notice_is_centred_on_its_pill() {
        let (pill, text, row) = painted_notice("Lan added An to the group", 600.0);
        assert!(
            (pill.center().x - text.center().x).abs() < 0.6,
            "{pill:?} {text:?}"
        );
        assert!(
            (pill.center().y - text.center().y).abs() < 0.6,
            "{pill:?} {text:?}"
        );
        assert!(pill.contains_rect(text));
        assert!((pill.center().x - row.center().x).abs() < 0.6);
    }

    #[test]
    fn a_long_notice_wraps_inside_a_narrow_pane() {
        let long = "Lan, An, Binh, Chau, Dung, Em, Phuc and Giang were added to the group by Hoa";
        let width = 260.0;
        let (pill, text, row) = painted_notice(long, width);
        assert!(text.height() > 30.0, "it wraps: {text:?}");
        assert!(row.contains_rect(pill), "{pill:?} inside {row:?}");
        assert!(pill.contains_rect(text), "{pill:?} holds {text:?}");
        assert!((pill.center().x - text.center().x).abs() < 0.6);
        assert!((pill.center().x - row.center().x).abs() < 0.6);
        assert!(pill.min.y >= row.min.y && pill.max.y <= row.max.y);
    }

    fn poll_event(uid: u64, poll: i64, minutes: i64) -> Message {
        let mut m = msg(uid, "lan", minutes, false);
        m.body = MessageBody::Poll(zalor_model::Poll {
            question: String::new(),
            event: Some("Lan voted in the poll: Lunch".into()),
            poll_id: Some(poll),
        });
        m
    }

    /// More than two notices of one poll in a row fold into the last, which gets the "View more"
    /// pill; the pill shows them again (Zalo PC `getContinuosPollInfoSection`).
    #[test]
    fn poll_notices_of_one_poll_fold_into_the_last() {
        let mut messages = vec![
            msg(1, "an", 0, false),
            poll_event(2, 7, 1),
            poll_event(3, 7, 2),
            poll_event(4, 7, 3),
            // Another poll, then a message: no run longer than one.
            poll_event(5, 8, 4),
            msg(6, "an", 5, false),
            // Two of the same poll a day later: a run of two stays as it is.
            poll_event(7, 7, 24 * 60),
            poll_event(8, 7, 24 * 60 + 1),
            // Three more, a time separator among them: still one run, only the last shows.
            poll_event(9, 9, 24 * 60 + 2),
            poll_event(10, 9, 24 * 60 + 40),
            poll_event(11, 9, 24 * 60 + 41),
        ];
        let refs: Vec<&Message> = messages.iter().collect();
        let folded = row_specs_with(&refs, true, None, &HashSet::new());
        let hidden: Vec<bool> = folded.iter().map(|s| s.hidden).collect();
        assert_eq!(
            hidden,
            [
                false, true, true, false, false, false, false, false, true, true, false
            ]
        );
        let more: Vec<bool> = folded.iter().map(|s| s.more).collect();
        assert_eq!(
            more,
            [
                false, false, false, true, false, false, false, false, false, false, true
            ]
        );
        assert!(
            folded[8].separator.is_none() && folded[9].separator.is_none(),
            "hidden rows draw no separator"
        );

        // Expanded: every notice shows, no pill; the run stays open when it grows.
        let open: HashSet<u64> = [4, 11].into();
        let shown = row_specs_with(&refs, true, None, &open);
        assert!(shown.iter().all(|s| !s.hidden && !s.more));
        let grown = [messages.as_slice(), &[poll_event(12, 9, 24 * 60 + 42)]].concat();
        let refs: Vec<&Message> = grown.iter().collect();
        let shown = row_specs_with(&refs, true, None, &open);
        assert!(shown.iter().all(|s| !s.hidden && !s.more));

        // Notices without a poll id are never folded.
        for m in &mut messages {
            if let MessageBody::Poll(p) = &mut m.body {
                p.poll_id = None;
            }
        }
        let refs: Vec<&Message> = messages.iter().collect();
        assert!(
            row_specs_with(&refs, true, None, &HashSet::new())
                .iter()
                .all(|s| !s.hidden && !s.more && s.card.is_none())
        );
    }

    /// The card of a poll goes under its newest message, wherever the notices of other polls
    /// and chat messages sit (Zalo PC `isShowPollCard`).
    #[test]
    fn the_poll_card_is_under_the_newest_message_of_the_poll() {
        let messages = [
            poll_event(1, 7, 0),
            poll_event(2, 8, 1),
            msg(3, "an", 2, false),
            poll_event(4, 7, 3),
            poll_event(5, 8, 4),
            poll_event(6, 7, 5),
        ];
        let refs: Vec<&Message> = messages.iter().collect();
        let specs = row_specs_with(&refs, true, None, &HashSet::new());
        let cards: Vec<Option<i64>> = specs.iter().map(|s| s.card).collect();
        assert_eq!(cards, [None, None, None, None, Some(8), Some(7)]);
    }

    #[test]
    fn a_folded_row_has_the_pill_in_its_height_and_the_hidden_ones_none() {
        let messages = [
            poll_event(1, 7, 0),
            poll_event(2, 7, 1),
            poll_event(3, 7, 2),
        ];
        let refs: Vec<&Message> = messages.iter().collect();
        let folded = row_specs_with(&refs, true, None, &HashSet::new());
        let plain = RowSpec {
            more: false,
            ..folded[2]
        };
        assert!(
            (estimate_height(&messages[2], folded[2], 800.0)
                - estimate_height(&messages[2], plain, 800.0)
                - MORE_BLOCK)
                .abs()
                < 0.01
        );
        assert_ne!(
            folded[2].key(&messages[2], 800.0, 0),
            plain.key(&messages[2], 800.0, 0)
        );
        assert!(estimate_height(&messages[0], folded[0], 800.0).abs() < 0.01);
    }

    /// PC's `getDisplayEllipsisText(question, 2, 50)`.
    #[test]
    fn a_poll_notice_cuts_a_long_question() {
        // The question itself, when the message has it.
        let (text, question) = poll_event_text(
            "You voted in the poll: Which seat do you want?",
            "Which seat do you want?",
        );
        assert_eq!(text, "You voted in the poll: Which seat do you want?");
        assert_eq!(&text[question.unwrap()], "Which seat do you want?");
        let long = "Which of these very different places should we all meet at for lunch?";
        let (text, question) = poll_event_text(&format!("An closed the poll: {long}."), long);
        assert_eq!(
            text,
            "An closed the poll: Which of these very different places should we ...."
        );
        assert_eq!(
            &text[question.unwrap()],
            "Which of these very different places should we ..."
        );
        // Lines beyond the second are cut.
        assert_eq!(poll_question_text("a\nb\nc"), "a\nb ...");
        // A line without the question: what follows the first ": " is it.
        let (text, question) = poll_event_text("An voted in the poll: Which seat do you want?", "");
        assert_eq!(&text[question.unwrap()], "Which seat do you want?");
        assert_eq!(
            poll_event_text("No colon here", ""),
            ("No colon here".into(), None)
        );
    }

    /// A created poll that names its board poll stands alone in the middle of the log: no
    /// avatar, no name, no time. One without an id is an ordinary bubble.
    #[test]
    fn a_poll_card_stands_alone() {
        let mut card = msg(1, "lan", 0, false);
        card.body = MessageBody::Poll(zalor_model::Poll {
            question: "Lunch?".into(),
            event: None,
            poll_id: Some(7),
        });
        let mut plain = card.clone();
        plain.uid = 2;
        plain.body = MessageBody::Poll(zalor_model::Poll {
            question: "Lunch?".into(),
            event: None,
            poll_id: None,
        });
        let s = specs(&[card.clone(), plain.clone()], true);
        assert!(!s[0].avatar && !s[0].sender && !s[0].time);
        assert!(s[1].avatar && s[1].sender && s[1].time);
        assert!(s[1].new_run, "the card ends the block before the bubble");
        assert!(stands_alone(&card.body) && !stands_alone(&plain.body));
    }

    #[test]
    fn a_wrapped_notice_estimate_is_close_to_its_layout() {
        let long = "Lan, An, Binh, Chau, Dung, Em, Phuc and Giang were added to the group by Hoa";
        let mut m = msg(1, "lan", 0, false);
        m.body = MessageBody::Notice(long.into());
        let spec = specs(std::slice::from_ref(&m), true)[0];
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let state = State::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let laid = layout_row(ui, &state, &m, spec, 260.0).height();
            let estimate = estimate_height(&m, spec, 260.0);
            assert!((laid - estimate).abs() <= 20.0, "{laid} vs {estimate}");
            assert!(
                estimate
                    > estimate_height(
                        &{
                            let mut s = m.clone();
                            s.body = MessageBody::Notice("Hi".into());
                            s
                        },
                        spec,
                        260.0
                    )
            );
        });
        out.textures_delta.clear();
    }

    // ---- the log as a whole, headless ------------------------------------------------------

    fn account() -> zalor_model::Account {
        zalor_model::Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }
    }

    fn incoming(i: i64, ts_base: i64) -> zalor_model::IncomingMessage {
        zalor_model::IncomingMessage {
            server_id: zalor_model::MsgId::new(format!("m{i}")),
            local_id: None,
            sender: UserId::new(if i % 3 == 0 { "me" } else { "lan" }),
            ts: Timestamp(ts_base + i * 60_000),
            body: MessageBody::Text(format!("message number {i} with some text to wrap around")),
            reactions: zalor_model::Reactions::default(),
        }
    }

    /// A state with conversations `a` and `b`, each with messages `from..to`.
    fn chat_state(range: std::ops::Range<i64>) -> State {
        use zalor_model::{ClientEvent, ConversationKind};
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(account()));
        let conv = |id: &str| {
            zalor_model::Conversation::new(
                ConvId::new(id),
                ConversationKind::Group { member_count: 3 },
                id,
            )
        };
        state.apply(ClientEvent::ConversationsLoaded(vec![conv("a"), conv("b")]));
        for id in ["a", "b"] {
            state.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new(id),
                messages: range
                    .clone()
                    .map(|i| incoming(i, 1_700_000_000_000))
                    .collect(),
                has_older: true,
            });
        }
        state
    }

    fn harness() -> egui::Context {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        ctx
    }

    fn frame(
        ctx: &egui::Context,
        log: &mut MessageLog,
        state: &State,
        conv: &str,
    ) -> Vec<LogAction> {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(raw, |ui| {
            actions = log.show(ui, state, &ConvId::new(conv));
        });
        out.textures_delta.clear();
        actions
    }

    /// One frame with `events`; the platform commands it produced.
    fn frame_with(
        ctx: &egui::Context,
        log: &mut MessageLog,
        state: &State,
        events: Vec<egui::Event>,
    ) -> Vec<egui::output::OutputCommand> {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            log.show(ui, state, &ConvId::new("a"));
        });
        out.textures_delta.clear();
        out.platform_output.commands
    }

    fn pointer(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn text_state(text: &str) -> State {
        use zalor_model::{ClientEvent, ConversationKind};
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(account()));
        state.apply(ClientEvent::ConversationsLoaded(vec![
            zalor_model::Conversation::new(
                ConvId::new("a"),
                ConversationKind::Group { member_count: 3 },
                "a",
            ),
        ]));
        let mut m = incoming(1, 1_700_000_000_000);
        m.body = MessageBody::Text(text.into());
        state.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("a"),
            messages: vec![m],
            has_older: false,
        });
        state
    }

    #[test]
    fn dragging_across_text_selects_it_and_a_link_click_opens() {
        let state = text_state("see https://example.com/x now");
        let ctx = harness();
        let mut log = MessageLog::default();
        for _ in 0..4 {
            frame_with(&ctx, &mut log, &state, vec![]);
        }
        // Drag along the bubble at the bottom of the log.
        let mut selected = None;
        for y in (270_u16..330).step_by(4) {
            let y = f32::from(y);
            let at = |x: f32| Pos2::new(x, y);
            frame_with(
                &ctx,
                &mut log,
                &state,
                vec![egui::Event::PointerMoved(at(90.0))],
            );
            frame_with(&ctx, &mut log, &state, vec![pointer(at(90.0), true)]);
            frame_with(
                &ctx,
                &mut log,
                &state,
                vec![egui::Event::PointerMoved(at(150.0))],
            );
            frame_with(
                &ctx,
                &mut log,
                &state,
                vec![egui::Event::PointerMoved(at(200.0))],
            );
            frame_with(&ctx, &mut log, &state, vec![pointer(at(200.0), false)]);
            if let Some(text) = msg_select::selected_text(&ctx) {
                selected = Some(text);
                break;
            }
        }
        let selected = selected.expect("a drag over the text selects it");
        assert!(
            "see https://example.com/x now".contains(&selected),
            "{selected}"
        );
        // A click on the link opens it.
        let mut opened = false;
        for y in (270_u16..330).step_by(3) {
            let at = Pos2::new(135.0, f32::from(y));
            frame_with(&ctx, &mut log, &state, vec![egui::Event::PointerMoved(at)]);
            frame_with(&ctx, &mut log, &state, vec![pointer(at, true)]);
            let cmds = frame_with(&ctx, &mut log, &state, vec![pointer(at, false)]);
            if cmds
                .iter()
                .any(|c| matches!(c, egui::output::OutputCommand::OpenUrl(u) if u.url == "https://example.com/x"))
            {
                opened = true;
                break;
            }
        }
        assert!(opened, "clicking the link opens it");
    }

    #[test]
    fn a_double_click_beside_a_message_replies_unless_turned_off() {
        let state = text_state("hello there");
        let replies = |on: bool| {
            let ctx = harness();
            crate::msg_menu::set_double_click_reply(&ctx, on);
            let mut log = MessageLog::default();
            for _ in 0..4 {
                frame_with(&ctx, &mut log, &state, vec![]);
            }
            let mut replied = false;
            for y in (270_u16..350).step_by(6) {
                // Far to the right of the incoming bubble.
                let at = Pos2::new(600.0, f32::from(y));
                for events in [
                    vec![egui::Event::PointerMoved(at)],
                    vec![pointer(at, true)],
                    vec![pointer(at, false)],
                    vec![pointer(at, true)],
                    vec![pointer(at, false)],
                ] {
                    let raw = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                        events,
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(raw, |ui| {
                        replied |= log
                            .show(ui, &state, &ConvId::new("a"))
                            .iter()
                            .any(|a| matches!(a, LogAction::Reply(_)));
                    });
                    out.textures_delta.clear();
                }
                if replied {
                    break;
                }
            }
            replied
        };
        assert!(replies(true));
        assert!(!replies(false));
    }

    #[test]
    fn selection_mode_copies_the_ticked_messages_as_lines() {
        let state = text_state("hello there");
        let ctx = harness();
        let mut log = MessageLog::default();
        let uid = state
            .messages(&ConvId::new("a"))
            .and_then(|w| w.iter().next().map(|m| m.uid))
            .expect("one message");
        frame_with(&ctx, &mut log, &state, vec![]);
        msg_select::begin(&ctx, "a", uid);
        frame_with(&ctx, &mut log, &state, vec![]);
        let cmds = frame_with(&ctx, &mut log, &state, vec![egui::Event::Copy]);
        let copied: Vec<&str> = cmds
            .iter()
            .filter_map(|c| match c {
                egui::output::OutputCommand::CopyText(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(copied.len(), 1);
        assert!(
            copied[0].starts_with('[') && copied[0].ends_with("lan: hello there"),
            "{copied:?}"
        );
        // Esc leaves the mode.
        frame_with(
            &ctx,
            &mut log,
            &state,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(!msg_select::multi_active(&ctx));
    }

    /// The react button hangs below its bubble: the next row must not cover it.
    #[test]
    fn the_react_button_is_painted_over_the_next_bubble() {
        let ctx = harness();
        let state = chat_state(1..3);
        let mut log = MessageLog::default();
        let fill = theme::palette_of(ctx.theme() == egui::Theme::Dark).bubble_other;
        let mut shapes = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                log.show(ui, &state, &ConvId::new("a"));
            });
            out.textures_delta.clear();
            out.shapes
        };
        let bubbles = |shapes: &[egui::epaint::ClippedShape]| -> Vec<(usize, Rect)> {
            shapes
                .iter()
                .enumerate()
                .filter_map(|(i, s)| match &s.shape {
                    egui::Shape::Rect(r) if r.fill == fill => Some((i, r.rect)),
                    _ => None,
                })
                .collect()
        };
        shapes(Vec::new());
        let first = bubbles(&shapes(Vec::new()))[0].1;
        let over = egui::Event::PointerMoved(first.center());
        shapes(vec![over.clone()]);
        let painted = shapes(vec![over]);
        let next = bubbles(&painted)[1];
        let like = react_rect(first);
        assert!(like.intersects(next.1), "{like:?} {next:?}");
        let button = painted
            .iter()
            .position(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.center == like.center()))
            .expect("the hovered bubble shows its react button");
        assert!(button > next.0);
    }

    #[test]
    fn the_first_frame_shows_the_newest_message_at_the_bottom() {
        let ctx = harness();
        let state = chat_state(0..200);
        let newest = state
            .messages(&ConvId::new("a"))
            .unwrap()
            .last()
            .unwrap()
            .uid;
        let mut log = MessageLog::default();
        // No "load older" before the view has settled.
        assert!(frame(&ctx, &mut log, &state, "a").is_empty());
        let first = log.frame.clone();
        assert!(first.max_offset > 1000.0, "a long log: {first:?}");
        assert!((first.offset - first.max_offset).abs() < 0.5, "{first:?}");
        assert_eq!(
            first.painted.last(),
            Some(&newest),
            "the newest row is painted"
        );
        assert!(first.painted.len() < 40, "still virtualised");

        // Later frames replace the estimates of the rows above with measured heights, which
        // changes the content height but never what is on screen: still the same rows, still
        // at the bottom.
        for _ in 0..30 {
            frame(&ctx, &mut log, &state, "a");
            assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
            assert_eq!(log.frame.painted, first.painted);
        }
    }

    #[test]
    fn a_new_message_keeps_a_bottom_view_at_the_bottom() {
        let ctx = harness();
        let mut state = chat_state(0..60);
        let mut log = MessageLog::default();
        frame(&ctx, &mut log, &state, "a");
        state.apply(zalor_model::ClientEvent::MessageReceived {
            conv: ConvId::new("a"),
            message: incoming(500, 1_700_000_000_000),
        });
        let newest = state
            .messages(&ConvId::new("a"))
            .unwrap()
            .last()
            .unwrap()
            .uid;
        frame(&ctx, &mut log, &state, "a");
        assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
        assert_eq!(
            log.frame.painted.last(),
            Some(&newest),
            "painted in the same frame"
        );
    }

    #[test]
    fn the_last_message_has_room_above_the_composer() {
        let ctx = harness();
        let state = chat_state(0..60);
        let mut log = MessageLog::default();
        frame(&ctx, &mut log, &state, "a");
        // The content ends BOTTOM_PAD below the last row, and the view is scrolled to the end.
        let heights_end = {
            let window = state.messages(&ConvId::new("a")).unwrap();
            let messages: Vec<&Message> = window.iter().collect();
            let specs = row_specs(&messages, true);
            let mut total = HEADER;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                for (m, spec) in messages.iter().zip(&specs) {
                    total += layout_row(ui, &state, m, *spec, 800.0).height();
                }
            });
            out.textures_delta.clear();
            total
        };
        let content = log.frame.max_offset + 600.0;
        assert!(
            content >= heights_end + BOTTOM_PAD - 40.0,
            "{content} {heights_end}"
        );
    }

    #[test]
    fn older_history_keeps_the_viewport_on_the_same_rows() {
        let ctx = harness();
        let mut state = chat_state(100..160);
        let mut log = MessageLog::default();
        frame(&ctx, &mut log, &state, "a");
        // Scroll up a little by dragging the wheel: use a raw scroll event.
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events: vec![
                egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, 400.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let conv = ConvId::new("a");
        let mut out = ctx.run_ui(raw, |ui| {
            log.show(ui, &state, &conv);
        });
        out.textures_delta.clear();
        frame(&ctx, &mut log, &state, "a");
        assert!(
            log.frame.offset < log.frame.max_offset - 100.0,
            "scrolled up"
        );
        let top_row = log.frame.painted[0];
        let before_offset = log.frame.offset;

        state.apply(zalor_model::ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: (40..100).map(|i| incoming(i, 1_700_000_000_000)).collect(),
            has_older: true,
        });
        frame(&ctx, &mut log, &state, "a");
        frame(&ctx, &mut log, &state, "a");
        assert!(
            log.frame.offset > before_offset + 500.0,
            "content moved down by the new rows"
        );
        assert!(
            log.frame.painted.contains(&top_row),
            "the same row is still on screen"
        );
    }

    #[test]
    fn each_conversation_keeps_its_place() {
        let ctx = harness();
        let state = chat_state(0..120);
        let mut log = MessageLog::default();
        frame(&ctx, &mut log, &state, "a");
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events: vec![
                egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, 700.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let conv_a = ConvId::new("a");
        let mut out = ctx.run_ui(raw, |ui| {
            log.show(ui, &state, &conv_a);
        });
        out.textures_delta.clear();
        // Let the smooth-scroll animation of the wheel finish.
        for _ in 0..60 {
            frame(&ctx, &mut log, &state, "a");
        }
        let a_offset = log.frame.offset;
        let a_top = log.frame.painted[0];
        assert!(a_offset < log.frame.max_offset - 300.0);

        // `b` opens at its bottom.
        frame(&ctx, &mut log, &state, "b");
        assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
        // Back in `a`: where it was.
        frame(&ctx, &mut log, &state, "a");
        frame(&ctx, &mut log, &state, "a");
        assert!(
            log.frame.offset < log.frame.max_offset - 300.0,
            "not at the bottom"
        );
        assert_eq!(log.frame.painted[0], a_top, "the same row is on top");
    }

    #[test]
    fn a_place_far_up_opens_at_the_bottom_and_is_offered_again() {
        let ctx = harness();
        let state = chat_state(0..120);
        let mut log = MessageLog::default();
        frame(&ctx, &mut log, &state, "a");
        scroll_up(&ctx, &mut log, &state);
        let a_top = log.frame.painted[0];
        assert!(log.frame.max_offset - log.frame.offset > 1200.0);

        frame(&ctx, &mut log, &state, "b");
        for _ in 0..3 {
            frame(&ctx, &mut log, &state, "a");
        }
        assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
        // What the button does.
        log.to_last_pos = true;
        for _ in 0..3 {
            frame(&ctx, &mut log, &state, "a");
        }
        assert_eq!(log.frame.painted[0], a_top);
    }

    // ---- divider, scroll button, sticky day, album caption ---------------------------------

    /// A conversation `a` with `unread` unread messages, opened, with messages `range`
    /// (every third one is the account's own).
    fn unread_state(range: std::ops::Range<i64>, unread: u32) -> State {
        use zalor_model::{ClientEvent, ConversationKind};
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(account()));
        let mut c = zalor_model::Conversation::new(
            ConvId::new("a"),
            ConversationKind::Direct {
                peer: UserId::new("lan"),
            },
            "Lan",
        );
        c.unread = unread;
        state.apply(ClientEvent::ConversationsLoaded(vec![c]));
        state.open_conversation(&ConvId::new("a"));
        state.apply(ClientEvent::HistoryLoaded {
            conv: ConvId::new("a"),
            messages: range.map(|i| incoming(i, 1_700_000_000_000)).collect(),
            has_older: false,
        });
        state
    }

    fn scroll_up(ctx: &egui::Context, log: &mut MessageLog, state: &State) {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events: vec![
                egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, 1500.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let conv = ConvId::new("a");
        let mut out = ctx.run_ui(raw, |ui| {
            log.show(ui, state, &conv);
        });
        out.textures_delta.clear();
        for _ in 0..60 {
            frame(ctx, log, state, "a");
        }
    }

    #[test]
    fn a_chat_can_open_at_its_first_unread_message() {
        let ctx = harness();
        crate::chat_prefs::set(
            &ctx,
            crate::chat_prefs::ChatPrefs {
                open_at_last_seen: true,
                ..Default::default()
            },
        );
        let state = unread_state(0..60, 30);
        let first = state.first_unread(&ConvId::new("a")).unwrap();
        let mut log = MessageLog::default();
        for _ in 0..11 {
            frame(&ctx, &mut log, &state, "a");
        }
        assert!(log.frame.offset < log.frame.max_offset - 1.0);
        assert_eq!(log.frame.painted.first(), Some(&first));
    }

    #[test]
    fn the_new_messages_divider_is_above_the_first_unread_row_and_the_view_stays_at_the_bottom() {
        let ctx = harness();
        let state = unread_state(0..60, 4);
        let a = ConvId::new("a");
        let first = state.first_unread(&a).expect("the divider has a place");
        let mut log = MessageLog::default();
        for _ in 0..11 {
            frame(&ctx, &mut log, &state, "a");
        }
        let rows = log.rows.as_ref().unwrap();
        assert_eq!(rows.divider, Some(first));
        let at = rows.uids.iter().position(|u| *u == first).unwrap();
        let marked: Vec<usize> = rows
            .specs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.divider)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(marked, [at]);
        // Exactly four incoming messages are at or below it (the account's own do not count).
        let window = state.messages(&a).unwrap();
        let below = window
            .iter()
            .skip_while(|m| m.uid != first)
            .filter(|m| !m.outgoing)
            .count();
        assert_eq!(below, 4);
        // Still anchored at the bottom, and the divider adds its height to the row.
        assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
        let m = window.by_uid(first).unwrap();
        let with = RowSpec {
            divider: true,
            ..rows.specs[at]
        };
        let without = RowSpec {
            divider: false,
            ..rows.specs[at]
        };
        assert!(
            (estimate_height(m, with, 800.0)
                - estimate_height(m, without, 800.0)
                - extras::DIVIDER_HEIGHT)
                .abs()
                < 0.01
        );
        assert_ne!(with.key(m, 800.0, 0), without.key(m, 800.0, 0));
    }

    #[test]
    fn the_scroll_button_counts_new_messages_while_scrolled_up_and_goes_at_the_bottom() {
        let ctx = harness();
        let mut state = chat_state(0..120);
        let mut log = MessageLog::default();
        frame(&ctx, &mut log, &state, "a");
        assert_eq!(log.frame.button, None, "at the bottom there is no button");
        scroll_up(&ctx, &mut log, &state);
        assert!(log.frame.offset < log.frame.max_offset - 300.0);
        assert_eq!(log.frame.button, Some(0), "scrolled up, nothing new yet");
        for i in [500, 501] {
            state.apply(zalor_model::ClientEvent::MessageReceived {
                conv: ConvId::new("a"),
                message: zalor_model::IncomingMessage {
                    sender: UserId::new("lan"),
                    ..incoming(i, 1_700_000_000_000)
                },
            });
        }
        // System lines are not counted.
        state.apply(zalor_model::ClientEvent::MessageReceived {
            conv: ConvId::new("a"),
            message: zalor_model::IncomingMessage {
                sender: UserId::new("lan"),
                body: MessageBody::Notice("joined".into()),
                ..incoming(502, 1_700_000_000_000)
            },
        });
        for _ in 0..3 {
            frame(&ctx, &mut log, &state, "a");
        }
        assert_eq!(log.frame.button, Some(2));
        // A click goes to the bottom, where the button leaves.
        log.to_bottom = true;
        for _ in 0..3 {
            frame(&ctx, &mut log, &state, "a");
        }
        assert!((log.frame.offset - log.frame.max_offset).abs() < 0.5);
        assert_eq!(log.frame.button, None);
    }

    #[test]
    fn the_sticky_day_pill_shows_once_a_pill_has_scrolled_off_the_top() {
        let ctx = harness();
        // One message every 12 hours: a new day roughly every other row.
        let mut state = chat_state(0..0);
        state.apply(zalor_model::ClientEvent::HistoryLoaded {
            conv: ConvId::new("a"),
            messages: (0..80)
                .map(|i| zalor_model::IncomingMessage {
                    ts: Timestamp(1_700_000_000_000 + i * 12 * 3_600_000),
                    ..incoming(i, 0)
                })
                .collect(),
            has_older: false,
        });
        let mut log = MessageLog::default();
        for _ in 0..4 {
            frame(&ctx, &mut log, &state, "a");
        }
        let rows = log.rows.as_ref().unwrap();
        let starts: Vec<NaiveDate> = rows.day_starts.iter().map(|(_, d)| *d).collect();
        assert!(starts.len() > 20, "{} days", starts.len());
        // The pill only shows while the user scrolls, so scroll before expecting it.
        scroll_up(&ctx, &mut log, &state);
        let sticky = log.frame.sticky.expect("a day sticks after scrolling");
        assert!(starts.contains(&sticky));
        scroll_up(&ctx, &mut log, &state);
        assert!(log.frame.sticky.is_some());
    }

    fn album_photo(uid: u64, caption: &str) -> Message {
        Message {
            uid,
            local_id: None,
            server_id: Some(zalor_model::MsgId::new(format!("p{uid}"))),
            sender: UserId::new("lan"),
            outgoing: false,
            ts: Timestamp(1_700_000_000_000 + i64::try_from(uid).unwrap()),
            body: MessageBody::Attachment(zalor_model::Attachment {
                kind: AttachmentKind::Image {
                    width: 800,
                    height: 600,
                },
                name: caption.into(),
                url: Some(format!("https://p.test/{uid}.jpg")),
                album: Some(zalor_model::Album {
                    id: "alb".into(),
                    index: u32::try_from(uid).unwrap(),
                    total: 3,
                }),
                ..zalor_model::Attachment::default()
            }),
            status: DeliveryStatus::Sent,
            reactions: Reactions::default(),
            rev: 0,
        }
    }

    #[test]
    fn an_albums_caption_is_drawn_under_the_grid() {
        let ctx = harness();
        let plain = [album_photo(1, ""), album_photo(2, ""), album_photo(3, "")];
        let captioned = [
            album_photo(1, ""),
            album_photo(2, "Chuyến đi Đà Nẵng rất vui, đi cùng cả nhà"),
            album_photo(3, ""),
        ];
        let state = State::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let measure = |msgs: &[Message]| {
                let refs: Vec<&Message> = msgs.iter().collect();
                let specs = row_specs(&refs, false);
                assert_eq!(specs[0].album, 3);
                assert!(specs[1].hidden && specs[2].hidden);
                let layout = layout_group(ui, &state, &refs, specs[0], 800.0);
                (specs[0], layout)
            };
            let (plain_spec, plain_layout) = measure(&plain);
            let (cap_spec, cap_layout) = measure(&captioned);
            assert_eq!(plain_spec.album_caption, 0);
            assert!(!plain_layout.caption);
            assert_eq!(cap_spec.album_caption, 41);
            assert!(cap_layout.caption);
            assert!(cap_layout.framed, "a captioned grid sits in a bubble");
            assert!(cap_layout.body.text().starts_with("Chuyến đi"));
            // The caption's lines come under the grid, which keeps its size.
            let Visual::Album { size: plain_grid } = plain_layout.visual else {
                panic!("an album");
            };
            let Visual::Album { size: cap_grid } = cap_layout.visual else {
                panic!("an album");
            };
            assert_eq!(plain_grid, cap_grid);
            assert!(
                cap_layout.bubble.y >= cap_grid.y + CAPTION_TOP + BODY_LINE + CAPTION_BOTTOM,
                "{:?} {cap_grid:?}",
                cap_layout.bubble
            );
            assert!(cap_layout.height() > plain_layout.height());
            // The estimate knows about the caption too, and the key tells the two apart.
            assert!(
                estimate_height(&captioned[0], cap_spec, 800.0)
                    > estimate_height(&plain[0], plain_spec, 800.0) + BODY_LINE
            );
            assert_ne!(
                cap_spec.key(&captioned[0], 800.0, 0),
                plain_spec.key(&plain[0], 800.0, 0)
            );
        });
        out.textures_delta.clear();
    }
}

#[cfg(test)]
#[path = "message_log_touch_tests.rs"]
mod touch_tests;
