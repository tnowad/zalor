//! The "Create Poll" dialog, drawn like Zalo PC's (docs/re/group-tools.md §2.2).
//!
//! Two states of one card: 482 px wide with the question and the options, or 740 px wide with a
//! right column opened by the gear in the footer: the deadline, "Advanced Settings" and
//! "Anonymous voting". All of the settings are fields of [`zalor_model::group_tools::PollDraft`]:
//!
//! | Toggle | Field | PC request key |
//! |---|---|---|
//! | Pin conversation note | `pin` | `pinAct` |
//! | Multiple select | `multi` | `allow_multi_choices` |
//! | Approve add options | `allow_add` | `allow_add_new_option` |
//! | Hide results when not voted | `hide_results` | `is_hide_vote_preview` |
//! | Hide voters | `anonymous` | `is_anonymous` |
//! | Set deadline | `deadline` | `expired_time` |
//!
//! Whether the right column is open is kept for the session by [`super::GroupToolsUi`].

use crate::components::switch::Switch;
use chrono::{Datelike, Local, NaiveDate};
use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    vec2,
};
use zalor_model::group_tools::{POLL_MAX_OPTIONS, POLL_MAX_QUESTION, POLL_MIN_OPTIONS};
use zalor_model::{ConvId, Timestamp};

use super::forms::{Outcome, PollForm};
use super::time::{self, Quick, TimeInput};
use crate::i18n::{t, tf};
use crate::icons;
use crate::theme::{self, Palette};

/// Side padding of the card, the question column, the gap and the settings column.
const SIDE: f32 = 17.0;
const LEFT: f32 = 448.0;
const GAP: f32 = 26.0;
const RIGHT: f32 = 232.0;

/// The card's width: just the question column, or with the settings column beside it.
pub fn width(settings_open: bool) -> f32 {
    2.0 * SIDE + LEFT + if settings_open { GAP + RIGHT } else { 0.0 }
}

/// Heights of the two columns, top padding included: what the body takes at least.
const LEFT_HEIGHT: f32 = 326.0;
const RIGHT_HEIGHT: f32 = 348.0;
const FIELD_HEIGHT: f32 = 38.0;
const QUESTION_HEIGHT: f32 = 106.0;
const ROW: f32 = 32.0;
const BUTTON_HEIGHT: f32 = 40.0;
const FOOTER_HEIGHT: f32 = 69.0;

/// The border of the inputs: between the card and its divider lines.
fn border(p: &Palette) -> Color32 {
    p.surface.lerp_to_gamma(p.divider, 0.7)
}

/// The hint inside an empty input.
fn hint(p: &Palette) -> Color32 {
    p.text_secondary.lerp_to_gamma(p.surface, 0.3)
}

/// The hint of the single-line inputs: lighter.
fn light_hint(p: &Palette) -> Color32 {
    p.text_secondary.lerp_to_gamma(p.surface, 0.62)
}

fn label(ui: &mut Ui, text: &str, bold: bool) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        text,
        if bold {
            theme::semibold(13.5)
        } else {
            theme::regular(13.5)
        },
        p.text,
    );
}

/// Adds `edit` in `rect` without moving `ui`'s cursor (`Ui::put` would leave it at the rect's
/// bottom, inside the box).
fn edit_at(ui: &mut Ui, rect: Rect, edit: egui::TextEdit<'_>) -> egui::Response {
    ui.new_child(egui::UiBuilder::new().max_rect(rect))
        .add(edit)
}

/// The box of an input, in the focus colour while `focused`.
fn frame(ui: &Ui, rect: Rect, focused: bool) {
    let p = theme::palette(ui);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, if focused { p.primary } else { border(p) }),
        StrokeKind::Inside,
    );
}

/// The question box: a multi-line input with the `n/200` counter at its bottom right.
fn question(ui: &mut Ui, form: &mut PollForm) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(LEFT, QUESTION_HEIGHT), Sense::hover());
    let inner = Rect::from_min_max(rect.min + vec2(11.0, 17.0), rect.max - vec2(11.0, 34.0));
    let edit = edit_at(
        ui,
        inner,
        egui::TextEdit::multiline(&mut form.draft.question)
            .id_salt("poll-question")
            .font(theme::regular(14.5))
            .hint_text(
                RichText::new(t("tools.enter_question"))
                    .font(theme::regular(14.5))
                    .color(hint(p)),
            )
            .char_limit(POLL_MAX_QUESTION)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_rows(1)
            .desired_width(inner.width()),
    );
    frame(ui, rect, edit.has_focus());
    ui.painter().text(
        Pos2::new(rect.max.x - 11.0, rect.max.y - 20.0),
        Align2::RIGHT_CENTER,
        format!(
            "{}/{POLL_MAX_QUESTION}",
            form.draft.question.chars().count()
        ),
        theme::regular(12.0),
        p.text,
    );
}

/// The option inputs; returns the index to remove, if its × was clicked.
fn options(ui: &mut Ui, form: &mut PollForm) -> Option<usize> {
    let p = theme::palette(ui);
    let mut remove = None;
    let count = form.draft.options.len();
    let rows = |ui: &mut Ui, form: &mut PollForm, remove: &mut Option<usize>| {
        for (i, option) in form.draft.options.iter_mut().enumerate() {
            if i > 0 {
                ui.add_space(8.0);
            }
            let (rect, _) = ui.allocate_exact_size(vec2(LEFT, FIELD_HEIGHT), Sense::hover());
            let removable = count > POLL_MIN_OPTIONS;
            let inner = Rect::from_min_max(
                rect.min + vec2(12.0, 11.0),
                rect.max - vec2(if removable { 36.0 } else { 12.0 }, 7.0),
            );
            let edit = edit_at(
                ui,
                inner,
                egui::TextEdit::singleline(option)
                    .id_salt(("poll-option", i))
                    .font(theme::regular(13.5))
                    .hint_text(
                        RichText::new(tf("tools.option_n", &[("n", &(i + 1).to_string())]))
                            .font(theme::regular(13.5))
                            .color(light_hint(p)),
                    )
                    .char_limit(zalor_model::group_tools::POLL_MAX_OPTION)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(inner.width()),
            );
            frame(ui, rect, edit.has_focus());
            if removable {
                let at = Rect::from_center_size(
                    Pos2::new(rect.max.x - 20.0, rect.center().y),
                    vec2(24.0, 24.0),
                );
                let click = ui
                    .interact(at, ui.scope_id().with(("poll-option-x", i)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(t("common.remove"));
                ui.painter().text(
                    at.center(),
                    Align2::CENTER_CENTER,
                    icons::X,
                    FontId::proportional(15.0),
                    if click.hovered() {
                        p.text
                    } else {
                        p.text_secondary
                    },
                );
                if click.clicked() {
                    *remove = Some(i);
                }
            }
        }
    };
    if count > 5 {
        egui::ScrollArea::vertical()
            .id_salt("poll-options")
            .max_height(5.0 * FIELD_HEIGHT + 4.0 * 8.0)
            .auto_shrink([false, true])
            .show(ui, |ui| rows(ui, form, &mut remove));
    } else {
        rows(ui, form, &mut remove);
    }
    remove
}

/// "+ Add option": a blue link.
fn add_option(ui: &mut Ui) -> bool {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(140.0, 20.0), Sense::click());
    let painter = ui.painter();
    // A heavier plus than the icon font has.
    let at = Pos2::new(rect.min.x + 15.0, rect.center().y);
    let stroke = Stroke::new(2.0, p.primary);
    painter.line_segment([at - vec2(7.5, 0.0), at + vec2(7.5, 0.0)], stroke);
    painter.line_segment([at - vec2(0.0, 7.5), at + vec2(0.0, 7.5)], stroke);
    painter.text(
        Pos2::new(rect.min.x + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        t("tools.add_option_link"),
        theme::semibold(16.0),
        p.primary,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A [`Switch`] in `rect`. Returns whether it was clicked.
fn switch(ui: &mut Ui, rect: Rect, on: bool, enabled: bool, id: Id) -> bool {
    let response = Switch::new(id, on).enabled(enabled).show_at(ui, rect);
    enabled && response.clicked()
}

/// One setting: its text, an optional "?" with a tooltip, and the switch at the right.
fn setting(ui: &mut Ui, text: &str, tip: Option<&str>, value: &mut bool, enabled: bool) {
    let p = theme::palette(ui);
    // Under a finger the rows are as tall as the switch's target, so targets do not overlap.
    let height = crate::input_mode::target(ui.ctx(), ROW);
    let (rect, _) = ui.allocate_exact_size(vec2(RIGHT, height), Sense::hover());
    // The switch takes 34 px at the right, and the "?" 22 px after the text.
    let room = RIGHT - 34.0 - 6.0 - if tip.is_some() { 22.0 } else { 0.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        theme::regular(13.5),
        if enabled { p.text } else { p.text_secondary },
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = ui.painter().layout_job(job);
    let mut x = rect.min.x;
    let w = galley.size().x;
    ui.painter().galley(
        Pos2::new(x, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    x += w;
    if let Some(tip) = tip {
        let at = Rect::from_center_size(Pos2::new(x + 10.0, rect.center().y), vec2(16.0, 16.0));
        let help = ui.interact(at, ui.scope_id().with(("poll-help", text)), Sense::hover());
        ui.painter().text(
            at.center(),
            Align2::CENTER_CENTER,
            icons::QUESTION,
            FontId::proportional(15.0),
            p.text,
        );
        help.on_hover_text(tip);
    }
    let track = Rect::from_center_size(
        Pos2::new(rect.max.x - 19.0, rect.center().y),
        vec2(34.0, 20.0),
    );
    if switch(
        ui,
        track,
        *value,
        enabled,
        ui.scope_id().with(("poll-switch", text)),
    ) {
        *value = !*value;
    }
}

fn divider(ui: &mut Ui) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(RIGHT, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.divider);
}

/// The deadline field: "No due date" or the picked time, with a calendar icon, opening the
/// picker below it.
fn deadline_field(ui: &mut Ui, form: &mut PollForm, now: Timestamp) {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(RIGHT, 40.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let shown = if form.has_deadline {
        form.deadline.resolve(now).map(time::when)
    } else {
        None
    };
    let painter = ui.painter();
    painter.text(
        Pos2::new(rect.min.x + 13.0, rect.center().y),
        Align2::LEFT_CENTER,
        shown.as_deref().unwrap_or(t("tools.no_due")),
        theme::regular(13.5),
        if shown.is_some() { p.text } else { hint(p) },
    );
    painter.text(
        Pos2::new(rect.max.x - 14.0, rect.center().y),
        Align2::RIGHT_CENTER,
        icons::CALENDAR_BLANK,
        FontId::proportional(19.0),
        p.text_secondary,
    );
    frame(ui, rect, response.has_focus());
    egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(egui::RectAlign::BOTTOM_START)
        .show(|ui| picker(ui, form, now));
}

/// `(year, month)` of `date`.
fn month_of(date: NaiveDate) -> (i32, u32) {
    (date.year(), date.month())
}

/// The picker: the time chips, a month calendar and the time of day.
fn picker(ui: &mut Ui, form: &mut PollForm, now: Timestamp) {
    let p = theme::palette(ui);
    ui.set_width(RIGHT);
    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
    ui.horizontal_wrapped(|ui| {
        for q in [Quick::In15, Quick::In30, Quick::TomorrowNine] {
            let active = form.has_deadline && form.deadline.quick == q;
            if ui.selectable_label(active, q.label()).clicked() {
                let chip = TimeInput {
                    quick: q,
                    ..form.deadline.clone()
                };
                if let Some(at) = chip.resolve(now) {
                    form.deadline = TimeInput::at(at, q);
                    form.has_deadline = true;
                    form.picker_month = None;
                }
            }
        }
    });
    let today = Local::now().date_naive();
    let picked = time::parse(&form.deadline.date, "00:00")
        .map(|d| d.date())
        .filter(|_| form.has_deadline);
    let (year, month) = form
        .picker_month
        .unwrap_or_else(|| month_of(picked.unwrap_or(today)));
    ui.horizontal(|ui| {
        let step = |ui: &mut Ui, icon: &str| {
            ui.add(
                egui::Button::new(icon)
                    .frame(false)
                    .min_size(vec2(26.0, 24.0)),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        };
        let mut shift = 0;
        if step(ui, icons::CARET_LEFT) {
            shift = -1;
        }
        let name = NaiveDate::from_ymd_opt(year, month, 1)
            .map(|d| d.format("%m/%Y").to_string())
            .unwrap_or_default();
        ui.allocate_ui_with_layout(
            vec2(RIGHT - 2.0 * 26.0 - 12.0, 24.0),
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
            |ui| {
                ui.label(
                    RichText::new(name)
                        .font(theme::semibold(14.0))
                        .color(p.text),
                )
            },
        );
        if step(ui, icons::CARET_RIGHT) {
            shift = 1;
        }
        if shift != 0 {
            form.picker_month = Some(time::shift_month(year, month, shift));
        }
    });
    calendar(ui, form, year, month, today, picked);
    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
    ui.horizontal(|ui| {
        ui.add_enabled_ui(form.has_deadline, |ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut form.deadline.time)
                    .id_salt("poll-deadline-time")
                    .hint_text("HH:MM")
                    .desired_width(64.0),
            );
            crate::keyboard::set(&field, crate::keyboard::Kind::Time);
        });
        if ui.link(t("tools.no_due")).clicked() {
            form.has_deadline = false;
        }
    });
    if form.has_deadline
        && form.deadline.quick == Quick::Other
        && time::parse(&form.deadline.date, &form.deadline.time).is_none()
    {
        ui.label(
            RichText::new(t("tools.err_deadline"))
                .size(12.0)
                .color(p.error),
        );
    }
}

/// The weekday letters and the weeks of `month`; a click on a day that is not past picks it.
fn calendar(
    ui: &mut Ui,
    form: &mut PollForm,
    year: i32,
    month: u32,
    today: NaiveDate,
    picked: Option<NaiveDate>,
) {
    let p = theme::palette(ui);
    let cell = RIGHT / 7.0;
    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for d in ["M", "T", "W", "T", "F", "S", "S"] {
            let (rect, _) = ui.allocate_exact_size(vec2(cell, 20.0), Sense::hover());
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                d,
                theme::regular(12.0),
                p.text_secondary,
            );
        }
    });
    for week in time::month_grid(year, month) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for day in week {
                let in_month = day.month() == month;
                let past = day < today;
                let (rect, response) = ui.allocate_exact_size(
                    vec2(cell, 28.0),
                    if past { Sense::hover() } else { Sense::click() },
                );
                let chosen = picked == Some(day);
                let disc = Rect::from_center_size(rect.center(), vec2(26.0, 26.0));
                let painter = ui.painter();
                if chosen {
                    painter.circle_filled(disc.center(), 13.0, p.primary);
                } else if day == today {
                    painter.circle_stroke(disc.center(), 12.5, Stroke::new(1.0, p.primary));
                } else if response.hovered() && !past {
                    painter.circle_filled(disc.center(), 13.0, p.row_hover);
                }
                let color = if chosen {
                    p.on_primary
                } else if past || !in_month {
                    hint(p)
                } else {
                    p.text
                };
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    day.day().to_string(),
                    theme::regular(13.0),
                    color,
                );
                if !past
                    && response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                {
                    if !form.has_deadline
                        || time::parse(&form.deadline.date, &form.deadline.time).is_none()
                    {
                        form.deadline = TimeInput::default();
                    }
                    form.deadline.quick = Quick::Other;
                    form.deadline.date = day.format("%d/%m/%Y").to_string();
                    form.has_deadline = true;
                }
            }
        });
    }
}

/// Whether the draft has what Create needs: a question and two options.
pub(super) fn ready(form: &PollForm) -> bool {
    !form.draft.question.trim().is_empty()
        && form
            .draft
            .options
            .iter()
            .filter(|o| !o.trim().is_empty())
            .count()
            >= POLL_MIN_OPTIONS
}

/// The question column.
fn left(ui: &mut Ui, form: &mut PollForm) {
    ui.set_width(LEFT);
    ui.set_min_height(LEFT_HEIGHT);
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.add_space(16.0);
    label(ui, t("tools.poll_question"), false);
    ui.add_space(4.0);
    question(ui, form);
    ui.add_space(24.0);
    label(ui, t("tools.options"), false);
    ui.add_space(4.0);
    if let Some(i) = options(ui, form) {
        form.draft.options.remove(i);
    }
    ui.add_space(17.0);
    if form.draft.options.len() < POLL_MAX_OPTIONS && add_option(ui) {
        form.draft.options.push(String::new());
    }
    if let Some(e) = &form.error {
        let p = theme::palette(ui);
        ui.add_space(6.0);
        ui.label(RichText::new(e).size(13.0).color(p.error));
    }
    ui.add_space(11.0);
}

/// The settings column: the deadline, the advanced settings and the anonymous voting ones.
fn right(ui: &mut Ui, form: &mut PollForm, now: Timestamp) {
    ui.set_width(RIGHT);
    ui.set_min_height(RIGHT_HEIGHT);
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.add_space(16.0);
    label(ui, t("tools.set_deadline"), true);
    ui.add_space(8.0);
    deadline_field(ui, form, now);
    ui.add_space(10.0);
    divider(ui);
    ui.add_space(15.0);
    label(ui, t("tools.advanced"), true);
    ui.add_space(5.0);
    setting(ui, t("tools.pin_note"), None, &mut form.draft.pin, true);
    setting(
        ui,
        t("tools.multi_select"),
        Some(t("tools.tip_multi")),
        &mut form.draft.multi,
        true,
    );
    // PC sends "allow adding options" only for polls that show their results.
    let can_add = !form.draft.hide_results;
    let mut add = form.draft.allow_add && can_add;
    setting(
        ui,
        t("tools.approve_add"),
        Some(t("tools.tip_add")),
        &mut add,
        can_add,
    );
    if can_add {
        form.draft.allow_add = add;
    }
    ui.add_space(7.0);
    divider(ui);
    ui.add_space(15.0);
    label(ui, t("tools.anonymous"), true);
    ui.add_space(5.0);
    setting(
        ui,
        t("tools.hide_results"),
        Some(t("tools.tip_hide_results")),
        &mut form.draft.hide_results,
        true,
    );
    setting(
        ui,
        t("tools.hide_voters"),
        Some(t("tools.tip_hide_voters")),
        &mut form.draft.anonymous,
        true,
    );
}

/// A footer button: `fill` behind `text`, 40 px tall.
fn button(
    ui: &mut Ui,
    rect: Rect,
    text: &str,
    fill: Color32,
    color: Color32,
    font: FontId,
    enabled: bool,
) -> bool {
    let response = ui.interact(
        rect,
        ui.scope_id().with(("poll-button", text)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && response.hovered();
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(4),
        if hovered {
            fill.gamma_multiply(0.92)
        } else {
            fill
        },
    );
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, font, color);
    enabled
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

/// The footer: the gear, Cancel and Create. Returns `(gear, cancel, create)`.
fn footer(ui: &mut Ui, form: &PollForm, enabled: bool) -> (bool, bool, bool) {
    let p = theme::palette(ui);
    let w = width(form.settings_open);
    let (rect, _) = ui.allocate_exact_size(vec2(w, FOOTER_HEIGHT), Sense::hover());
    ui.painter()
        .rect_filled(Rect::from_min_size(rect.min, vec2(w, 1.0)), 0.0, p.divider);
    let top = rect.min.y + 15.0;
    // 113 px, or the label and 20 px each side when it is longer ("Tạo bình chọn").
    let label = ui
        .painter()
        .layout_no_wrap(
            t("tools.create_poll_button").to_owned(),
            theme::regular(16.0),
            p.text,
        )
        .size()
        .x;
    let create_width = (label + 40.0).max(113.0);
    let create = Rect::from_min_size(
        Pos2::new(rect.max.x - SIDE - create_width, top),
        vec2(create_width, BUTTON_HEIGHT),
    );
    let cancel = Rect::from_min_size(
        Pos2::new(create.min.x - 15.0 - 82.0, top),
        vec2(82.0, BUTTON_HEIGHT),
    );
    let gear = Rect::from_min_size(Pos2::new(rect.min.x + SIDE, top), vec2(40.0, BUTTON_HEIGHT));
    let gear_click = ui
        .interact(gear, ui.scope_id().with("poll-gear"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("tools.settings"));
    if form.settings_open {
        ui.painter()
            .rect_filled(gear, CornerRadius::same(4), p.row_selected);
    } else if gear_click.hovered() {
        ui.painter()
            .rect_filled(gear, CornerRadius::same(4), p.row_hover);
    }
    ui.painter().text(
        gear.center(),
        Align2::CENTER_CENTER,
        icons::GEAR_SIX,
        FontId::proportional(27.0),
        if form.settings_open {
            p.primary
        } else {
            p.text
        },
    );
    let neutral = p.surface.lerp_to_gamma(p.text, 0.1);
    let cancelled = button(
        ui,
        cancel,
        t("common.cancel"),
        neutral,
        p.text,
        theme::semibold(15.0),
        true,
    );
    let created = button(
        ui,
        create,
        t("tools.create_poll_button"),
        if enabled {
            p.primary
        } else {
            p.primary.lerp_to_gamma(p.surface, 0.68)
        },
        if enabled { p.on_primary } else { p.surface },
        theme::regular(16.0),
        enabled,
    );
    (gear_click.clicked(), cancelled, created)
}

/// Draws the dialog body. Returns what it decided.
pub(super) fn show(ui: &mut Ui, form: &mut PollForm, conv: &ConvId, now: Timestamp) -> Outcome {
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(SIDE as i8, 0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.vertical(|ui| left(ui, form));
                if form.settings_open {
                    ui.add_space(GAP);
                    ui.vertical(|ui| right(ui, form, now));
                }
            });
        });
    let (gear, cancel, create) = footer(ui, form, ready(form));
    if gear {
        form.settings_open = !form.settings_open;
    }
    if cancel {
        return Outcome::Close;
    }
    if create {
        match form.submit(conv, now) {
            Ok(command) => return Outcome::Send(command),
            Err(e) => form.error = Some(e),
        }
    }
    Outcome::Open
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switches' 44 pt targets must not reach into the next row.
    #[test]
    fn setting_rows_are_apart_by_a_finger_target() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
        let mut pitch = 0.0;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let top = ui.cursor().min.y;
            setting(ui, "a", None, &mut false, true);
            pitch = ui.cursor().min.y - top;
        })
        .textures_delta
        .clear();
        assert!(pitch >= 44.0, "{pitch}");
    }
}
