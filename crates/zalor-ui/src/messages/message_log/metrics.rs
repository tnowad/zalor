//! Geometry and type of the official client's message view (docs/ui-message-view.md §2, §3),
//! and the list's limits.

use crate::time_fmt::Duration;
use crate::tokens::radius;
use crate::tokens::size;
use crate::tokens::space;
use crate::tokens::text;

// Geometry and type of the official client's message view (docs/ui-message-view.md §2, §3).

pub(super) const HEADER: f32 = 32.0;

/// The top of a group's log once its whole history is loaded: the name and a grid of members
/// (the official client's "group created" block).
pub(super) const INTRO_HEIGHT: f32 = 196.0;

/// From the intro's top to the centre of its first row of avatars.
pub(super) const INTRO_FIRST_ROW: f32 = 84.0;

/// Avatars in the intro's grid, the last cell being the "+N" count when members are left.
pub(super) const INTRO_CELLS: usize = 8;

pub(super) const INTRO_AVATAR: f32 = 56.0;

/// Space under the newest row, so it does not touch the composer.
pub(super) const BOTTOM_PAD: f32 = 24.0;

pub(super) const RADIUS: u8 = radius::CONTROL;

/// Space between the log's sides and the rows.
pub(super) const EDGE: f32 = space::XL;

pub(super) const AVATAR: f32 = size::AVATAR_SMALL;

/// From a row's left edge to its bubbles, own rows included: the avatar and its gap.
pub(super) const AVATAR_COLUMN: f32 = 50.0;

/// Room the message wrapper always leaves beside the widest bubble.
pub(super) const WRAPPER_SLACK: f32 = 88.0;

/// Space under a row: before the same sender's next row, before another sender's, and around
/// system lines. None before a separator, which brings its own.
pub(super) const GAP_SAME_SENDER: u8 = 4;

pub(super) const GAP_OTHER_SENDER: u8 = 8;

pub(super) const GAP_BLOCK: u8 = 16;

/// Text sizes, with the line heights the reference lays them out at.
pub(super) const BODY_SIZE: f32 = text::SUBTITLE;

pub(super) const BODY_LINE: f32 = 22.0;

/// A text of more lines than this is folded to [`COLLAPSED_LINES`] behind "Show more"; the gap
/// between the two keeps the fold from hiding just a line or two.
pub(super) const COLLAPSE_OVER: usize = 20;

pub(super) const COLLAPSED_LINES: usize = 15;

pub(super) const NAME_SIZE: f32 = text::SMALL;

pub(super) const NAME_LINE: f32 = 19.5;

/// Under the sender name.
pub(super) const NAME_GAP: f32 = 2.0;

pub(super) const TIME_SIZE: f32 = text::CAPTION;

/// Spaces before the time of a disappearing message, where the countdown circle is drawn.
pub(super) const TTL_MARK_PAD: &str = "\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}";

/// What a ttl line's pill adds around its text (the stopwatch, the link), kept off the text's
/// wrap width.
pub(super) const VANISH_PILL_EXTRA: f32 = 80.0;

pub(super) const TIME_LINE: f32 = 18.0;

/// Above the send time.
pub(super) const TIME_GAP: f32 = space::XS;

/// Date and time separators: a pill at least this wide, with this much room above and below.
/// Taller where enlarged text needs it, like the separator that holds it.
pub(super) fn pill_height() -> f32 {
    crate::theme::scaled(24.0)
}

pub(super) const PILL_MIN_WIDTH: f32 = 116.0;

pub(super) const PILL_TEXT: f32 = text::SMALL;

pub(super) const SEPARATOR_MARGIN: f32 = space::XL;

pub(super) fn separator() -> f32 {
    SEPARATOR_MARGIN + pill_height() + SEPARATOR_MARGIN
}

/// The react button and the reaction chip straddle the bubble's bottom edge, this far in from
/// its right side; this much room under the bubble keeps them off the next row.
pub(super) const REACT_SPACE: f32 = 12.0;

/// [`REACT_SPACE`] in touch mode under a row with reactions: a 44 pt target that starts where the
/// bubble's padding ends goes this far under the bubble.
pub(super) fn touch_react_space(pad: f32) -> f32 {
    size::TOUCH_TARGET - pad
}

/// A reply quote is at least this wide.
pub(super) const MIN_QUOTE_WIDTH: f32 = 120.0;

pub(super) const REACT_SIZE: f32 = 24.0;

pub(super) const REACT_INSET: f32 = 4.0;

pub(super) const CHIP_HEIGHT: f32 = 22.0;

/// The delivery-status pill under the newest own message.
pub(super) const STATUS_GAP: f32 = space::XS;

pub(super) const STATUS_HEIGHT: f32 = 22.0;

/// The round buttons beside a hovered bubble: their size, spacing, distance from the bubble and
/// from its bottom edge.
pub(super) const MENU_BUTTON: f32 = 24.0;

pub(super) const MENU_SPACING: f32 = space::XS;

pub(super) const MENU_OFFSET: f32 = space::M;

/// The row under a picture that holds its send time.
pub(super) const MEDIA_TIME: f32 = 26.0;

pub(super) const MAX_PICTURE: f32 = 320.0;

pub(super) const PICTURE_RADIUS: u8 = radius::CARD;

/// A caption under a picture: its side padding, the space above and below it, and the narrowest
/// it wraps at (a small picture still gets a readable line).
pub(super) const CAPTION_PAD_X: f32 = 12.0;

pub(super) const CAPTION_TOP: f32 = 7.0;

pub(super) const CAPTION_BOTTOM: f32 = 10.0;

pub(super) const CAPTION_MIN_WIDTH: f32 = 160.0;

pub(super) const STICKER: f32 = crate::sticker_view::MESSAGE_SIDE;

pub(crate) const FILE_CARD_WIDTH: f32 = 374.0;

pub(super) const FILE_CARD_HEIGHT: f32 = 48.0;

/// The narrowest text box of a text bubble.
pub(super) const MIN_TEXT_WIDTH: f32 = 40.0;

pub(super) const LOAD_OLDER_WITHIN: f32 = 300.0;

/// A new block, under a time separator, starts after this much silence (the reference's
/// `time_to_break_block_messages`).
pub(super) const BLOCK_BREAK_MS: i64 = 30 * 60 * 1000;

pub(super) const MAX_CACHED_HEIGHTS: usize = 20_000;

/// Time spent per frame measuring rows that are not visible yet.
pub(super) const MEASURE_BUDGET: Duration = Duration::from_millis(3);
