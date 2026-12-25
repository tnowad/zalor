//! The interactive pieces: the poll widget (vote buttons, result bars, voter count), reminder
//! cards (join, decline, edit, delete), note rows, and the info-panel section bodies that list
//! them.

use crate::i18n::{t, tf};
use crate::tokens::{pad, radius, size, space, text};
use egui::text::Galley;
use egui::{Align2, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Ui, vec2};
use std::sync::Arc;
use zalor_model::group_tools::{
    Note, Poll, PollId, PollResults, Reminder, ReminderResponse, Repeat,
};
use zalor_model::{ConvId, State, Timestamp};

use super::forms::{WEEKDAY_KEYS, repeat_label};
use super::time::{utc_offset_s, when};
use super::{Intent, ToolDialog, ToolKind};
use crate::components::button::{Button, ButtonKind};
use crate::components::loading;
use crate::tokens::text as font_size;
use crate::{icons, input_mode, theme};

/// What the user did in a [`poll_widget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollAction {
    /// Clicked an option (toggle).
    Vote(i64),
    Unvote,
    /// Open the details (voters, add an option, lock).
    Details,
    /// Fetch the poll's details: its card in the log is due and the board does not have it.
    Load,
}

// ---- the poll card -----------------------------------------------------------------------------
//
// Zalo PC's poll card (picture-5 of the reference): the question, the deadline, a blue "N members
// voted" link, one tinted bar per option with its count at the right and a check on the options
// the account picked, and a "View votes" button. The log puts it in a white card of
// [`CARD_WIDTH`] with [`CARD_PAD`] of padding; the info panel and the details dialog draw the
// same content without the frame.

/// Width of the card in the log, padding included.
pub const CARD_WIDTH: f32 = 373.0;
/// Padding between the card's edge and its content.
pub const CARD_PAD: f32 = 12.0;
const TITLE_LINE: f32 = 26.0;
const SUBTITLE_LINE: f32 = 20.0;
const VOTERS_LINE: f32 = 20.0;
const ROW_HEIGHT: f32 = 37.0;
const ROW_GAP: f32 = 8.0;
const BUTTON_HEIGHT: f32 = 32.0;
/// Room right of the bars for the counts.
const COUNT_WIDTH: f32 = 30.0;

/// The line under a poll's question: when it finishes (or that it is closed), then the settings
/// that change how people vote.
fn poll_subtitle(poll: &Poll, results: &PollResults, card: bool) -> String {
    if card {
        return card_subtitle(poll);
    }
    let mut tags = Vec::new();
    if let Some(d) = poll.deadline {
        tags.push(tf("tools.finish_at", &[("when", &when(d))]));
    } else if poll.closed {
        tags.push(t("tools.closed_poll").to_owned());
    }
    if !poll.multi {
        tags.push(t("tools.single").to_owned());
    }
    if poll.anonymous {
        tags.push(t("tools.hidden_voters").to_owned());
    }
    if poll.hide_results && !results.visible {
        tags.push(t("tools.results_after").to_owned());
    }
    tags.join(" · ")
}

/// The settings line of the card in the log, as PC's `setting-poll` lists it (`WYKB`): only what
/// is on, in the order finish time, multiple options, hidden voters, hidden results.
fn card_subtitle(poll: &Poll) -> String {
    let mut tags = Vec::new();
    if let Some(d) = poll.deadline {
        tags.push(tf("tools.finish_at", &[("when", &when(d))]));
    }
    if poll.multi {
        tags.push(t("tools.choose_multiple").to_owned());
    }
    if poll.anonymous {
        tags.push(t("tools.hide_voters").to_owned());
    }
    if poll.hide_results {
        tags.push(t("tools.hide_results").to_owned());
    }
    tags.join(" · ")
}

/// How many options the card in the log lists (PC `display_options_msg_poll`).
const CARD_OPTIONS: usize = 3;

/// The card's button, as PC picks it (`TpFm`): "View votes" once the poll is closed or when the
/// results are hidden from someone who voted, "Change vote" after voting, else "Vote".
pub fn card_button(poll: &Poll) -> &'static str {
    if poll.closed || (poll.joined && poll.hide_results) {
        t("tools.view_votes")
    } else if poll.joined {
        t("tools.change_vote")
    } else {
        t("tools.vote")
    }
}

/// "* Remain N more options" under a card that lists only the first few.
fn remain_text(hidden: usize) -> String {
    let key = if hidden > 1 {
        "tools.remain_options"
    } else {
        "tools.remain_option"
    };
    tf(key, &[("n", &hidden.to_string())])
}

/// The "N members voted" text.
fn voters_text(results: &PollResults) -> String {
    match results.voters {
        0 => t("tools.no_votes").to_owned(),
        1 => t("tools.one_member_voted").to_owned(),
        n => tf("tools.members_voted", &[("n", &n.to_string())]),
    }
}

/// One line of `text` that ends in an ellipsis where it does not fit `width`.
fn one_line(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    color: egui::Color32,
    width: f32,
) -> Arc<Galley> {
    let mut job = crate::emoji_art::single_line(text, font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    painter.layout_job(job)
}

/// What [`poll_widget`] draws and where, measured once so the log can size the card first.
struct PollLayout {
    title: Arc<Galley>,
    subtitle: Option<Arc<Galley>>,
    voters: Arc<Galley>,
    options: Vec<Arc<Galley>>,
    /// "* Remain N more options" under the listed ones (the card in the log), with its top.
    remain: Option<(Arc<Galley>, f32)>,
    /// "N members voted" is drawn (a card with nobody voted has no such line) ...
    show_voters: bool,
    /// ... and ends in a caret that opens the voters (not in anonymous polls or while the
    /// results are hidden from someone who has not voted).
    caret: bool,
    subtitle_y: f32,
    voters_y: f32,
    voters_h: f32,
    rows_y: f32,
    row_h: f32,
    button_y: f32,
    button_h: f32,
    height: f32,
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass that places the card from the top down"
)]
fn layout(
    painter: &egui::Painter,
    p: &theme::Palette,
    poll: &Poll,
    results: &PollResults,
    width: f32,
    card: bool,
) -> PollLayout {
    let mut title = egui::text::LayoutJob::default();
    crate::emoji_art::append_text(
        &mut title,
        &poll.question,
        0.0,
        &egui::TextFormat::simple(theme::semibold(font_size::TITLE), p.text),
    );
    title.wrap.max_width = width;
    title.wrap.max_rows = 2;
    title.first_row_min_height = TITLE_LINE;
    for section in &mut title.sections {
        section.format.line_height = Some(TITLE_LINE);
    }
    let title = painter.layout_job(title);
    let mut y = title.size().y;
    let sub = poll_subtitle(poll, results, card);
    let (subtitle, subtitle_y) = if sub.is_empty() {
        (None, y)
    } else {
        let at = y + 3.0;
        y = at + SUBTITLE_LINE;
        (
            Some(one_line(
                painter,
                &sub,
                theme::regular(text::SMALL),
                p.text_secondary,
                width,
            )),
            at,
        )
    };
    let show_voters = !card || results.voters > 0;
    let caret = !card || !(poll.anonymous || poll.hide_results && !poll.joined);
    // Under a finger what is clicked is a target tall. On the card the voters and the options
    // are not: the whole card opens the details.
    let ctx = painter.ctx();
    let target = |compact| {
        if card {
            compact
        } else {
            input_mode::target(ctx, compact)
        }
    };
    let (voters_h, row_h) = (target(VOTERS_LINE), target(ROW_HEIGHT));
    let button_h = input_mode::target(ctx, BUTTON_HEIGHT);
    let voters_y = y + 15.0;
    let voters =
        painter.layout_no_wrap(voters_text(results), theme::regular(text::BODY), p.primary);
    let rows_y = voters_y + if show_voters { voters_h + 10.0 } else { 0.0 };
    let reserved = |voted: bool| 24.0 + if voted { 24.0 } else { 0.0 };
    let listed = if card { CARD_OPTIONS } else { usize::MAX };
    let options: Vec<Arc<Galley>> = results
        .rows
        .iter()
        .take(listed)
        .map(|row| {
            one_line(
                painter,
                &row.content,
                theme::regular(text::BODY),
                p.text,
                width - COUNT_WIDTH - reserved(row.voted),
            )
        })
        .collect();
    let rows = f32::from(u16::try_from(options.len()).unwrap_or(u16::MAX));
    let rows_height = if options.is_empty() {
        0.0
    } else {
        rows * row_h + (rows - 1.0) * ROW_GAP
    };
    let mut below = rows_y + rows_height;
    let hidden = results.rows.len().saturating_sub(options.len());
    let remain = (hidden > 0).then(|| {
        let at = below + 6.0;
        below = at + SUBTITLE_LINE;
        (
            painter.layout_no_wrap(
                remain_text(hidden),
                theme::regular(text::SMALL),
                p.text_secondary,
            ),
            at,
        )
    });
    let button_y = below + 9.0;
    PollLayout {
        title,
        subtitle,
        voters,
        options,
        remain,
        show_voters,
        caret,
        subtitle_y,
        voters_y,
        voters_h,
        rows_y,
        row_h,
        button_y,
        button_h,
        height: button_y + button_h,
    }
}

/// The height [`poll_widget`] takes `width` points wide, so the message log can size a poll
/// bubble before drawing it.
pub fn poll_widget_height(ui: &Ui, poll: &Poll, _now: Timestamp, width: f32) -> f32 {
    layout(
        ui.painter(),
        theme::palette(ui),
        poll,
        &poll.results(),
        width,
        false,
    )
    .height
}

/// The height [`poll_card`] takes `width` points wide.
pub fn poll_card_height(ui: &Ui, poll: &Poll, width: f32) -> f32 {
    layout(
        ui.painter(),
        theme::palette(ui),
        poll,
        &poll.results(),
        width,
        true,
    )
    .height
}

/// A small filled triangle pointing right: the "›" after "N members voted".
fn paint_arrow(painter: &egui::Painter, center: Pos2, color: egui::Color32) {
    painter.add(egui::Shape::convex_polygon(
        vec![
            center + vec2(-2.0, -4.0),
            center + vec2(-2.0, 4.0),
            center + vec2(3.0, 0.0),
        ],
        color,
        egui::Stroke::NONE,
    ));
}

/// A poll as Zalo PC draws it: see the section comment above. Usable in the message log (for
/// `group.poll` messages) as well as in the info panel and the details dialog; it is as wide as
/// `ui`'s available width.
pub fn poll_widget(ui: &mut Ui, poll: &Poll, now: Timestamp) -> Option<PollAction> {
    draw(ui, poll, now, false)
}

/// The card under a poll's newest message in the log (PC `TpFm`): the question and settings,
/// "N members voted", the first three options (not clickable) and a "Vote" / "Change vote" /
/// "View votes" button. Clicking anywhere on it opens the poll's details, where the vote is
/// made.
pub fn poll_card(ui: &mut Ui, poll: &Poll, now: Timestamp) -> Option<PollAction> {
    draw(ui, poll, now, true)
}

#[allow(clippy::too_many_lines, reason = "one widget, drawn in order")]
fn draw(ui: &mut Ui, poll: &Poll, now: Timestamp, card: bool) -> Option<PollAction> {
    let p = theme::palette(ui);
    let mut action = None;
    let open = poll.is_open(now) && !card;
    let results = poll.results();
    let width = ui.available_width();
    let l = layout(ui.painter(), p, poll, &results, width, card);
    let (rect, _) = ui.allocate_exact_size(vec2(width, l.height), Sense::hover());
    let at = |y: f32| Pos2::new(rect.min.x, rect.min.y + y);
    let painter = ui.painter().clone();
    // The whole card opens the details; what sits on it (below, added later) takes the click
    // first.
    if card
        && ui
            .interact(rect, ui.scope_id().with("card"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    {
        action = Some(PollAction::Details);
    }
    crate::emoji_art::paint_galley(&painter, at(0.0), &l.title, p.text);
    if let Some(sub) = &l.subtitle {
        crate::emoji_art::paint_galley(&painter, at(l.subtitle_y), sub, p.text_secondary);
    }
    // "N members voted ›" opens the voters.
    let voters = Rect::from_min_size(
        at(l.voters_y),
        vec2(
            l.voters.size().x + 22.0,
            if l.show_voters { l.voters_h } else { 0.0 },
        ),
    );
    if l.show_voters {
        painter.galley(
            Pos2::new(voters.min.x, voters.center().y - l.voters.size().y / 2.0),
            l.voters.clone(),
            egui::Color32::PLACEHOLDER,
        );
    }
    if l.show_voters && l.caret {
        paint_arrow(
            &painter,
            Pos2::new(voters.min.x + l.voters.size().x + 10.0, voters.center().y),
            p.primary,
        );
    }
    if ui
        .interact(voters, ui.scope_id().with("voters"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        action = Some(PollAction::Details);
    }
    // The options: a grey bar tinted blue up to the share of the voters.
    let bar_width = width - COUNT_WIDTH;
    for (i, row) in results.rows.iter().take(l.options.len()).enumerate() {
        let top = l.rows_y + f32::from(u16::try_from(i).unwrap_or(0)) * (l.row_h + ROW_GAP);
        let bar = Rect::from_min_size(at(top), vec2(bar_width, l.row_h));
        painter.rect_filled(bar, CornerRadius::same(radius::HAIR), p.quote_other);
        if results.visible && row.fraction > 0.0 {
            painter.rect_filled(
                Rect::from_min_size(bar.min, vec2(bar_width * row.fraction, l.row_h)),
                CornerRadius::same(radius::HAIR),
                p.quote_own,
            );
        }
        let text = &l.options[i];
        crate::emoji_art::paint_galley(
            &painter,
            Pos2::new(bar.min.x + 12.0, bar.center().y - text.size().y / 2.0),
            text,
            p.text,
        );
        if row.voted {
            let badge = Pos2::new(bar.max.x - 20.0, bar.center().y);
            painter.circle_filled(badge, 8.5, p.primary_fill);
            crate::widgets::paint_icon(&painter, badge, icons::CHECK, 11.0, p.on_primary);
        }
        if results.visible {
            painter.text(
                Pos2::new(rect.max.x, bar.center().y),
                Align2::RIGHT_CENTER,
                row.votes.to_string(),
                theme::regular(text::BODY),
                p.text,
            );
        }
        let response = ui.interact(
            bar,
            ui.scope_id().with(("option", row.id)),
            if open { Sense::click() } else { Sense::hover() },
        );
        if open
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            action = Some(PollAction::Vote(row.id));
        }
    }
    if let Some((remain, y)) = &l.remain {
        painter.galley(at(*y), remain.clone(), egui::Color32::PLACEHOLDER);
    }
    // "View votes": white, with a blue outline.
    let button = Rect::from_min_size(at(l.button_y), vec2(width, l.button_h));
    let response = ui
        .interact(button, ui.scope_id().with("view-votes"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    painter.rect_filled(
        button,
        CornerRadius::same(radius::HAIR),
        if response.hovered() {
            p.row_selected
        } else {
            p.surface
        },
    );
    painter.rect_stroke(
        button,
        CornerRadius::same(radius::HAIR),
        egui::Stroke::new(1.0, p.primary),
        egui::StrokeKind::Inside,
    );
    painter.text(
        button.center(),
        Align2::CENTER_CENTER,
        if card {
            card_button(poll)
        } else {
            t("tools.view_votes")
        },
        theme::semibold(font_size::SUBTITLE),
        p.primary,
    );
    if response.clicked() {
        action = Some(PollAction::Details);
    }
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
    /// Open it in the system's calendar app.
    Calendar,
}

/// `"Weekly · next 09:00 08/12/2026"`.
pub fn schedule_text(r: &Reminder, now: Timestamp) -> String {
    let mut text = when(r.start);
    if r.repeat != Repeat::None {
        text = format!("{text} · {}", repeat_label(r.repeat));
        if let Repeat::WeeklyOn(days) = r.repeat {
            let days: Vec<&str> = (0..7)
                .filter(|i| days & (1 << i) != 0)
                .map(|i| t(WEEKDAY_KEYS[i]))
                .collect();
            text = format!("{text} ({})", days.join(", "));
        }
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
            .font(theme::semibold(text::BODY))
            .color(p.text),
    );
    ui.label(
        RichText::new(format!("{} {}", icons::CLOCK, schedule_text(r, now)))
            .size(size::ICON_SMALL)
            .color(p.text_secondary),
    );
    if group && r.only_me {
        ui.label(
            RichText::new(t("tools.only_me"))
                .size(crate::theme::scaled(text::CAPTION))
                .color(p.text_secondary),
        );
    }
    ui.horizontal_wrapped(|ui| {
        if group && !r.only_me {
            // The chosen answer is the filled button.
            let answer = |ui: &mut Ui, label: String, chosen| {
                let kind = if chosen {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                };
                Button::new(kind, &label).show(ui).clicked()
            };
            let joined = r.my_response == ReminderResponse::Accepted;
            let declined = r.my_response == ReminderResponse::Declined;
            let join = tf("tools.join_n", &[("n", &r.accepted.to_string())]);
            if answer(ui, join, joined) {
                action = Some(ReminderAction::Join);
            }
            let decline = tf("tools.decline_n", &[("n", &r.declined.to_string())]);
            if answer(ui, decline, declined) {
                action = Some(ReminderAction::Decline);
            }
            if Button::text(t("tools.who")).show(ui).clicked() {
                action = Some(ReminderAction::Details);
            }
        }
        // A rule zalor does not understand would be lost.
        if cfg!(not(target_arch = "wasm32"))
            && r.repeat != Repeat::Custom
            && Button::text(t("tools.to_calendar"))
                .show(ui)
                .on_hover_text(t("tools.to_calendar_hint"))
                .clicked()
        {
            action = Some(ReminderAction::Calendar);
        }
        let edit = format!("{} {}", icons::PENCIL_SIMPLE, t("tools.edit"));
        if Button::text(&edit).show(ui).clicked() {
            action = Some(ReminderAction::Edit);
        }
        let delete = format!("{} {}", icons::X, t("common.delete"));
        if Button::text(&delete).show(ui).clicked() {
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
            ui.set_min_height(input_mode::target(ui.ctx(), 0.0));
            let mut job = egui::text::LayoutJob::default();
            if n.pinned {
                job.append(
                    &format!("{} ", icons::PUSH_PIN),
                    0.0,
                    egui::TextFormat::simple(FontId::proportional(size::ICON_SMALL), p.primary),
                );
            }
            job.append(
                &n.title,
                0.0,
                egui::TextFormat::simple(theme::regular(text::BODY), p.text),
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
                    .size(crate::theme::scaled(text::CAPTION))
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
        .inner_margin(egui::Margin::symmetric(pad::XL, pad::XS))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = space::XS;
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
        loading::compact(ui, Some(t("common.loading")));
        return false;
    };
    if let Some(e) = &board.error
        && !has
    {
        crate::components::note::muted(ui, tf("tools.err_load", &[("e", e.as_str())]));
        if Button::text(t("common.retry")).show(ui).clicked() {
            out.push(Intent::Reload { conv: conv.clone() });
        }
        return false;
    }
    if board.loading && !board.loaded {
        loading::compact(ui, Some(t("common.loading")));
        return false;
    }
    if !has {
        crate::components::note::muted(ui, empty);
    }
    has
}

fn create_link(ui: &mut Ui, label: &str) -> bool {
    Button::text(&format!("+ {label}")).show(ui).clicked()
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
                ui.add_space(space::S);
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
        PollAction::Load => Intent::Refresh {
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
        ReminderAction::Calendar => Intent::AddToCalendar { conv, id },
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
                ui.add_space(space::S);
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
                ui.add_space(space::S);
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
