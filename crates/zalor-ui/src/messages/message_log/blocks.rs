//! Which messages form a block, and what each row shows because of its neighbours.

use super::metrics::BLOCK_BREAK_MS;
use super::metrics::GAP_BLOCK;
use super::metrics::GAP_OTHER_SENDER;
use super::metrics::GAP_SAME_SENDER;
use super::rows::RowSpec;
use super::rows::Separator;
use super::text::is_theme_change;
use crate::log_extras as extras;
use crate::message_parts as parts;
use crate::time_fmt;
use chrono::NaiveDate;
use std::collections::HashMap;
use std::collections::HashSet;
use zalor_model::DeliveryStatus;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::group_tools::PollId;

/// Blocks, separators, names, avatars, times, the status pill and the spacing of each row, from
/// the reference's block rules (docs/ui-message-view.md §3): a block is one sender's run, broken
/// by another sender, a system line, a new day or [`BLOCK_BREAK_MS`] of silence; a new day gets
/// a date separator and a long pause a time separator.
#[cfg(test)]
pub(super) fn row_specs(messages: &[&Message], is_group: bool) -> Vec<RowSpec> {
    row_specs_with(messages, is_group, None, &HashSet::new())
}

/// [`row_specs`] with the "new messages" divider above the message with row id `divider`, and
/// the folded vote notices of `expanded` (the row ids of their last notices) shown in full.
pub(super) fn row_specs_with(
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
        let pause = prev.map_or(0, |(p, _)| m.ts.millis().saturating_sub(p.ts.millis()));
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
            hole: None,
            card: None,
            touch: false,
            density: crate::look::Density::default(),
            expanded: false,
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
pub(super) fn shows_status(m: &Message, next: Option<&Message>) -> bool {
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
pub(super) fn mark_status_rows(messages: &[&Message], specs: &mut [RowSpec]) {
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
pub(super) fn stands_alone(body: &MessageBody) -> bool {
    body.is_notice() || live_poll_id(body).is_some() || is_theme_change(body)
}

/// The poll a vote, change or close notice names.
pub(super) fn poll_event_id(body: &MessageBody) -> Option<PollId> {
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
pub(super) fn fold_poll_events(
    messages: &[&Message],
    specs: &mut [RowSpec],
    expanded: &HashSet<u64>,
) {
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
pub(super) const MAX_POLL_FETCHES: usize = 6;

/// Runs of at most this many notices of one poll are shown as they are (PC
/// `groupPoll.max_info_msg_display`).
pub(super) const FOLDED_POLL_EVENTS: usize = 2;

/// The newest message of every poll in `messages`, by row: the poll's card is drawn under it
/// (PC `isShowPollCard`: the last message of the poll in the loaded list).
pub(super) fn latest_poll_messages(messages: &[&Message]) -> HashMap<PollId, usize> {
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
pub(super) fn group_albums(messages: &[&Message], specs: &mut [RowSpec]) {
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
                    hole: None,
                    card: None,
                    touch: false,
                    density: crate::look::Density::default(),
                    expanded: false,
                };
            }
        }
        i = end;
    }
}

/// The layout document a widget message points at, if any.
pub(super) fn widget_url(body: &MessageBody) -> Option<&str> {
    match body {
        MessageBody::Template(t) if t.kind == zalor_model::TemplateKind::Widget => {
            t.data_url.as_deref()
        }
        _ => None,
    }
}

/// The id of the poll a created-poll message names, if any.
pub(super) fn live_poll_id(body: &MessageBody) -> Option<PollId> {
    match body {
        MessageBody::Poll(zalor_model::Poll {
            event: None,
            poll_id: Some(id),
            ..
        }) => Some(*id),
        _ => None,
    }
}
