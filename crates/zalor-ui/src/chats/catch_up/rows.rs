//! One line of the page: who, why, and what.

use egui::{Id, Pos2, RichText, Ui};
use zalor_model::{CatchUpItem, CatchUpWhy, ConvId, State, Tally, Timestamp, Waiting, waiting_key};

use super::CatchUpAction;
use crate::avatar::Avatar;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::i18n::{t, tf};
use crate::tokens::{space, text};
use crate::{icons, theme, time_fmt};

fn why_key(item: &CatchUpItem) -> &'static str {
    match item.why {
        CatchUpWhy::Mention => "catchup.why_mention",
        CatchUpWhy::Reply => "catchup.why_reply",
        CatchUpWhy::Question => "catchup.why_question",
        CatchUpWhy::MissedCall => "catchup.why_call",
        CatchUpWhy::Task => "catchup.why_task",
        CatchUpWhy::Reminder => "catchup.why_reminder",
        // A poll of a board that was read is known not to be voted in; one only seen as a
        // message is not.
        CatchUpWhy::Poll if item.msg.is_none() => "catchup.why_poll",
        CatchUpWhy::Poll => "catchup.why_new_poll",
        CatchUpWhy::Pinned => "catchup.why_pinned",
        CatchUpWhy::Frequent => "catchup.why_frequent",
        CatchUpWhy::Busy => "catchup.why_busy",
        CatchUpWhy::Unread => "catchup.why_unread",
    }
}

/// "12 new · 3 photos · 2 links".
pub(crate) fn counts(count: u32, tally: Tally) -> String {
    let mut parts = Vec::new();
    if count > 0 {
        parts.push(tf("catchup.n_new", &[("n", &count.to_string())]));
    }
    for (n, key) in [
        (tally.photos, "catchup.n_photos"),
        (tally.files, "catchup.n_files"),
        (tally.links, "catchup.n_links"),
    ] {
        if n > 0 {
            parts.push(tf(key, &[("n", &n.to_string())]));
        }
    }
    parts.join(" · ")
}

/// The line above a row: why it is there.
pub(crate) fn why(item: &CatchUpItem) -> String {
    let why = t(why_key(item));
    if item.muted {
        format!("{why} ({})", t("catchup.muted"))
    } else {
        why.to_owned()
    }
}

/// The row's second line: what it is about.
pub(crate) fn about(state: &State, item: &CatchUpItem) -> String {
    let group = item
        .conv
        .as_ref()
        .and_then(|c| state.conversation(c))
        .is_some_and(zalor_model::Conversation::is_group);
    let said = match &item.sender {
        Some(sender) if group && !item.text.is_empty() => {
            format!("{}: {}", state.display_name(sender), item.text)
        }
        _ => item.text.clone(),
    };
    match item.why {
        CatchUpWhy::Busy => counts(item.count, item.tally),
        CatchUpWhy::Pinned | CatchUpWhy::Frequent | CatchUpWhy::Unread if said.is_empty() => {
            counts(item.count, item.tally)
        }
        _ => said,
    }
}

fn name<'a>(state: &'a State, conv: Option<&ConvId>) -> &'a str {
    conv.and_then(|c| state.conversation(c))
        .map_or_else(|| t("catchup.task"), |c| c.name.as_str())
}

pub(super) fn item(
    ui: &mut Ui,
    state: &State,
    item: &CatchUpItem,
    now: Timestamp,
    action: &mut Option<CatchUpAction>,
    marks: &mut Vec<CatchUpItem>,
) {
    let subtitle = about(state, item);
    let note = time_fmt::list_time_relative(Timestamp(item.stamp), now);
    let paint = |ui: &Ui, center: Pos2| {
        if let Some(c) = item.conv.as_ref().and_then(|c| state.conversation(c)) {
            Avatar::conversation(c).paint(ui, state, center, crate::tokens::size::AVATAR);
        }
    };
    let id = Id::unique(("catchup", &item.key, item.why as u8));
    let mut read = false;
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.add_space(space::M);
        ui.label(
            RichText::new(why(item))
                .size(crate::theme::scaled(text::CAPTION))
                .color(p.text_secondary),
        );
    });
    let mut row = ListRow::new(id, name(state, item.conv.as_ref()))
        .subtitle(&subtitle)
        .note(Some(&note));
    if item.conv.is_some() {
        row = row.avatar(&paint);
    } else {
        row = row.icon(icons::LIST_CHECKS);
    }
    let clicked = row
        .show_with(ui, |ui| {
            let hint = if item.why.is_of_messages() {
                t("catchup.mark_read")
            } else {
                t("catchup.dismiss")
            };
            read = IconButton::new(icons::CHECK, hint).show(ui).clicked();
        })
        .clicked();
    if read {
        marks.push(item.clone());
    } else if clicked && let Some(conv) = &item.conv {
        *action = Some(CatchUpAction::Open(conv.clone(), item.msg.clone()));
    }
}

pub(super) fn waiting(
    ui: &mut Ui,
    state: &State,
    w: &Waiting,
    now: Timestamp,
    action: &mut Option<CatchUpAction>,
    dismissed: &mut Option<(String, i64)>,
) {
    let note = time_fmt::list_time_relative(w.ts, now);
    let paint = |ui: &Ui, center: Pos2| {
        if let Some(c) = state.conversation(&w.conv) {
            Avatar::conversation(c).paint(ui, state, center, crate::tokens::size::AVATAR);
        }
    };
    let id = Id::unique(("catchup-waiting", &w.conv));
    let subtitle = format!("{note} · {}", w.text);
    let mut snooze = false;
    let mut dismiss = false;
    let clicked = ListRow::new(id, name(state, Some(&w.conv)))
        .subtitle(&subtitle)
        .avatar(&paint)
        .show_with(ui, |ui| {
            dismiss = IconButton::new(icons::X, t("catchup.dismiss"))
                .show(ui)
                .clicked();
            snooze = IconButton::new(icons::CLOCK, t("catchup.snooze"))
                .show(ui)
                .clicked();
        })
        .clicked();
    if dismiss {
        *dismissed = Some((waiting_key(&w.conv), w.ts.millis()));
    } else if snooze {
        crate::snooze::request(ui.ctx(), w.conv.clone(), None);
    } else if clicked {
        *action = Some(CatchUpAction::Open(w.conv.clone(), w.msg.clone()));
    }
}
