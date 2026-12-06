//! The interactive pieces: the poll widget (vote buttons, result bars, voter count), reminder
//! cards (join, decline, edit, delete), note rows, and the info-panel section bodies that list
//! them.

use crate::i18n::{t, tf};
use egui::{Align2, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Ui, vec2};
use zalor_model::group_tools::{
    Note, Poll, PollId, PollResults, Reminder, ReminderResponse, Repeat,
};
use zalor_model::{ConvId, State, Timestamp};

use super::time::{utc_offset_s, when};
use super::{Intent, ToolDialog, ToolKind};
use crate::{icons, theme};

/// What the user did in a [`poll_widget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollAction {
    /// Clicked an option (toggle).
    Vote(i64),
    Unvote,
    /// Open the details (voters, add an option, lock).
    Details,
}

/// The line under a poll's question: locked or deadline, choice kind, hidden voters.
fn poll_tags(poll: &Poll, results: &PollResults, now: Timestamp) -> String {
    let mut tags = Vec::new();
    if poll.closed {
        tags.push(t("tools.locked").to_owned());
    } else if let Some(d) = poll.deadline {
        if now >= d {
            tags.push(t("tools.ended").to_owned());
        } else {
            tags.push(tf("tools.ends", &[("when", &when(d))]));
        }
    }
    tags.push(
        if poll.multi {
            t("tools.multiple")
        } else {
            t("tools.single")
        }
        .to_owned(),
    );
    if poll.anonymous {
        tags.push(t("tools.hidden_voters").to_owned());
    }
    if poll.hide_results && !results.visible {
        tags.push(t("tools.results_after").to_owned());
    }
    tags.join(" · ")
}

/// The height [`poll_widget`] takes `width` points wide, so the message log can size a poll
/// bubble before drawing it. It follows the widget's layout: question, tags, one row per option
/// and the voter line, with the style's item spacing between them.
pub fn poll_widget_height(ui: &Ui, poll: &Poll, now: Timestamp, width: f32) -> f32 {
    let p = theme::palette(ui);
    let gap = ui.spacing().item_spacing.y;
    let painter = ui.painter();
    let results = poll.results();
    let question = painter
        .layout(poll.question.clone(), theme::semibold(15.0), p.text, width)
        .size()
        .y;
    let tags = painter
        .layout(
            poll_tags(poll, &results, now),
            FontId::proportional(12.0),
            p.text_secondary,
            width,
        )
        .size()
        .y;
    let rows = f32::from(u16::try_from(results.rows.len()).unwrap_or(u16::MAX));
    let footer = ui
        .spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Body));
    question + gap + tags + gap + 4.0 + rows * (34.0 + gap + 4.0) + footer
}

/// A poll with its options as vote buttons and result bars. Usable in the message log (for
/// `group.poll` messages) as well as in the info panel.
#[allow(clippy::too_many_lines, reason = "one widget, drawn in order")]
pub fn poll_widget(ui: &mut Ui, poll: &Poll, now: Timestamp) -> Option<PollAction> {
    let p = theme::palette(ui);
    let mut action = None;
    let open = poll.is_open(now);
    let results = poll.results();
    ui.label(
        RichText::new(&poll.question)
            .font(theme::semibold(15.0))
            .color(p.text),
    );
    ui.label(
        RichText::new(poll_tags(poll, &results, now))
            .size(12.0)
            .color(p.text_secondary),
    );
    ui.add_space(4.0);
    for row in &results.rows {
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(
            vec2(width, 34.0),
            if open { Sense::click() } else { Sense::hover() },
        );
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(6), p.page_bg);
        if results.visible && row.fraction > 0.0 {
            let bar =
                Rect::from_min_size(rect.min, vec2(rect.width() * row.fraction, rect.height()));
            let color = if row.voted {
                p.primary
            } else {
                p.text_secondary
            };
            painter.rect_filled(bar, CornerRadius::same(6), color.gamma_multiply(0.18));
        }
        if row.voted {
            painter.rect_stroke(
                rect,
                CornerRadius::same(6),
                (1.0, p.primary),
                egui::StrokeKind::Inside,
            );
        }
        // A box for multiple choice, a ring for one choice.
        let mark = Rect::from_center_size(
            Pos2::new(rect.min.x + 16.0, rect.center().y),
            vec2(14.0, 14.0),
        );
        let radius = if poll.multi { 3 } else { 7 };
        if row.voted {
            painter.rect_filled(mark, CornerRadius::same(radius), p.primary);
            painter.text(
                mark.center(),
                Align2::CENTER_CENTER,
                icons::CHECK,
                FontId::proportional(10.0),
                p.on_primary,
            );
        } else {
            painter.rect_stroke(
                mark,
                CornerRadius::same(radius),
                (1.0, p.text_secondary),
                egui::StrokeKind::Inside,
            );
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            row.content.clone(),
            if row.leading && results.visible {
                theme::semibold(14.0)
            } else {
                theme::regular(14.0)
            },
            p.text,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 84.0);
        let galley = painter.layout_job(job);
        painter.galley(
            Pos2::new(rect.min.x + 32.0, rect.center().y - galley.size().y / 2.0),
            galley,
            p.text,
        );
        if results.visible {
            painter.text(
                Pos2::new(rect.max.x - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                row.votes.to_string(),
                theme::regular(13.0),
                p.text_secondary,
            );
        }
        if response
            .on_hover_cursor(if open {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Default
            })
            .clicked()
        {
            action = Some(PollAction::Vote(row.id));
        }
        ui.add_space(4.0);
    }
    ui.horizontal(|ui| {
        let voters = match results.voters {
            0 => t("tools.no_votes").to_owned(),
            1 => t("tools.one_voted").to_owned(),
            n => tf("tools.people_voted", &[("n", &n.to_string())]),
        };
        if ui.link(voters).on_hover_text(t("tools.details")).clicked() {
            action = Some(PollAction::Details);
        }
        if open && poll.joined && ui.small_button(t("tools.unvote")).clicked() {
            action = Some(PollAction::Unvote);
        }
    });
    action
}

/// What the user did on a [`reminder_card`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReminderAction {
    Join,
    Decline,
    Edit,
    Delete,
    /// Who joined / declined.
    Details,
}

/// `"Weekly · next 09:00 08/12/2026"`.
pub fn schedule_text(r: &Reminder, now: Timestamp) -> String {
    let mut text = when(r.start);
    if r.repeat != Repeat::None {
        text = format!("{text} · {}", r.repeat.label());
        if let Some(next) = r.next(now, utc_offset_s())
            && next != r.start
        {
            text = tf("tools.next", &[("text", &text), ("when", &when(next))]);
        }
    } else if r.start < now {
        text = tf("tools.past", &[("text", &text)]);
    }
    text
}

/// A reminder: emoji and title, time and repeat, and its actions. `group` adds join/decline.
pub fn reminder_card(
    ui: &mut Ui,
    r: &Reminder,
    group: bool,
    now: Timestamp,
) -> Option<ReminderAction> {
    let p = theme::palette(ui);
    let mut action = None;
    let emoji = if r.emoji.is_empty() { "⏰" } else { &r.emoji };
    ui.label(
        RichText::new(format!("{emoji} {}", r.title))
            .font(theme::semibold(14.0))
            .color(p.text),
    );
    ui.label(
        RichText::new(format!("{} {}", icons::CLOCK, schedule_text(r, now)))
            .size(12.0)
            .color(p.text_secondary),
    );
    ui.horizontal_wrapped(|ui| {
        if group {
            let joined = r.my_response == ReminderResponse::Accepted;
            let declined = r.my_response == ReminderResponse::Declined;
            if ui
                .selectable_label(
                    joined,
                    tf("tools.join_n", &[("n", &r.accepted.to_string())]),
                )
                .clicked()
            {
                action = Some(ReminderAction::Join);
            }
            if ui
                .selectable_label(
                    declined,
                    tf("tools.decline_n", &[("n", &r.declined.to_string())]),
                )
                .clicked()
            {
                action = Some(ReminderAction::Decline);
            }
            if ui.small_button(t("tools.who")).clicked() {
                action = Some(ReminderAction::Details);
            }
        }
        if ui
            .small_button(format!("{} {}", icons::PENCIL_SIMPLE, t("tools.edit")))
            .clicked()
        {
            action = Some(ReminderAction::Edit);
        }
        if ui
            .small_button(format!("{} {}", icons::X, t("common.delete")))
            .clicked()
        {
            action = Some(ReminderAction::Delete);
        }
    });
    action
}

/// A note row: pin mark, up to three lines of text, who edited it. Returns `true` when clicked
/// (open it to view or edit).
pub fn note_row(ui: &mut Ui, state: &State, n: &Note) -> bool {
    let p = theme::palette(ui);
    let response = ui
        .scope(|ui| {
            let mut job = egui::text::LayoutJob::default();
            if n.pinned {
                job.append(
                    &format!("{} ", icons::PUSH_PIN),
                    0.0,
                    egui::TextFormat::simple(FontId::proportional(13.0), p.primary),
                );
            }
            job.append(
                &n.title,
                0.0,
                egui::TextFormat::simple(theme::regular(14.0), p.text),
            );
            job.wrap.max_rows = 3;
            job.wrap.max_width = ui.available_width();
            ui.label(job);
            let by = state.display_name(if n.editor.as_str().is_empty() {
                &n.creator
            } else {
                &n.editor
            });
            ui.label(
                RichText::new(format!("{by} · {}", when(n.edited)))
                    .size(12.0)
                    .color(p.text_secondary),
            );
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.clicked()
}

/// Padding for section bodies inside the info panel.
fn padded<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            body(ui)
        })
        .inner
}

fn status(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    empty: &str,
    has: bool,
    out: &mut Vec<Intent>,
) -> bool {
    let Some(board) = state.group_tools().board(conv) else {
        ui.weak(t("common.loading"));
        return false;
    };
    if let Some(e) = &board.error
        && !has
    {
        ui.weak(tf("tools.err_load", &[("e", e.as_str())]));
        if ui.link(t("common.retry")).clicked() {
            out.push(Intent::Reload { conv: conv.clone() });
        }
        return false;
    }
    if board.loading && !board.loaded {
        ui.weak(t("common.loading"));
        return false;
    }
    if !has {
        ui.weak(empty);
    }
    has
}

fn create_link(ui: &mut Ui, label: &str) -> bool {
    ui.link(RichText::new(format!("+ {label}")).size(13.0))
        .clicked()
}

/// Body of the "Polls" info-panel section (groups).
pub fn polls_section(ui: &mut Ui, state: &State, conv: &ConvId, now: Timestamp) -> Vec<Intent> {
    let mut out = Vec::new();
    padded(ui, |ui| {
        if super::may_create(state, ToolKind::Poll, conv) && create_link(ui, t("tools.create_poll"))
        {
            out.push(Intent::Open(ToolDialog::create_poll(conv)));
        }
        let polls: &[Poll] = state
            .group_tools()
            .board(conv)
            .map_or(&[], |b| b.polls.as_slice());
        if status(
            ui,
            state,
            conv,
            t("tools.no_polls"),
            !polls.is_empty(),
            &mut out,
        ) {
            for poll in polls {
                ui.add_space(6.0);
                ui.push_id(("poll", poll.id), |ui| {
                    if let Some(a) = poll_widget(ui, poll, now) {
                        out.push(poll_intent(conv, poll.id, a));
                    }
                });
            }
        }
    });
    out
}

/// What a [`PollAction`] means.
pub fn poll_intent(conv: &ConvId, poll: PollId, action: PollAction) -> Intent {
    match action {
        PollAction::Vote(option) => Intent::Vote {
            conv: conv.clone(),
            poll,
            option,
        },
        PollAction::Unvote => Intent::Unvote {
            conv: conv.clone(),
            poll,
        },
        PollAction::Details => Intent::Open(ToolDialog::Poll {
            conv: conv.clone(),
            poll,
            new_option: String::new(),
        }),
    }
}

/// What a [`ReminderAction`] means.
pub fn reminder_intent(conv: &ConvId, r: &Reminder, action: ReminderAction) -> Intent {
    let (conv, id) = (conv.clone(), r.id.clone());
    match action {
        ReminderAction::Join => Intent::Respond {
            conv,
            id,
            accept: true,
        },
        ReminderAction::Decline => Intent::Respond {
            conv,
            id,
            accept: false,
        },
        ReminderAction::Edit => Intent::Open(ToolDialog::edit_reminder(&conv, r)),
        ReminderAction::Delete => Intent::Open(ToolDialog::ConfirmDelete { conv, id }),
        ReminderAction::Details => Intent::Open(ToolDialog::ReminderInfo { conv, id }),
    }
}

/// Body of the "Reminders" info-panel section (groups and 1-1).
pub fn reminders_section(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    group: bool,
    now: Timestamp,
) -> Vec<Intent> {
    let mut out = Vec::new();
    padded(ui, |ui| {
        if super::may_create(state, ToolKind::Reminder, conv)
            && create_link(ui, t("tools.create_reminder"))
        {
            out.push(Intent::Open(ToolDialog::create_reminder(conv)));
        }
        let list: &[Reminder] = state
            .group_tools()
            .board(conv)
            .map_or(&[], |b| b.reminders.as_slice());
        if status(
            ui,
            state,
            conv,
            t("tools.no_reminders"),
            !list.is_empty(),
            &mut out,
        ) {
            for r in list {
                ui.add_space(6.0);
                ui.push_id(("reminder", &r.id), |ui| {
                    if let Some(a) = reminder_card(ui, r, group, now) {
                        out.push(reminder_intent(conv, r, a));
                    }
                });
            }
        }
    });
    out
}

/// Body of the "Notes" info-panel section (groups).
pub fn notes_section(ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<Intent> {
    let mut out = Vec::new();
    padded(ui, |ui| {
        if super::may_create(state, ToolKind::Note, conv) && create_link(ui, t("tools.create_note"))
        {
            out.push(Intent::Open(ToolDialog::create_note(conv)));
        }
        let list: &[Note] = state
            .group_tools()
            .board(conv)
            .map_or(&[], |b| b.notes.as_slice());
        if status(
            ui,
            state,
            conv,
            t("tools.no_notes"),
            !list.is_empty(),
            &mut out,
        ) {
            for n in list {
                ui.add_space(6.0);
                ui.push_id(("note", &n.id), |ui| {
                    if note_row(ui, state, n) {
                        out.push(Intent::Open(ToolDialog::edit_note(conv, n)));
                    }
                });
            }
        }
    });
    out
}
