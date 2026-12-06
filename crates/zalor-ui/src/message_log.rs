//! `MessageLog`: the virtualised, bottom-pinned message list (docs/stage2-ui.md §3), styled after
//! docs/ui-reference.md §2 S3/S4.
//!
//! - Built on `ScrollArea::vertical().stick_to_bottom(true).show_viewport(..)`; only rows that
//!   intersect the viewport are laid out and painted. The view follows new messages only while it
//!   is at the bottom (or the new message is the user's own).
//! - Row heights are cached by [`HeightKey`] and summed into a [`Geometry`]. Each row's height
//!   includes the space above it (6 px inside a sender run, 16 px at a new run), so the geometry
//!   gap is zero. The per-row data ([`Rows`]) is rebuilt only when the conversation's messages or
//!   the log's width change, so an idle frame does no work per message.
//! - Rows are measured lazily: newest first, within a time budget per frame, and always the
//!   visible ones; the rest use an estimate until then. Opening a long history or resizing the
//!   window therefore never lays out thousands of rows in one frame.
//! - When older history is prepended, the row at the top of the viewport is kept in place
//!   ([`Anchor`]), so the view does not jump.
//! - Day separators, and time separators after a long pause, as pills.
//! - Incoming runs get the sender's avatar beside the first bubble and, in groups, the sender's
//!   name inside it. The time shows once per cluster, on its last bubble; the newest outgoing
//!   message gets a delivery-status pill.
//! - Reactions ([`crate::reactions`]) are a chip on the bubble's bottom-right corner (a click
//!   lists who reacted); hovering a bubble shows the react button with its palette, and the
//!   right-click menu offers the palette, Pin/Unpin and Copy.
//! - [`MessageLog::jump_to`] scrolls to a message and highlights it (pinned messages).
//! - Links in text are clickable.
//! - Asks for older history when the viewport nears the top.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{NaiveDate, NaiveDateTime};
use egui::text::LayoutJob;
use egui::{
    Align2, Color32, CornerRadius, FontId, Galley, Pos2, Rect, ScrollArea, Sense, Stroke,
    TextFormat, Ui, Vec2, vec2,
};
use zalor_model::group_tools::PollId;
use zalor_model::{
    AttachmentKind, ConvId, DeliveryStatus, LocalId, Message, MessageBody, MessageWindow, State,
};

use crate::group_tools::cards::{self, PollAction};
use crate::log_geometry::{Anchor, Geometry};
use crate::message_parts::{self as parts, CardLayout, QUOTE_GAP, QUOTE_HEIGHT};
use crate::reactions::{self, Pick};
use crate::theme::{self, Palette};
use crate::{avatar, icons, media, time_fmt};

/// What the user asked for while the log was shown.
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// Pin (`true`) or unpin the message with this row id.
    SetPinned {
        uid: u64,
        pin: bool,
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
    /// Reply to the message with this row id (the composer shows a quote chip).
    Reply(u64),
    /// A vote, unvote or "details" on a poll bubble (`group_tools::cards::poll_widget`).
    Poll {
        poll: PollId,
        action: PollAction,
    },
}

const HEADER: f32 = 32.0;
/// Space under the newest row, so it does not touch the composer.
const BOTTOM_PAD: f32 = 20.0;
const PAD: Vec2 = vec2(12.0, 10.0);
const RADIUS: u8 = 8;
/// Space between the log's sides and the bubbles.
const EDGE: f32 = 12.0;
const AVATAR: f32 = 40.0;
/// Avatar plus its gap to the bubble.
const AVATAR_COLUMN: f32 = AVATAR + 8.0;
const GAP_IN_RUN: f32 = 6.0;
const GAP_NEW_RUN: f32 = 16.0;
const PILL_HEIGHT: f32 = 22.0;
/// A separator pill and the space under it.
const SEPARATOR: f32 = PILL_HEIGHT + 12.0;
const CHIP_HEIGHT: f32 = 20.0;
const STATUS_HEIGHT: f32 = 18.0;
const LIKE_SIZE: f32 = 24.0;
const MAX_PICTURE: f32 = 320.0;
const MEDIA_PAD: f32 = 4.0;
/// A caption under a picture: the room left of its text, the gap above it, and the narrowest it
/// wraps at (a small picture still gets a readable line).
const CAPTION_INSET: f32 = 6.0;
const CAPTION_GAP: f32 = 4.0;
const CAPTION_MIN_WIDTH: f32 = 160.0;
const STICKER: f32 = 120.0;
const FILE_CARD_WIDTH: f32 = 300.0;
const FILE_CARD_HEIGHT: f32 = 44.0;
const LOAD_OLDER_WITHIN: f32 = 300.0;
/// A new sender run starts after this many milliseconds of silence.
const RUN_BREAK_MS: i64 = 5 * 60 * 1000;
/// A time separator is drawn after this much silence within a day.
const TIME_SEPARATOR_MS: i64 = 60 * 60 * 1000;
const MAX_CACHED_HEIGHTS: usize = 20_000;
/// Time spent per frame measuring rows that are not visible yet.
const MEASURE_BUDGET: Duration = Duration::from_millis(3);
/// The widest a bubble gets, for a comfortable line length on wide windows.
const MAX_BUBBLE: f32 = 680.0;
/// Below this much room, bubbles may take a larger share of it.
const NARROW_ROOM: f32 = 480.0;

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
    /// `f32::to_bits` of the rounded width.
    width: u32,
    /// The group-tools revision for a live poll bubble (its size follows the board), else 0.
    board: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Separator {
    Day(NaiveDate),
    /// A long pause within a day.
    Time(NaiveDateTime),
}

/// Per-row decisions that depend on the neighbours.
#[expect(clippy::struct_excessive_bools, reason = "independent per-row flags")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowSpec {
    separator: Option<Separator>,
    /// First row of a sender run (same sender, same day, < 5 min apart).
    new_run: bool,
    /// The sender's name inside the bubble (groups, incoming, first of a run).
    sender: bool,
    /// The sender's avatar beside the bubble (incoming, first of a run).
    avatar: bool,
    /// The time inside the bubble: the last row of a run.
    time: bool,
    /// The delivery-status pill: the newest outgoing message.
    status: bool,
    /// The first photo of an album: the number of photos (this and the next rows) its grid
    /// shows; 0 otherwise.
    album: u8,
    /// A later photo of an album, drawn in the first one's grid: no height of its own.
    hidden: bool,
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
            },
            new_run: self.new_run,
            sender: self.sender,
            avatar: self.avatar,
            time: self.time,
            status: self.status,
            album: self.album,
            hidden: self.hidden,
            width: width.round().to_bits(),
            board: if live_poll_id(&m.body).is_some() {
                board
            } else {
                0
            },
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
        let media_max = (max_bubble - 2.0 * MEDIA_PAD).min(MAX_PICTURE);
        match body {
            MessageBody::Attachment(_) if spec.album > 1 => Self::Album {
                size: parts::album_size(usize::from(spec.album), max_bubble - 2.0 * MEDIA_PAD),
            },
            MessageBody::Attachment(a) => match a.kind {
                AttachmentKind::Image { width, height } | AttachmentKind::Gif { width, height } => {
                    Self::Picture {
                        size: fit_picture(width, height, media_max),
                        sticker: false,
                    }
                }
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

    fn pad(self) -> Vec2 {
        match self {
            Self::Text | Self::File { .. } | Self::Card { .. } => PAD,
            Self::Picture { .. } | Self::Album { .. } | Self::Video { .. } => {
                Vec2::splat(MEDIA_PAD)
            }
            Self::Notice | Self::Hidden => Vec2::ZERO,
        }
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

struct RowLayout {
    top_gap: f32,
    visual: Visual,
    pad: Vec2,
    separator: Option<Arc<Galley>>,
    sender: Option<Arc<Galley>>,
    body: Arc<Galley>,
    /// Character ranges of links in `body`, with their URLs.
    links: Vec<(Range<usize>, String)>,
    meta: Option<Arc<Galley>>,
    /// The reaction chip's width.
    reactions: Option<f32>,
    status: Option<Arc<Galley>>,
    /// The card of a [`Visual::Card`] body.
    card: Option<CardLayout>,
    /// A reply quote block above the body.
    quote: bool,
    /// `body` is the caption of a photo or video, drawn under the picture.
    caption: bool,
    /// A created poll drawn live from the group board ([`cards::poll_widget`]) in the
    /// [`Visual::Card`] area instead of the static card.
    live_poll: Option<PollId>,
    bubble: Vec2,
}

impl RowLayout {
    fn height(&self) -> f32 {
        if self.visual == Visual::Hidden {
            return 0.0;
        }
        let mut h = self.top_gap + self.bubble.y;
        if self.separator.is_some() {
            h += SEPARATOR;
        }
        if self.reactions.is_some() {
            h += CHIP_HEIGHT / 2.0 + 2.0;
        }
        if self.status.is_some() {
            h += 4.0 + STATUS_HEIGHT;
        }
        h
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
    fn build(
        conv: &ConvId,
        window: &MessageWindow,
        messages: &[&Message],
        group: bool,
        width: f32,
        board: u64,
        cache: &HashMap<HeightKey, f32>,
    ) -> Self {
        let specs = row_specs(messages, group);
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
        let geometry = Geometry::new(HEADER, heights.iter().copied(), 0.0);
        Self {
            conv: conv.clone(),
            rev: window.rev(),
            group,
            width_bits: width.round().to_bits(),
            board,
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
    ) -> bool {
        self.conv == *conv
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
}

/// What the last [`MessageLog::show`] painted.
#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FrameInfo {
    pub offset: f32,
    pub max_offset: f32,
    /// Uids of the painted rows, top to bottom.
    pub painted: Vec<u64>,
}

#[derive(Default)]
pub struct MessageLog {
    heights: HashMap<HeightKey, f32>,
    rows: Option<Rows>,
    /// Per conversation, so switching back keeps the place.
    views: HashMap<ConvId, View>,
    /// What the last frame painted, for tests.
    #[cfg(test)]
    pub(crate) frame: FrameInfo,
    /// The newest row's uid when the log was last shown, to notice a message just sent.
    newest: Option<(ConvId, u64)>,
    /// A row to scroll to on the next frame ([`MessageLog::jump_to`]).
    jump: Option<u64>,
    /// The row jumped to and when (seconds, egui time), highlighted for [`FLASH_SECS`].
    flash: Option<(u64, f64)>,
}

/// How long a row jumped to stays highlighted.
const FLASH_SECS: f64 = 2.0;

impl MessageLog {
    /// Scrolls to the message with row id `uid` on the next frame and highlights it briefly.
    pub fn jump_to(&mut self, uid: u64) {
        self.jump = Some(uid);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one frame of the log: rows, scrolling, jumps and measuring"
    )]
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<LogAction> {
        let mut actions = Vec::new();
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

        if self.heights.len() > MAX_CACHED_HEIGHTS {
            self.heights.clear();
        }
        let board = state.group_tools().rev();
        if !self
            .rows
            .as_ref()
            .is_some_and(|r| r.is_for(conv, window, is_group, width, board))
        {
            self.rows = Some(Rows::build(
                conv,
                window,
                &messages,
                is_group,
                width,
                board,
                &self.heights,
            ));
        }
        let Some(rows) = self.rows.as_mut() else {
            return actions;
        };
        let viewport_height = ui.available_height();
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
        changed |= measure_some(ui, state, &messages, rows, &mut self.heights, width);
        if changed {
            rows.geometry = Geometry::new(HEADER, rows.heights.iter().copied(), 0.0);
        }
        if !rows.all_measured() {
            // Keep measuring in the following frames.
            ui.ctx().request_repaint();
        }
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
        });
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
        } else if sent || (!geometry.is_empty() && (!view.placed || view.at_bottom)) {
            area = area.vertical_scroll_offset(bottom);
        } else if let Some(anchor) = &view.anchor
            && let Some(offset) = anchor.correction(geometry, &rows.uids)
        {
            area = area.vertical_scroll_offset(offset);
        }
        let settled = view.placed;
        let now = ui.input(|i| i.time);
        let flash = self
            .flash
            .filter(|(_, at)| now - at < FLASH_SECS)
            .map(|(uid, at)| (uid, 1.0 - ((now - at) / FLASH_SECS) as f32));
        if flash.is_some() {
            ui.ctx().request_repaint();
        } else {
            self.flash = None;
        }

        // Visible rows measured while painting; applied after the anchor is taken from the
        // geometry this frame was painted with.
        let mut measured_now = Vec::new();
        #[cfg(test)]
        let mut painted = Vec::new();
        let output = area.show_viewport(ui, |ui, viewport| {
            ui.set_min_size(vec2(width, content_height));
            let origin = ui.max_rect().min;
            paint_header(ui, window, Rect::from_min_size(origin, vec2(width, HEADER)));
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
                let layout = layout_row(ui, state, m, rows.specs[row], width);
                if !rows.measured[row] {
                    measured_now.push((row, layout.height()));
                }
                let album = usize::from(rows.specs[row].album).max(1);
                let group = &messages[row..(row + album).min(messages.len())];
                actions.extend(paint_row(
                    ui,
                    state,
                    conv,
                    group,
                    rows.specs[row],
                    &layout,
                    rect,
                ));
            }
        });

        let offset = output.state.clamped_offset().y;
        let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
        let view = self.views.entry(conv.clone()).or_default();
        view.at_bottom = offset >= max_offset - 1.0;
        view.anchor = Anchor::take(geometry, &rows.uids, offset);
        view.placed |= !geometry.is_empty();
        #[cfg(test)]
        {
            self.frame = FrameInfo {
                offset,
                max_offset,
                painted,
            };
        }
        // Do not page before this conversation has been shown for a frame: the area may not
        // have settled at the bottom yet (`settled`).
        let mut changed = false;
        for (row, height) in measured_now {
            changed |= rows.set_measured(row, height, &mut self.heights);
        }
        if changed {
            rows.geometry = Geometry::new(HEADER, rows.heights.iter().copied(), 0.0);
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
            let h = layout_row(ui, state, messages[row], rows.specs[row], width).height();
            changed |= rows.set_measured(row, h, cache);
        }
        covered += rows.heights[row];
    }
    changed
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
            let height = layout_row(ui, state, messages[row], rows.specs[row], width).height();
            changed |= rows.set_measured(row, height, cache);
        }
        rows.unscanned = row;
    }
    changed
}

/// The widest a bubble gets in a log `width` wide, with `column` taken by the avatar: three
/// quarters of the room (more on a phone-sized window), at most [`MAX_BUBBLE`].
fn max_bubble_width(width: f32, column: f32) -> f32 {
    let room = width - 2.0 * EDGE - column;
    let share = if room < NARROW_ROOM { 0.88 } else { 0.75 };
    (room * share).clamp(120.0, MAX_BUBBLE)
}

/// A height for a row that has not been laid out yet: close enough that measuring it later
/// moves things little. Pictures and files have their exact size already.
#[expect(clippy::cast_precision_loss, reason = "character counts are small")]
fn estimate_height(m: &Message, spec: RowSpec, width: f32) -> f32 {
    let column = if m.outgoing { 0.0 } else { AVATAR_COLUMN };
    let max_bubble = max_bubble_width(width, column);
    let visual = Visual::of(&m.body, spec, max_bubble);
    let pad = visual.pad();
    let mut inner = match visual {
        Visual::Hidden => return 0.0,
        Visual::Notice => 20.0,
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
            lines * 20.0
        }
        // Cards are sized by their content; a typical link or contact card.
        Visual::Card { .. } => 72.0,
        Visual::Picture { size, .. }
        | Visual::Album { size }
        | Visual::Video { size }
        | Visual::File { size } => size.y,
    };
    if matches!(
        visual,
        Visual::Picture { sticker: false, .. } | Visual::Video { .. }
    ) && picture_caption(&m.body).is_some()
    {
        inner += 4.0 + 20.0;
    }
    if spec.sender {
        inner += 17.0 + 4.0;
    }
    if spec.time || matches!(m.status, DeliveryStatus::Failed { .. }) {
        inner += 15.0 + 4.0;
    }
    let mut bubble = inner + 2.0 * pad.y;
    if spec.avatar {
        bubble = bubble.max(AVATAR);
    }
    let mut h = bubble
        + if spec.new_run {
            GAP_NEW_RUN
        } else {
            GAP_IN_RUN
        };
    if spec.separator.is_some() {
        h += SEPARATOR;
    }
    if !m.reactions.is_empty() {
        h += CHIP_HEIGHT / 2.0 + 2.0;
    }
    if spec.status {
        h += 4.0 + STATUS_HEIGHT;
    }
    h
}

fn row_specs(messages: &[&Message], is_group: bool) -> Vec<RowSpec> {
    let mut specs: Vec<RowSpec> = Vec::with_capacity(messages.len());
    let mut prev: Option<(&Message, Option<NaiveDate>)> = None;
    let mut clock = time_fmt::LocalClock::default();
    for m in messages {
        let date = clock.date(m.ts);
        let new_day = prev.is_none_or(|(_, d)| d != date);
        let pause = prev.map_or(0, |(p, _)| m.ts.millis() - p.ts.millis());
        let separator = if new_day {
            date.map(Separator::Day)
        } else if pause > TIME_SEPARATOR_MS {
            clock.naive(m.ts).map(Separator::Time)
        } else {
            None
        };
        let notice = m.body.is_notice();
        // System lines stand alone: they end the run before them and start a new one after.
        let new_run = new_day
            || separator.is_some()
            || pause > RUN_BREAK_MS
            || notice
            || prev.is_none_or(|(p, _)| {
                p.sender != m.sender || p.outgoing != m.outgoing || p.body.is_notice()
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
        });
        prev = Some((m, date));
    }
    // The time shows on the last row of each run.
    for i in 1..specs.len() {
        if !specs[i].new_run {
            specs[i - 1].time = false;
        }
    }
    group_albums(messages, &mut specs);
    if let Some(mut i) = messages.iter().rposition(|m| m.outgoing)
        && !matches!(messages[i].status, DeliveryStatus::Failed { .. })
        && !matches!(messages[i].body, MessageBody::Call(_))
    {
        // A later album photo shows its status on the album.
        while i > 0 && specs[i].hidden {
            i -= 1;
        }
        specs[i].status = true;
    }
    specs
}

/// Consecutive photos of one album from one sender become one grid: the first row draws it
/// (`album` = the count), the others are hidden. The grid shows the time if its last photo did.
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
            specs[i].time = specs[end - 1].time;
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
        MessageBody::Call(c) => (format!("{} {}", icons::PHONE, c.describe()), false),
        MessageBody::Recalled => (zalor_model::RECALLED_TEXT.to_owned(), true),
        MessageBody::Unsupported { msg_type } => (zalor_model::unsupported_text(msg_type), true),
        other => (other.preview_text(), false),
    }
}

pub(crate) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes;
    let mut unit = 0;
    while value >= 1024 * 10 && unit < UNITS.len() - 1 {
        value /= 1024;
        unit += 1;
    }
    format!("{value} {}", UNITS[unit])
}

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

/// The body as a layout job, with links in the accent colour and underlined. Returns the job and
/// the links' character ranges.
fn body_job(text: &str, p: &Palette, max_width: f32) -> (LayoutJob, Vec<(Range<usize>, String)>) {
    let normal = text_format(theme::regular(15.0), p.text);
    let link = TextFormat {
        color: p.primary,
        underline: Stroke::new(1.0, p.primary),
        ..normal.clone()
    };
    let mut job = LayoutJob::default();
    let mut links = Vec::new();
    let mut at = 0;
    for range in find_links(text) {
        crate::emoji_art::append(&mut job, &text[at..range.start], 0.0, &normal);
        job.append(&text[range.clone()], 0.0, link.clone());
        let chars_before = text[..range.start].chars().count();
        let chars = text[range.clone()].chars().count();
        links.push((
            chars_before..chars_before + chars,
            link_url(&text[range.clone()]),
        ));
        at = range.end;
    }
    crate::emoji_art::append(&mut job, &text[at..], 0.0, &normal);
    job.wrap.max_width = max_width;
    (job, links)
}

#[expect(
    clippy::too_many_lines,
    reason = "measures every part of a row in one place"
)]
fn layout_row(ui: &Ui, state: &State, m: &Message, spec: RowSpec, width: f32) -> RowLayout {
    let painter = ui.painter();
    let p = theme::palette(ui);
    let column = if m.outgoing { 0.0 } else { AVATAR_COLUMN };
    let max_bubble = max_bubble_width(width, column);
    let inner_max = max_bubble - 2.0 * PAD.x;

    let separator = spec.separator.map(|sep| {
        let today = time_fmt::local_date(time_fmt::now());
        let label = match (sep, today) {
            (Separator::Day(date), Some(today)) => time_fmt::day_label(date, today),
            (Separator::Day(date), None) => date.format("%d/%m/%Y").to_string(),
            (Separator::Time(at), Some(today)) => time_fmt::time_separator(at, today),
            (Separator::Time(at), None) => at.format("%H:%M %d/%m/%Y").to_string(),
        };
        painter.layout_no_wrap(label, theme::regular(12.0), p.day_pill_text)
    });
    let sender = spec.sender.then(|| {
        let mut job = LayoutJob::simple_singleline(
            state.display_name(&m.sender).to_owned(),
            theme::regular(13.0),
            p.text_secondary,
        );
        job.wrap.max_width = inner_max;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        painter.layout_job(job)
    });
    let mut visual = Visual::of(&m.body, spec, max_bubble);
    let pad = visual.pad();
    let (body, links) = match (visual, &m.body) {
        (Visual::Notice, body) => (
            parts::notice_galley(
                painter,
                p,
                parts::notice_text(body).unwrap_or_default(),
                width,
            ),
            Vec::new(),
        ),
        // Text bodies, plain or formatted: styles, mentions, links and emoticons, drawn by the
        // composer's renderer (composer::styled) so sent and received text look the same.
        (Visual::Text, body)
            if let Some((job, links)) = crate::composer::styled::message_job(
                body,
                p,
                ui.visuals().dark_mode,
                inner_max,
            ) =>
        {
            (painter.layout_job(job), links)
        }
        (Visual::Text, body) => {
            let (text, muted) = body_text(body);
            if muted {
                (
                    painter.layout_job(parts::muted_job(&text, p, inner_max)),
                    Vec::new(),
                )
            } else {
                let (job, links) = body_job(&text, p, inner_max);
                (painter.layout_job(job), links)
            }
        }
        // A photo's or video's caption, under the picture and as wide as it.
        (
            Visual::Picture {
                size,
                sticker: false,
            }
            | Visual::Video { size },
            body,
        ) if let Some(text) = picture_caption(body) => {
            let (job, links) = body_job(
                text,
                p,
                (size.x.max(CAPTION_MIN_WIDTH) - 2.0 * CAPTION_INSET).min(inner_max),
            );
            (painter.layout_job(job), links)
        }
        _ => (painter.layout_job(LayoutJob::default()), Vec::new()),
    };
    let caption = matches!(
        visual,
        Visual::Picture { sticker: false, .. } | Visual::Video { .. }
    ) && picture_caption(&m.body).is_some();
    // A poll the group board has is drawn live (votes, results); otherwise the static card.
    let live = live_poll_id(&m.body).and_then(|id| state.group_tools().find_poll(id));
    let live_poll = live.map(|poll| poll.id);
    let card = if let Some(poll) = live {
        let w = parts::card_width(inner_max);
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
    let quote = visual == Visual::Text && parts::quote_of(&m.body).is_some();
    if matches!(visual, Visual::Notice | Visual::Hidden) {
        let bubble = if visual == Visual::Notice {
            body.size() + vec2(20.0, 8.0)
        } else {
            Vec2::ZERO
        };
        return RowLayout {
            top_gap: GAP_NEW_RUN,
            visual,
            pad,
            separator,
            sender: None,
            body,
            links,
            meta: None,
            reactions: None,
            status: None,
            card: None,
            quote: false,
            caption: false,
            live_poll: None,
            bubble,
        };
    }
    let meta = if let DeliveryStatus::Failed { .. } = m.status {
        Some(painter.layout(
            format!("{} Not sent · Retry", icons::WARNING_CIRCLE),
            theme::regular(12.0),
            p.error,
            inner_max,
        ))
    } else {
        spec.time.then(|| {
            painter.layout_no_wrap(
                time_fmt::clock(m.ts),
                theme::regular(12.0),
                p.text_secondary,
            )
        })
    };
    let reactions = reactions::chip_width(ui, &m.reactions);
    let status = if spec.status {
        crate::presence::status_label(state, m)
            .map(|text| painter.layout_no_wrap(text, theme::regular(11.0), p.day_pill_text))
    } else {
        None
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
        inner.x = inner.x.max(body.size().x + 2.0 * CAPTION_INSET);
        inner.y += CAPTION_GAP + body.size().y;
    }
    if quote {
        inner.x = inner.x.max(inner_max.min(260.0));
        inner.y += QUOTE_HEIGHT + QUOTE_GAP;
    }
    if let Some(s) = &sender {
        inner.x = inner.x.max(s.size().x);
        inner.y += s.size().y + 4.0;
    }
    if let Some(meta) = &meta {
        inner.x = inner.x.max(meta.size().x);
        inner.y += meta.size().y + 4.0;
    }
    if let Some(chip) = reactions {
        // Leave room for the chip under the text's right end.
        inner.x = inner.x.max(chip);
    }
    let mut bubble = inner + 2.0 * pad;
    if spec.avatar {
        bubble.y = bubble.y.max(AVATAR);
    }
    RowLayout {
        top_gap: if spec.new_run {
            GAP_NEW_RUN
        } else {
            GAP_IN_RUN
        },
        visual,
        pad,
        separator,
        sender,
        body,
        links,
        meta,
        reactions,
        status,
        card,
        quote,
        caption,
        live_poll,
        bubble,
    }
}

fn paint_header(ui: &Ui, window: &MessageWindow, rect: Rect) {
    let text = if let Some(notice) = window.notice() {
        notice
    } else if window.is_loading_older() {
        "Loading older messages…"
    } else if window.has_older() {
        ""
    } else {
        "Beginning of conversation"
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

/// A pill of `height` centred on `center`.
fn paint_pill(ui: &Ui, galley: &Arc<Galley>, center: Pos2, height: f32, fill: Color32) -> Rect {
    let size = vec2(galley.size().x + 2.0 * 10.0, height);
    let pill = Rect::from_center_size(center, size);
    ui.painter()
        .rect_filled(pill, CornerRadius::from(height / 2.0), fill);
    ui.painter().galley(
        pill.center() - galley.size() / 2.0,
        galley.clone(),
        Color32::PLACEHOLDER,
    );
    pill
}

/// Paints the row of `group[0]`; `group` is the row's message and, for an album, the rows its
/// grid shows.
fn paint_row(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    group: &[&Message],
    spec: RowSpec,
    layout: &RowLayout,
    rect: Rect,
) -> Vec<LogAction> {
    let m = group[0];
    let p = theme::palette(ui);
    let painter = ui.painter();
    let mut y = rect.min.y + layout.top_gap;
    if let Some(sep) = &layout.separator {
        paint_pill(
            ui,
            sep,
            Pos2::new(rect.center().x, y + PILL_HEIGHT / 2.0),
            PILL_HEIGHT,
            p.day_pill,
        );
        y += SEPARATOR;
    }
    match layout.visual {
        Visual::Hidden => return Vec::new(),
        Visual::Notice => {
            let pill = Rect::from_center_size(
                Pos2::new(rect.center().x, y + layout.bubble.y / 2.0),
                layout.bubble,
            );
            painter.rect_filled(pill, CornerRadius::same(10), p.day_pill);
            painter.galley(
                pill.center() - layout.body.size() / 2.0,
                layout.body.clone(),
                Color32::PLACEHOLDER,
            );
            return Vec::new();
        }
        _ => {}
    }

    let x = if m.outgoing {
        rect.max.x - EDGE - layout.bubble.x
    } else {
        rect.min.x + EDGE + AVATAR_COLUMN
    };
    if spec.avatar {
        let center = Pos2::new(rect.min.x + EDGE + AVATAR / 2.0, y + AVATAR / 2.0);
        avatar::show(
            ui,
            state,
            center,
            AVATAR,
            (state.display_name(&m.sender), m.sender.as_str()),
            state
                .profile(&m.sender)
                .and_then(|p| p.avatar_url.as_deref()),
        );
    }

    let bubble = Rect::from_min_size(Pos2::new(x, y), layout.bubble);
    let (fill, border) = if m.outgoing {
        (p.bubble_own, p.bubble_own_border)
    } else {
        (p.bubble_other, p.bubble_other_border)
    };
    // Stickers float without a bubble.
    if !matches!(layout.visual, Visual::Picture { sticker: true, .. }) {
        painter.rect(
            bubble,
            CornerRadius::same(RADIUS),
            fill,
            border.map_or(Stroke::NONE, |c| Stroke::new(1.0, c)),
            egui::StrokeKind::Inside,
        );
    }
    let response = ui.interact(
        bubble,
        ui.scope_id().with(("bubble", m.uid)),
        Sense::click(),
    );
    let mut actions = paint_bubble_text(ui, state, group, layout, bubble, &response);
    actions.extend(paint_below(ui, state, m, layout, bubble));
    actions.extend(hover_actions(ui, state, conv, m, bubble, &response));
    actions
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
    cards::poll_widget(&mut child, poll, time_fmt::now())
        .map(|action| LogAction::Poll { poll: id, action })
}

/// The sender name, body (text with clickable links, a picture or a file card) and time or retry
/// line inside `bubble`.
fn paint_bubble_text(
    ui: &Ui,
    state: &State,
    group: &[&Message],
    layout: &RowLayout,
    bubble: Rect,
    response: &egui::Response,
) -> Vec<LogAction> {
    let m = group[0];
    let painter = ui.painter();
    let pad = layout.pad;
    let mut actions = Vec::new();
    let mut text_y = bubble.min.y + pad.y;
    if let Some(sender) = &layout.sender {
        painter.galley(
            Pos2::new(bubble.min.x + pad.x.max(8.0), text_y),
            sender.clone(),
            Color32::PLACEHOLDER,
        );
        text_y += sender.size().y + 4.0;
    }
    if layout.quote
        && let Some(quote) = parts::quote_of(&m.body)
    {
        let rect = Rect::from_min_size(
            Pos2::new(bubble.min.x + pad.x, text_y),
            vec2(bubble.width() - 2.0 * pad.x, QUOTE_HEIGHT),
        );
        parts::paint_quote(ui, state, quote, rect);
        text_y += QUOTE_HEIGHT + QUOTE_GAP;
    }
    let body_pos = Pos2::new(bubble.min.x + pad.x, text_y);
    match layout.visual {
        Visual::Text => {
            painter.galley(body_pos, layout.body.clone(), Color32::PLACEHOLDER);
            crate::emoji_art::paint(painter, &layout.body, body_pos, theme::palette(ui).text);
            text_y += layout.body.size().y + 4.0;
            open_links(ui, layout, body_pos, response);
        }
        Visual::Picture { size, .. } => {
            paint_picture(ui, state, m, Rect::from_min_size(body_pos, size), response);
            text_y += size.y + 4.0;
            text_y += paint_caption(ui, layout, body_pos + vec2(0.0, size.y), response);
        }
        Visual::Album { size } => {
            parts::paint_album(ui, state, group, Rect::from_min_size(body_pos, size), m.uid);
            text_y += size.y + 4.0;
        }
        Visual::Video { size } => {
            let rect = Rect::from_min_size(body_pos, size);
            actions.extend(parts::paint_video(ui, state, m, rect, response));
            text_y += size.y + 4.0;
            text_y += paint_caption(ui, layout, body_pos + vec2(0.0, size.y), response);
        }
        Visual::File { size } => {
            actions.extend(paint_file_card(
                ui,
                state,
                m,
                Rect::from_min_size(body_pos, size),
                response,
            ));
            text_y += size.y + 4.0;
        }
        Visual::Card { size } => {
            let rect = Rect::from_min_size(body_pos, size);
            if let Some(id) = layout.live_poll
                && let Some(poll) = state.group_tools().find_poll(id)
            {
                actions.extend(paint_live_poll(ui, m, poll, rect));
            } else if let Some(card) = &layout.card {
                parts::paint_card(ui, state, card, rect, response);
            }
            text_y += size.y + 4.0;
        }
        Visual::Notice | Visual::Hidden => {}
    }

    if let Some(meta) = &layout.meta {
        let meta_pos = Pos2::new(bubble.min.x + pad.x.max(8.0), text_y);
        painter.galley(meta_pos, meta.clone(), Color32::PLACEHOLDER);
        if let (DeliveryStatus::Failed { reason }, Some(local_id)) = (&m.status, m.local_id) {
            let retry = ui
                .interact(
                    Rect::from_min_size(meta_pos, meta.size()),
                    ui.scope_id().with(("retry", m.uid)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("Not sent: {reason}. Click to send again."));
            if retry.clicked() {
                actions.push(LogAction::Retry(local_id));
            }
        }
    }
    actions
}

/// The caption of a photo or video body.
fn picture_caption(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Attachment(a) => a.caption(),
        _ => None,
    }
}

/// Draws the caption under a picture whose bottom-left corner is `below`; returns the height it
/// took.
fn paint_caption(ui: &Ui, layout: &RowLayout, below: Pos2, response: &egui::Response) -> f32 {
    if !layout.caption {
        return 0.0;
    }
    let pos = below + vec2(CAPTION_INSET, CAPTION_GAP);
    ui.painter()
        .galley(pos, layout.body.clone(), Color32::PLACEHOLDER);
    crate::emoji_art::paint(ui.painter(), &layout.body, pos, theme::palette(ui).text);
    open_links(ui, layout, pos, response);
    CAPTION_GAP + layout.body.size().y
}

/// Links in a text body: pointer cursor on hover, open on click.
fn open_links(ui: &Ui, layout: &RowLayout, body_pos: Pos2, response: &egui::Response) {
    if !layout.links.is_empty()
        && let Some(pointer) = response.hover_pos()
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
fn paint_picture(ui: &Ui, state: &State, m: &Message, rect: Rect, response: &egui::Response) {
    let p = theme::palette(ui);
    let url = media_url(&m.body);
    if let Some(texture) = url.and_then(|u| media::texture(ui, state, u)) {
        egui::Image::new(&texture)
            .corner_radius(6.0)
            .paint_at(ui, rect);
    } else {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), p.input_bg);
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
    }
    if let MessageBody::Attachment(a) = &m.body
        && a.viewer_url().is_some()
        && response.hovered()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            parts::open_viewer(ui, state, a);
        }
    }
}

/// The colour of a file-type tile, by extension.
fn file_tile_color(ext: &str) -> Color32 {
    match ext {
        "pdf" => Color32::from_rgb(0xdc, 0x26, 0x26),
        "doc" | "docx" => Color32::from_rgb(0x25, 0x63, 0xeb),
        "xls" | "xlsx" | "csv" => Color32::from_rgb(0x16, 0xa3, 0x4a),
        "ppt" | "pptx" => Color32::from_rgb(0xea, 0x58, 0x0c),
        "zip" | "rar" | "7z" | "gz" => Color32::from_rgb(0x79, 0x55, 0x48),
        "mp3" | "aac" | "m4a" | "wav" | "ogg" => Color32::from_rgb(0x0d, 0x94, 0x88),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => Color32::from_rgb(0x7c, 0x3a, 0xed),
        _ => Color32::from_rgb(0x64, 0x74, 0x8b),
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
        .filter(|e| e.len() <= 4)
        .unwrap_or_default();
    let tile = Rect::from_min_size(rect.min + vec2(0.0, 3.0), Vec2::splat(38.0));
    let downloading = a.url.as_deref().is_some_and(|u| state.is_downloading(u));
    if voice {
        painter.circle_filled(tile.center(), tile.width() / 2.0, p.primary);
    } else {
        painter.rect_filled(tile, CornerRadius::same(8), file_tile_color(&ext));
    }
    if downloading {
        egui::Spinner::new()
            .color(Color32::WHITE)
            .paint_at(ui, Rect::from_center_size(tile.center(), Vec2::splat(20.0)));
    } else {
        let (label, font) = if voice {
            (icons::PLAY.to_owned(), FontId::proportional(18.0))
        } else if ext.is_empty() {
            (icons::FILE.to_owned(), FontId::proportional(18.0))
        } else {
            (
                ext.to_uppercase(),
                theme::semibold(if ext.len() > 3 { 10.0 } else { 11.0 }),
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
    let text_left = tile.max.x + 10.0;
    let text_width = (rect.max.x - 34.0 - text_left).max(20.0);
    let heading = if voice {
        format!("{} Voice message", icons::WAVEFORM)
    } else {
        a.name.clone()
    };
    let mut name = LayoutJob::simple_singleline(heading, theme::semibold(14.0), p.text);
    name.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
    let name = painter.layout_job(name);
    painter.galley(
        Pos2::new(text_left, rect.min.y + 2.0),
        name,
        Color32::PLACEHOLDER,
    );
    painter.text(
        Pos2::new(text_left, rect.max.y - 2.0),
        Align2::LEFT_BOTTOM,
        parts::file_detail(a),
        theme::regular(13.0),
        p.text_secondary,
    );
    let Some(url) = &a.url else {
        return actions;
    };
    let button = Rect::from_center_size(
        Pos2::new(rect.max.x - 14.0, rect.center().y),
        Vec2::splat(28.0),
    );
    let save = ui
        .interact(button, ui.scope_id().with(("save", m.uid)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Save to Downloads");
    if save.hovered() {
        painter.rect_filled(button, CornerRadius::same(6), p.row_hover);
    }
    painter.text(
        button.center(),
        Align2::CENTER_CENTER,
        icons::DOWNLOAD_SIMPLE,
        FontId::proportional(18.0),
        p.text_secondary,
    );
    if save.clicked() {
        actions.push(LogAction::SaveFile {
            url: url.clone(),
            name: a.name.clone(),
        });
    } else if response.hovered()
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

/// The reaction chip on the bubble's bottom-right corner and the delivery-status pill under it.
fn paint_below(
    ui: &Ui,
    state: &State,
    m: &Message,
    layout: &RowLayout,
    bubble: Rect,
) -> Option<LogAction> {
    let p = theme::palette(ui);
    let mut below = bubble.max.y;
    let mut action = None;
    if layout.reactions.is_some()
        && let Some(chip) = reactions::paint_chip(
            ui,
            state,
            ui.scope_id().with(("reactions", m.uid)),
            &m.reactions,
            bubble.max.x - 8.0,
            bubble.max.y,
            CHIP_HEIGHT,
        )
    {
        if chip.clicked() {
            action = Some(LogAction::ShowReactions(m.uid));
        }
        below = chip.rect.max.y;
    }
    if let Some(status) = &layout.status {
        let size = vec2(status.size().x + 16.0, STATUS_HEIGHT);
        let pill = Rect::from_min_size(Pos2::new(bubble.max.x - size.x, below + 4.0), size);
        let painter = ui.painter();
        painter.rect_filled(pill, CornerRadius::same(9), p.day_pill);
        painter.galley(
            pill.center() - status.size() / 2.0,
            status.clone(),
            Color32::PLACEHOLDER,
        );
        crate::presence::paint_seen_avatars(ui, state, m, pill);
    }
    action
}

/// The react button beside a hovered bubble (a click reacts, hovering opens the palette), and
/// the bubble's context menu (the palette, Pin/Unpin, Copy text).
fn hover_actions(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    bubble: Rect,
    response: &egui::Response,
) -> Vec<LogAction> {
    let mut actions = Vec::new();
    // Reacting and pinning need the server id: pending and failed sends have none.
    let reactable = m.server_id.is_some();
    let me = state.account().map(|a| a.user_id.clone());
    let current = me.as_ref().and_then(|me| m.reactions.last_of(me));
    let has_mine = current.is_some();
    let like = Rect::from_min_size(
        Pos2::new(
            if m.outgoing {
                bubble.min.x - 6.0 - LIKE_SIZE
            } else {
                bubble.max.x + 6.0
            },
            bubble.max.y - LIKE_SIZE,
        ),
        vec2(LIKE_SIZE, LIKE_SIZE),
    );
    let react = |pick: Pick| LogAction::React {
        uid: m.uid,
        emoji: pick.icon().map(str::to_owned),
    };
    if reactable
        && (ui.rect_contains_pointer(bubble.union(like))
            || response.context_menu_opened()
            || reactions::palette_open(ui, m.uid))
        && let Some(pick) = reactions::react_button(ui, m.uid, like, current, has_mine)
    {
        actions.push(react(pick));
    }
    let pinned = m
        .server_id
        .as_ref()
        .is_some_and(|id| state.is_pinned(conv, id));
    response.context_menu(|ui| {
        if reactable {
            if let Some(pick) = reactions::palette(ui, has_mine) {
                actions.push(react(pick));
                ui.close();
            }
            ui.separator();
            let label = if pinned {
                format!("{} Unpin message", icons::PUSH_PIN)
            } else {
                format!("{} Pin message", icons::PUSH_PIN)
            };
            if ui.button(label).clicked() {
                actions.push(LogAction::SetPinned {
                    uid: m.uid,
                    pin: !pinned,
                });
                ui.close();
            }
        }
        if m.server_id.is_some() && ui.button("Reply").clicked() {
            actions.push(LogAction::Reply(m.uid));
            ui.close();
        }
        if let Some(text) = m.body.text()
            && ui.button("Copy text").clicked()
        {
            ui.ctx().copy_text(text.to_owned());
            ui.close();
        }
        if let MessageBody::Attachment(a) = &m.body
            && let Some(url) = a.viewer_url()
        {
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
            if ui.button("Save to Downloads").clicked() {
                actions.push(LogAction::SaveFile {
                    url: url.to_owned(),
                    name,
                });
                ui.close();
            }
            if ui.button("Open in the browser").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                ui.close();
            }
        }
    });
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Reactions, Timestamp, UserId};

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(20 * 1024), "20 KB");
        assert_eq!(human_size(30 * 1024 * 1024), "30 MB");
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
            // Another sender: new run.
            msg(4, "an", 4, false),
            // Same sender after more than five minutes: new run.
            msg(5, "an", 10, false),
            msg(6, "me", 11, true),
            msg(7, "me", 12, true),
        ];
        let s = specs(&messages, true);
        let time: Vec<bool> = s.iter().map(|s| s.time).collect();
        assert_eq!(time, [false, false, true, true, true, false, true]);
        let new_run: Vec<bool> = s.iter().map(|s| s.new_run).collect();
        assert_eq!(new_run, [true, false, false, true, true, true, false]);
        // Names (groups) and avatars only on the first incoming row of a run.
        let sender: Vec<bool> = s.iter().map(|s| s.sender).collect();
        assert_eq!(sender, [true, false, false, true, true, false, false]);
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

    #[test]
    fn long_pauses_get_a_time_separator() {
        let messages = [msg(1, "lan", 0, false), msg(2, "lan", 61, false)];
        let s = specs(&messages, false);
        assert!(matches!(s[1].separator, Some(Separator::Time(_))));
        assert!(s[1].new_run);
        assert!(s[0].time);
    }

    #[test]
    fn status_pill_only_on_the_newest_outgoing_message() {
        let mut messages = vec![
            msg(1, "me", 0, true),
            msg(2, "me", 1, true),
            msg(3, "lan", 2, false),
        ];
        let s = specs(&messages, false);
        let status: Vec<bool> = s.iter().map(|s| s.status).collect();
        assert_eq!(status, [false, true, false]);
        // A failed newest message keeps its own retry line instead.
        messages[1].status = DeliveryStatus::Failed {
            reason: "offline".into(),
        };
        assert!(specs(&messages, false).iter().all(|s| !s.status));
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
            }),
            MessageBody::Link(LinkPreview {
                url: "https://example.vn/a".into(),
                title: "Tin mới".into(),
                description: "Mô tả".into(),
                thumb_url: Some("https://cdn.test/t.jpg".into()),
                site: "example.vn".into(),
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
                assert!(paint_row(ui, &state, &conv, &[&m], spec, &layout, rect).is_empty());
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
                assert!(layouts[0].bubble.y >= 240.0 + 2.0 * MEDIA_PAD);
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
                    assert!(paint_row(ui, &state, &conv, &group, *spec, layout, rect).is_empty());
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
                    assert!(height >= layout.bubble.y + layout.top_gap);
                    let rect = Rect::from_min_size(Pos2::new(0.0, y), vec2(600.0, height));
                    assert!(paint_row(ui, &state, &conv, &[m], *spec, &layout, rect).is_empty());
                    y += height;
                }
                // The reaction chip and the status pill add room under their bubbles.
                let plain = layout_row(ui, &state, &messages[0], specs[0], 600.0);
                let reacted = layout_row(ui, &state, &messages[1], specs[1], 600.0);
                assert!(reacted.reactions.is_some() && plain.reactions.is_none());
                assert_eq!(reacted.links.len(), 1);
                let last = layout_row(ui, &state, &messages[3], specs[3], 600.0);
                assert!(last.status.is_some() && last.separator.is_some());
            });
            out.textures_delta.clear();
        }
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
}
