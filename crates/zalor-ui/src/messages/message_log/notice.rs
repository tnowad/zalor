//! Centred system lines and poll notices.

use crate::i18n::t;
use crate::message_parts as parts;
use crate::tokens::radius;
use egui::Color32;
use egui::CornerRadius;
use egui::Pos2;
use egui::Rect;
use egui::Stroke;
use egui::vec2;
use std::ops::Range;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::State;

/// Corner radius of a poll's card.
pub(super) const POLL_CARD_RADIUS: u8 = 12;

/// Between a poll notice and the card under it (PC `mt-16`).
pub(super) const POLL_CARD_GAP: f32 = 16.0;

/// Where the "View more" clicks of the frame are left for [`MessageLog::show`].
pub(super) fn expand_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-expand")
}

/// Where a click on the pill that loads missing messages is left for [`MessageLog::show`].
pub(super) fn gap_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-gap")
}

/// Where the status pill (or the readers' avatars) painted this frame is left for
/// [`MessageLog::show`], which keeps its floating buttons off it.
pub(super) fn status_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-status")
}

/// The chart icon of a poll notice: three outlined bars in green, 14 px wide, whose left edge is
/// at `left_centre.x` and whose baseline is 5 px under `left_centre.y`.
pub(super) fn paint_poll_icon(painter: &egui::Painter, left_centre: Pos2) {
    let green = Color32::from_rgb(0x34, 0xb7, 0x63);
    let base = left_centre.y + 4.8;
    for (dx, width, height) in [(0.0, 3.8, 10.8), (5.4, 4.0, 14.6), (11.1, 3.4, 7.8)] {
        let bar = Rect::from_min_size(
            Pos2::new(left_centre.x + dx, base - height),
            vec2(width, height),
        );
        painter.rect_stroke(
            bar,
            CornerRadius::same(radius::HAIR),
            Stroke::new(1.2, green),
            egui::StrokeKind::Inside,
        );
    }
}

/// The pill of a notice that names who did it is 36 px tall with their avatar in it.
pub(super) const NOTICE_AVATAR_HEIGHT: f32 = 36.0;

/// A poll notice's pill: the green chart icon 10 px in and 14 wide, 11 px before the text; the
/// "View" link 10 px after it; 10 px after the link. The text wraps this much narrower than a
/// plain notice.
pub(super) const POLL_PILL_LEAD: f32 = 35.0;

pub(super) const POLL_LINK_GAP: f32 = 10.0;

pub(super) const POLL_PILL_TRAIL: f32 = 10.0;

pub(super) const POLL_PILL_EXTRA: f32 = 80.0;

/// A question longer than this is cut in a poll notice and ends in an ellipsis (PC
/// `groupPoll.max_info_msg_question_length`) ...
pub(super) const POLL_NOTICE_QUESTION: usize = 50;

/// ... as is one with more lines than this (`max_info_msg_lines`).
pub(super) const POLL_NOTICE_LINES: usize = 2;

/// The "View more" pill above a folded poll notice: its height, and with the room under it.
pub(super) const MORE_HEIGHT: f32 = 30.0;

pub(super) const MORE_BLOCK: f32 = MORE_HEIGHT + 17.0;

/// A vote, change or close notice of a poll.
pub(super) fn is_poll_event(body: &MessageBody) -> bool {
    matches!(
        body,
        MessageBody::Poll(zalor_model::Poll { event: Some(_), .. })
    )
}

/// A poll question as a notice shows it (PC `getDisplayEllipsisText(question, 2, 50)`): at
/// most [`POLL_NOTICE_LINES`] lines; one longer than [`POLL_NOTICE_QUESTION`] characters is cut
/// at a word and ends in " ...".
pub(super) fn poll_question_text(question: &str) -> String {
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
pub(super) fn poll_event_text(text: &str, question: &str) -> (String, Option<Range<usize>>) {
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
pub(super) fn notice_avatar(state: &State, m: &Message) -> bool {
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
pub(super) fn notice_avatar_url<'a>(state: &'a State, m: &Message) -> Option<&'a str> {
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
pub(super) fn notice_bold(state: &State, m: &Message, text: &str) -> Vec<std::ops::Range<usize>> {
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
