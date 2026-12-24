//! Sizing one row: what its bubble holds and how big it is.

use super::blocks::live_poll_id;
use super::blocks::poll_event_id;
use super::metrics::BODY_LINE;
use super::metrics::CAPTION_BOTTOM;
use super::metrics::CAPTION_MIN_WIDTH;
use super::metrics::CAPTION_PAD_X;
use super::metrics::CAPTION_TOP;
use super::metrics::COLLAPSE_OVER;
use super::metrics::COLLAPSED_LINES;
use super::metrics::FILE_CARD_HEIGHT;
use super::metrics::FILE_CARD_WIDTH;
use super::metrics::MAX_PICTURE;
use super::metrics::MIN_QUOTE_WIDTH;
use super::metrics::MIN_TEXT_WIDTH;
use super::metrics::NAME_GAP;
use super::metrics::NAME_LINE;
use super::metrics::NAME_SIZE;
use super::metrics::PILL_TEXT;
use super::metrics::REACT_SIZE;
use super::metrics::SEPARATOR;
use super::metrics::STICKER;
use super::metrics::TIME_GAP;
use super::metrics::TIME_LINE;
use super::metrics::TIME_SIZE;
use super::metrics::TTL_MARK_PAD;
use super::metrics::VANISH_PILL_EXTRA;
use super::notice::MORE_BLOCK;
use super::notice::NOTICE_AVATAR_HEIGHT;
use super::notice::POLL_CARD_GAP;
use super::notice::POLL_LINK_GAP;
use super::notice::POLL_PILL_EXTRA;
use super::notice::POLL_PILL_LEAD;
use super::notice::POLL_PILL_TRAIL;
use super::notice::is_poll_event;
use super::notice::notice_avatar;
use super::notice::notice_bold;
use super::notice::poll_event_text;
use super::picture::picture_caption;
use super::rows::RowSpec;
use super::rows::Separator;
use super::rows::below_height;
use super::rows::max_bubble_width;
use super::text::big_emoji_job;
use super::text::body_job;
use super::text::body_text;
use super::text::css_lines;
use super::text::is_theme_change;
use super::text::line_job;
use super::text::scale_text;
use crate::group_tools::cards;
use crate::i18n::t;
use crate::i18n::tf;
use crate::log_extras as extras;
use crate::message_parts as parts;
use crate::message_parts::CardLayout;
use crate::message_parts::QUOTE_GAP;
use crate::message_parts::QUOTE_HEIGHT;
use crate::reactions;
use crate::theme;
use crate::time_fmt;
use crate::tokens::text;
use egui::Color32;
use egui::Galley;
use egui::Ui;
use egui::Vec2;
use egui::text::LayoutJob;
use egui::vec2;
use std::ops::Range;
use std::sync::Arc;
use zalor_model::AttachmentKind;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::ReceiptLabel;
use zalor_model::State;
use zalor_model::group_tools::PollId;

/// Non-text content of a bubble, sized before any picture loads so row heights stay valid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Visual {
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
    pub(super) fn of(body: &MessageBody, spec: RowSpec, max_bubble: f32) -> Self {
        if spec.hidden {
            return Self::Hidden;
        }
        if body.is_notice() || is_theme_change(body) {
            return Self::Notice;
        }
        let media_max = max_bubble.min(MAX_PICTURE);
        let pad = spec.density.pad();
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
                        (max_bubble - 2.0 * pad.x).min(FILE_CARD_WIDTH),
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
    pub(super) fn is_media(self) -> bool {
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
pub(super) fn fit_picture(width: u32, height: u32, max: f32) -> Vec2 {
    if width == 0 || height == 0 {
        return vec2(max, max * 0.75).round();
    }
    let size = vec2(width as f32, height as f32);
    let scale = (max / size.x.max(size.y)).min(1.0);
    (size * scale).max(Vec2::splat(48.0)).round()
}

#[expect(clippy::struct_excessive_bools, reason = "independent per-row flags")]
pub(super) struct RowLayout {
    pub(super) visual: Visual,
    pub(super) separator: Option<Arc<Galley>>,
    pub(super) sender: Option<Arc<Galley>>,
    /// The sender name is a pill above the content (media) rather than a line in the bubble.
    pub(super) sender_above: bool,
    pub(super) body: Arc<Galley>,
    /// Character ranges of links in `body`, with their URLs.
    pub(super) links: Vec<(Range<usize>, String)>,
    /// The send time, or the failure line with its retry target.
    pub(super) meta: Option<Arc<Galley>>,
    /// The reaction chip's width.
    pub(super) reactions: Option<f32>,
    /// The text of the status pill (no pill for a read message).
    pub(super) status: Option<Arc<Galley>>,
    /// What the status says, if any (spec.status and something to show).
    pub(super) receipt: Option<ReceiptLabel>,
    /// The card of a [`Visual::Card`] body.
    pub(super) card: Option<CardLayout>,
    /// A reply quote block above the body.
    pub(super) quote: bool,
    /// `body` is the caption of a photo or video, drawn under the picture.
    pub(super) caption: bool,
    /// A created poll drawn live from the group board ([`cards::poll_widget`]) in the
    /// [`Visual::Card`] area instead of the static card.
    pub(super) live_poll: Option<PollId>,
    /// The bubble has a fill and a shadow: text, files, cards and captioned pictures.
    pub(super) framed: bool,
    /// Padding inside the bubble.
    pub(super) pad: Vec2,
    pub(super) bubble: Vec2,
    /// Room under the bubble: the react space, the media time row or the status pill.
    pub(super) below: f32,
    pub(super) gap: f32,
    /// The "new messages" divider is drawn above the row.
    pub(super) divider: bool,
    /// A poll notice: its pill leads with the green chart icon.
    pub(super) poll_pill: bool,
    /// The "View" link of a poll notice, with the poll it opens.
    pub(super) poll_link: Option<(Arc<Galley>, PollId)>,
    /// A ttl change line: the stopwatch leads it ([`crate::vanish_ui::event_line`]).
    pub(super) vanish_line: bool,
    /// The "Change" link at the end of a ttl change line.
    pub(super) ttl_link: Option<Arc<Galley>>,
    /// The countdown of a disappearing message: the width kept before its time, and its ttl.
    pub(super) ttl_mark: Option<(f32, i64)>,
    /// The "View more" pill above the row ([`RowSpec::more`]).
    pub(super) more: Option<Arc<Galley>>,
    /// The pill above the row loads missing messages ([`RowSpec::hole`]).
    pub(super) hole: Option<bool>,
    /// "Show more" or "Show less" under a long text.
    pub(super) fold: Option<Arc<Galley>>,
    /// The card of a poll under its newest notice: the poll, and the width and height of the
    /// content inside the card's padding.
    pub(super) poll_card: Option<(PollId, Vec2)>,
}

impl RowLayout {
    /// Room above the bubble: the separator and a sender pill.
    pub(super) fn above(&self) -> f32 {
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

    pub(super) fn height(&self) -> f32 {
        if self.visual == Visual::Hidden {
            return 0.0;
        }
        self.above() + self.bubble.y + self.below + self.gap
    }
}

/// [`layout_group`] for a single message.
#[cfg(test)]
pub(super) fn layout_row(
    ui: &Ui,
    state: &State,
    m: &Message,
    spec: RowSpec,
    width: f32,
) -> RowLayout {
    layout_group(ui, state, &[m], spec, width)
}

#[expect(
    clippy::too_many_lines,
    reason = "measures every part of a row in one place"
)]
pub(super) fn layout_group(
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
    let inner_max = max_bubble - 2.0 * spec.density.pad().x;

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
    // A long text is folded until the user asks for all of it.
    let mut folds = false;
    let mut lay = |job: LayoutJob| {
        let galley = painter.layout_job(job);
        if galley.rows.len() <= COLLAPSE_OVER {
            return galley;
        }
        folds = true;
        if spec.expanded {
            return galley;
        }
        let mut job = (*galley.job).clone();
        job.wrap.max_rows = COLLAPSED_LINES;
        painter.layout_job(job)
    };
    let (body, links) = match (visual, &m.body) {
        (Visual::Notice, body) if is_poll_event(body) => {
            let asked = match body {
                MessageBody::Poll(p) => p.question.as_str(),
                _ => "",
            };
            let (text, question) =
                poll_event_text(&parts::notice_text(body).unwrap_or_default(), asked);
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
        (Visual::Notice, body) if is_theme_change(body) => {
            let name = state.display_name(&m.sender);
            let text = if m.outgoing {
                t("msg.theme_changed_you").to_owned()
            } else {
                tf("msg.theme_changed_by", &[("name", name)])
            };
            let bold: Vec<_> = (!m.outgoing && text.starts_with(name))
                .then_some(0..name.len())
                .into_iter()
                .collect();
            (
                parts::notice_galley(painter, p, &text, width, &bold),
                Vec::new(),
            )
        }
        (Visual::Notice, body) => {
            let text = parts::notice_text(body).unwrap_or_default();
            let bold = notice_bold(state, m, &text);
            (
                parts::notice_galley(painter, p, &text, width, &bold),
                Vec::new(),
            )
        }
        // A message of only emoji (`card--emoji`): the pictures at 40 px, with no limit on how
        // many (`MessageTextContent._countEmoji`, docs/re/emoji.md).
        (Visual::Text, body) if let Some(mut job) = big_emoji_job(body, p, inner_max) => {
            css_lines(&mut job, p);
            scale_text(&mut job, scale);
            (lay(job), Vec::new())
        }
        // Text bodies, plain or formatted: styles, mentions, links and emoticons, drawn by the
        // composer's renderer (composer::styled) so sent and received text look the same.
        (Visual::Text, body)
            if let Some((mut job, links)) =
                crate::composer::styled::message_job(body, p, inner_max) =>
        {
            css_lines(&mut job, p);
            scale_text(&mut job, scale);
            (lay(job), links)
        }
        (Visual::Text, body) => {
            let (text, muted) = body_text(body);
            if muted {
                let mut job = parts::muted_job(&text, p, inner_max);
                css_lines(&mut job, p);
                scale_text(&mut job, scale);
                (lay(job), Vec::new())
            } else {
                let (mut job, links) = body_job(&text, p, inner_max);
                scale_text(&mut job, scale);
                (lay(job), links)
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
        (Visual::Card { .. }, MessageBody::Link(l)) if !l.text.is_empty() => {
            let (mut job, links) = body_job(&l.text, p, inner_max);
            scale_text(&mut job, scale);
            (lay(job), links)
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
        let sharer = crate::place_ui::sharer(state, m);
        let card = parts::card_layout(painter, p, &m.body, inner_max, &sharer);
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
    let fold = folds.then(|| {
        let label = if spec.expanded {
            t("msg.show_less")
        } else {
            t("msg.show_more")
        };
        painter.layout_job(line_job(
            label,
            theme::semibold(text::BODY),
            p.primary,
            BODY_LINE * scale,
        ))
    });
    let poll_pill = visual == Visual::Notice && is_poll_event(&m.body);
    let poll_link = (visual == Visual::Notice)
        .then(|| poll_event_id(&m.body))
        .flatten()
        .map(|id| {
            (
                painter.layout_no_wrap(
                    t("parts.view").to_owned(),
                    theme::regular(text::SMALL),
                    p.primary,
                ),
                id,
            )
        });
    let change_link = ttl_line.as_ref().filter(|l| l.change).map(|_| {
        painter.layout_no_wrap(
            t("vanish.change").to_owned(),
            theme::regular(text::SMALL),
            p.primary,
        )
    });
    let more = (spec.more || spec.hole.is_some()).then(|| {
        let (label, color) = match spec.hole {
            Some(false) => ("chat.history_gap", p.primary),
            Some(true) => ("chat.history_gap_none", p.text_secondary),
            None => ("parts.view_more", p.primary),
        };
        painter.layout_no_wrap(t(label).to_owned(), theme::regular(text::BODY), color)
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
            hole: spec.hole,
            poll_card,
            fold: None,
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
    let plain = group
        .iter()
        .any(|m| state.not_encrypted(m.server_id.as_ref(), &m.body));
    let meta = spec.time.then(|| {
        let mut stamp = format!(
            "{}{}",
            if mark_gap > 0.0 { TTL_MARK_PAD } else { "" },
            time_fmt::clock(m.ts)
        );
        if plain {
            stamp = format!("{stamp} \u{b7} {}", t("e2ee.plain_mark"));
        }
        painter.layout_job(line_job(
            &stamp,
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
            crate::tokens::overlay::FG
        } else {
            p.day_pill_text
        };
        painter.layout_job(line_job(&text, theme::regular(TIME_SIZE), color, TIME_LINE))
    });

    let framed = !media;
    let pad = match visual {
        Visual::Card { .. } if live_poll.is_some() => Vec2::splat(cards::CARD_PAD),
        Visual::Text | Visual::File { .. } | Visual::Card { .. } => spec.density.pad(),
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
    if matches!(visual, Visual::Card { .. }) && !body.is_empty() {
        inner.x = inner.x.max(body.size().x);
        inner.y += body.size().y + TIME_GAP;
    }
    if let Some(fold) = &fold {
        inner.x = inner.x.max(fold.size().x);
        inner.y += fold.size().y;
    }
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
    // The react button and the chips straddle the bottom edge. With no time line under the
    // content, the padding alone may be too thin to keep them off the last line.
    if framed && reactions.is_some() && meta.is_none() {
        bubble.y += (REACT_SIZE / 2.0 + 2.0 - pad.y).max(0.0);
    }
    if visual == Visual::Text {
        bubble.x = bubble.x.max(MIN_TEXT_WIDTH + 2.0 * pad.x);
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
        hole: spec.hole,
        poll_card: None,
        fold,
    }
}

/// The width the quote block of a reply needs: its text left (11), the longer of the quoted
/// name and line, and 8 on the right (an attached picture takes 48 more).
pub(super) fn quote_width(painter: &egui::Painter, state: &State, body: &MessageBody) -> f32 {
    let Some(quote) = parts::quote_of(body) else {
        return 0.0;
    };
    let name = quote
        .sender
        .as_ref()
        .map_or(t("common.reply"), |s| state.display_name(s));
    let first = quote.text.lines().next().unwrap_or_default();
    let head = painter
        .layout_no_wrap(
            name.to_owned(),
            theme::semibold(text::SMALL),
            Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let line = painter
        .layout_no_wrap(
            first.to_owned(),
            theme::regular(text::SMALL),
            Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let thumb = if quote.thumb_url.is_some() { 48.0 } else { 0.0 };
    (11.0 + thumb + head.max(line) + 8.0).max(MIN_QUOTE_WIDTH)
}
