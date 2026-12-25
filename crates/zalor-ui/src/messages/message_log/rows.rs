//! The per-row data kept between frames: height keys, estimates and the geometry.

use super::blocks::live_poll_id;
use super::blocks::row_specs_with;
use super::blocks::widget_url;
use super::header::header_height;
use super::layout::Visual;
use super::metrics::AVATAR_COLUMN;
use super::metrics::BODY_LINE;
use super::metrics::CAPTION_BOTTOM;
use super::metrics::CAPTION_PAD_X;
use super::metrics::CAPTION_TOP;
use super::metrics::COLLAPSE_OVER;
use super::metrics::COLLAPSED_LINES;
use super::metrics::EDGE;
use super::metrics::MEDIA_TIME;
use super::metrics::NAME_GAP;
use super::metrics::NAME_LINE;
use super::metrics::REACT_SIZE;
use super::metrics::REACT_SPACE;
use super::metrics::STATUS_GAP;
use super::metrics::STATUS_HEIGHT;
use super::metrics::TIME_GAP;
use super::metrics::TIME_LINE;
use super::metrics::WRAPPER_SLACK;
use super::metrics::separator;
use super::metrics::touch_react_space;
use super::notice::MORE_BLOCK;
use super::notice::POLL_CARD_GAP;
use super::picture::picture_caption;
use crate::log_extras as extras;
use crate::log_geometry::Geometry;
use crate::look::Density;
use crate::message_parts as parts;
use crate::tokens::size;
use chrono::NaiveDate;
use chrono::NaiveDateTime;
use std::collections::HashMap;
use std::collections::HashSet;
use zalor_model::ConvId;
use zalor_model::DeliveryStatus;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::MessageWindow;
use zalor_model::group_tools::PollId;

/// Everything a row's height depends on besides its content (`uid`, `rev`).
#[expect(clippy::struct_excessive_bools, reason = "a flat, hashable cache key")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct HeightKey {
    pub(super) uid: u64,
    pub(super) rev: u64,
    /// 0: none, 1: day, 2: time.
    pub(super) separator: u8,
    pub(super) new_run: bool,
    pub(super) sender: bool,
    pub(super) avatar: bool,
    pub(super) time: bool,
    pub(super) status: bool,
    pub(super) album: u8,
    pub(super) hidden: bool,
    /// The space under the row ([`RowSpec::gap`]).
    pub(super) gap: u8,
    /// `f32::to_bits` of the rounded width.
    pub(super) width: u32,
    /// The group-tools revision for a live poll bubble (its size follows the board), else 0.
    pub(super) board: u64,
    /// The "new messages" divider sits above the row.
    pub(super) divider: bool,
    /// The characters of an album's caption (0: none).
    pub(super) album_caption: u16,
    /// A "View more" pill sits above the row ([`RowSpec::more`]).
    pub(super) more: bool,
    /// The pill that loads missing messages sits above the row ([`RowSpec::hole`]).
    pub(super) hole: Option<bool>,
    /// The poll card under a notice ([`RowSpec::card`]).
    pub(super) card: bool,
    /// [`RowSpec::touch`].
    pub(super) touch: bool,
    /// [`RowSpec::density`].
    pub(super) density: Density,
    /// [`RowSpec::expanded`].
    pub(super) expanded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Separator {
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
pub(super) struct RowSpec {
    pub(super) separator: Option<Separator>,
    /// First row of a block: same sender, same day, no pause of [`BLOCK_BREAK_MS`].
    pub(super) new_run: bool,
    /// The sender's name (groups, incoming, first of a block).
    pub(super) sender: bool,
    /// The sender's avatar beside the row (incoming, first of a block).
    pub(super) avatar: bool,
    /// The send time: the last row of a block.
    pub(super) time: bool,
    /// The delivery-status pill: the newest outgoing message.
    pub(super) status: bool,
    /// The first photo of an album: the number of photos (this and the next rows) its grid
    /// shows; 0 otherwise.
    pub(super) album: u8,
    /// A later photo of an album, drawn in the first one's grid: no height of its own.
    pub(super) hidden: bool,
    /// Points under the row before the next one: [`GAP_SAME_SENDER`], [`GAP_OTHER_SENDER`],
    /// [`GAP_BLOCK`], or 0 before a separator and after the newest row.
    pub(super) gap: u8,
    /// The "new messages" divider is drawn above the row ([`extras::DIVIDER_HEIGHT`]).
    pub(super) divider: bool,
    /// The first photo of an album: the characters of the caption under the grid (0: none).
    pub(super) album_caption: u16,
    /// The last of several vote notices on one poll folded together: a "View more" pill above
    /// it shows the others ([`fold_poll_events`]).
    pub(super) more: bool,
    /// The server may have messages between the row above and this one that are not loaded: a
    /// pill above the row loads them. `true` once it turned out to have none.
    pub(super) hole: Option<bool>,
    /// The newest message of this poll: the poll's card is drawn under its notice
    /// ([`latest_poll_messages`]).
    pub(super) card: Option<PollId>,
    /// Laid out for a finger ([`crate::input_mode::is_touch`]): rows with buttons in or under
    /// the bubble keep room for their 44 pt targets ([`taller_under_a_finger`]).
    pub(super) touch: bool,
    /// The user's message density.
    pub(super) density: Density,
    /// A long text the user unfolded ("Show more").
    pub(super) expanded: bool,
}

impl RowSpec {
    pub(super) fn key(&self, m: &Message, width: f32, board: u64) -> HeightKey {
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
            hole: self.hole,
            card: self.card.is_some(),
            touch: self.touch,
            density: self.density,
            expanded: self.expanded,
        }
    }
}

/// The open conversation's rows: what a frame needs per message, kept between frames.
pub(super) struct Rows {
    pub(super) conv: ConvId,
    /// [`MessageWindow::rev`] these rows were built from.
    pub(super) rev: u64,
    pub(super) group: bool,
    pub(super) width_bits: u32,
    /// The group-tools revision the poll bubbles were sized for.
    pub(super) board: u64,
    pub(super) touch: bool,
    pub(super) density: Density,
    /// The row id the "new messages" divider sits above.
    pub(super) divider: Option<u64>,
    /// [`zalor_model::State::verified_ranges`] the pills for missing messages were placed from.
    pub(super) ranges: Vec<(u64, u64)>,
    /// Height of the block above the first row ([`HEADER`] or [`INTRO_HEIGHT`]).
    pub(super) header: f32,
    /// The rows that start a day, for the sticky day pill.
    pub(super) day_starts: Vec<(usize, NaiveDate)>,
    pub(super) specs: Vec<RowSpec>,
    pub(super) uids: Vec<u64>,
    pub(super) keys: Vec<HeightKey>,
    /// Measured heights, or estimates where `measured` is false.
    pub(super) heights: Vec<f32>,
    pub(super) measured: Vec<bool>,
    /// Rows below this index have not been looked at by the background measuring yet; it
    /// counts down from the newest row.
    pub(super) unscanned: usize,
    pub(super) geometry: Geometry,
}

impl Rows {
    #[expect(clippy::too_many_arguments, reason = "what a row list is built from")]
    pub(super) fn build(
        conv: &ConvId,
        window: &MessageWindow,
        messages: &[&Message],
        group: bool,
        width: f32,
        board: u64,
        divider: Option<u64>,
        holes: &[(u64, bool)],
        ranges: Vec<(u64, u64)>,
        touch: bool,
        density: Density,
        plain: &dyn Fn(&Message) -> bool,
        expanded: &HashSet<u64>,
        cache: &HashMap<HeightKey, f32>,
    ) -> Self {
        let mut specs = row_specs_with(messages, group, divider, expanded);
        // A message that came in the clear into an encrypted chat always shows its time line,
        // which carries the mark.
        for (i, spec) in specs.iter_mut().enumerate() {
            let shown = &messages[i..(i + usize::from(spec.album).max(1)).min(messages.len())];
            spec.time |= shown.iter().any(|m| plain(m));
        }
        // A row drawn inside an album or a fold has no place of its own: the next one takes it.
        for (i, closed) in messages.iter().enumerate().filter_map(|(i, m)| {
            let hole = holes.iter().find(|h| h.0 == m.uid)?;
            Some((i, hole.1))
        }) {
            if let Some(spec) = specs[i..].iter_mut().find(|s| !s.hidden) {
                spec.hole = Some(closed);
            }
        }
        // Only rows that are taller under a finger take it, so the others keep their heights.
        for (spec, m) in specs.iter_mut().zip(messages) {
            spec.touch = touch && taller_under_a_finger(m, spec);
            spec.density = density;
            spec.expanded = expanded.contains(&m.uid);
        }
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
            touch,
            density,
            divider,
            ranges,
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

    #[expect(clippy::too_many_arguments, reason = "what a row list is built from")]
    pub(super) fn is_for(
        &self,
        conv: &ConvId,
        window: &MessageWindow,
        group: bool,
        width: f32,
        board: u64,
        divider: Option<u64>,
        ranges: &[(u64, u64)],
        touch: bool,
        density: Density,
    ) -> bool {
        self.density == density
            && self.touch == touch
            && self.divider == divider
            && self.ranges == ranges
            && self.conv == *conv
            && self.rev == window.rev()
            && self.group == group
            && self.width_bits == width.round().to_bits()
            && self.board == board
    }

    /// Records the measured height of `row`. Returns whether it differs from what the geometry
    /// used.
    pub(super) fn set_measured(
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

    pub(super) fn all_measured(&self) -> bool {
        self.unscanned == 0
    }
}

/// Whether the row of `m` has something under or in it that needs more room for a finger: the
/// reactions, the status pill of a failed message, a poll's buttons or a template card's.
fn taller_under_a_finger(m: &Message, spec: &RowSpec) -> bool {
    !m.reactions.is_empty()
        || matches!(m.status, DeliveryStatus::Failed { .. })
        || spec.card.is_some()
        || match &m.body {
            MessageBody::Poll(_) => true,
            MessageBody::Template(t) => !t.buttons.is_empty(),
            _ => false,
        }
}

/// The widest a bubble gets in a log `width` wide: the room right of the avatar column, less
/// the slack the message wrapper keeps (three quarters of the room on a narrow window).
pub(super) fn max_bubble_width(width: f32) -> f32 {
    let room = width - 2.0 * EDGE - AVATAR_COLUMN;
    // Enlarged words in a narrow window need nearly all of it: a few letters to a line are
    // worse than a bubble that does not show whose side it is on as clearly.
    let share = if crate::theme::text_scale() > 1.3 {
        0.92
    } else {
        0.75
    };
    (room - WRAPPER_SLACK).max(room * share).max(120.0)
}

/// Room between a bubble and what is under it, for the react button and the reaction chip that
/// straddle its bottom edge. In touch mode a row with reactions keeps their whole targets
/// ([`super::hover::react_target`]) off the next row. Compact bubbles keep it only where
/// something is there all the time: reactions, or the time row of `media`; the button of a
/// hovered bubble lies over the next row.
pub(super) fn react_room(m: &Message, spec: RowSpec, media: bool) -> f32 {
    let reacted = !m.reactions.is_empty();
    let roomy = spec.density == Density::Comfortable || media;
    if spec.touch && reacted {
        touch_react_space(spec.density.pad().y)
    } else if reacted || (roomy && (m.outgoing || spec.time)) {
        REACT_SPACE
    } else {
        0.0
    }
}

/// From a bubble's bottom edge to its status pill: under the reaction chip and the react button
/// (their targets in touch mode) that straddle that edge.
pub(super) fn status_top(m: &Message, spec: RowSpec) -> f32 {
    if m.server_id.is_none() {
        // Pending and failed sends take no reaction, so nothing straddles their edge.
        STATUS_GAP
    } else if spec.touch && !m.reactions.is_empty() {
        touch_react_space(spec.density.pad().y)
    } else {
        // Under the react button, which is taller than the chip.
        REACT_SIZE / 2.0 + STATUS_GAP / 2.0
    }
}

/// Room under a bubble: the status pill under the newest own message; else room for the react
/// button (own messages, rows without a time, rows with reactions) and, for media, the row with
/// the send time or failure line.
pub(super) fn below_height(m: &Message, spec: RowSpec, media: bool) -> f32 {
    if spec.status {
        // A finger taps a failed message's pill to send it again.
        let failed = spec.touch && matches!(m.status, DeliveryStatus::Failed { .. });
        let height = if failed {
            size::TOUCH_TARGET
        } else {
            STATUS_HEIGHT
        };
        return status_top(m, spec) + height;
    }
    let time = if media && spec.time { MEDIA_TIME } else { 0.0 };
    react_room(m, spec, media) + time
}

/// The lines a text of `lines` takes: folded when it is long, and then with the "Show more" or
/// "Show less" line.
#[expect(clippy::cast_precision_loss, reason = "a handful of lines")]
fn folded_lines(lines: f32, expanded: bool) -> f32 {
    if lines <= COLLAPSE_OVER as f32 {
        lines
    } else if expanded {
        lines + 1.0
    } else {
        COLLAPSED_LINES as f32 + 1.0
    }
}

/// A height for a row that has not been laid out yet: close enough that measuring it later
/// moves things little. Pictures and files have their exact size already.
#[expect(clippy::cast_precision_loss, reason = "character counts are small")]
pub(super) fn estimate_height(m: &Message, spec: RowSpec, width: f32) -> f32 {
    let max_bubble = max_bubble_width(width);
    let pad = spec.density.pad();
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
            let per_line = ((max_bubble - 2.0 * pad.x) / 7.5).max(1.0);
            let lines = (chars as f32 / per_line).ceil().max(1.0) + breaks as f32;
            folded_lines(lines, spec.expanded) * BODY_LINE + 2.0 * pad.y
        }
        // Cards are sized by their content; a typical link or contact card.
        Visual::Card { .. } => {
            let words = match &m.body {
                MessageBody::Link(l) if !l.text.is_empty() => {
                    let per_line = ((max_bubble - 2.0 * pad.x) / 7.5).max(1.0);
                    let lines = (l.text.chars().count() as f32 / per_line).ceil()
                        + l.text.matches('\n').count() as f32;
                    folded_lines(lines, spec.expanded) * BODY_LINE + TIME_GAP
                }
                _ => 0.0,
            };
            words + 72.0 + 2.0 * pad.y
        }
        Visual::File { size } => size.y + 2.0 * pad.y,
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
        h += separator();
    }
    if spec.divider {
        h += extras::DIVIDER_HEIGHT;
    }
    if spec.more || spec.hole.is_some() {
        h += MORE_BLOCK;
    }
    if spec.card.is_some() && visual == Visual::Notice {
        // A typical poll card: question, settings, voters, three options and the button.
        h += POLL_CARD_GAP + 250.0;
    }
    h
}

/// The messages a row draws: its own, and for an album the photos its grid shows.
pub(super) fn row_group<'a, 'b>(
    messages: &'a [&'b Message],
    row: usize,
    spec: RowSpec,
) -> &'a [&'b Message] {
    let album = usize::from(spec.album).max(1);
    &messages[row..(row + album).min(messages.len())]
}
