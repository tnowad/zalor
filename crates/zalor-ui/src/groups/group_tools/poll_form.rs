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

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::scroll::finger_scroll;
use crate::components::switch::Switch;
use crate::components::tabs;
use crate::components::text_area::TextArea;
use crate::components::text_field::TextField;
use crate::components::touch_rows;
use crate::keyboard::Kind;
use crate::tokens::radius;
use crate::tokens::{size, space, text};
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
/// The narrowest the question column gets beside the settings column; with less room they
/// stack.
const LEFT_NARROWEST: f32 = 280.0;

/// The card's width: just the question column, or with the settings column beside it.
pub fn width(settings_open: bool) -> f32 {
    2.0 * SIDE + LEFT + if settings_open { GAP + RIGHT } else { 0.0 }
}

/// Heights of the two columns, top padding included: what the body takes at least.
const LEFT_HEIGHT: f32 = 326.0;
const RIGHT_HEIGHT: f32 = 348.0;
const ROW: f32 = 32.0;

/// The border of the inputs: between the card and its divider lines.
fn border(p: &Palette) -> Color32 {
    p.surface.lerp_to_gamma(p.divider, 0.7)
}

/// The hint inside an empty input.
fn hint(p: &Palette) -> Color32 {
    p.text_secondary.lerp_to_gamma(p.surface, 0.3)
}

fn label(ui: &mut Ui, text: &str, bold: bool) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        text,
        if bold {
            theme::semibold(text::SMALL)
        } else {
            theme::regular(text::SMALL)
        },
        p.text,
    );
}
/// The box of an input, in the focus colour while `focused`.
fn frame(ui: &Ui, rect: Rect, focused: bool) {
    let p = theme::palette(ui);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(radius::SMALL),
        Stroke::new(1.0, if focused { p.primary } else { border(p) }),
        StrokeKind::Inside,
    );
}

/// The question box, with the `n/200` counter at its bottom right.
fn question(ui: &mut Ui, form: &mut PollForm) {
    TextArea::new(
        "poll-question",
        t("tools.poll_question"),
        &mut form.draft.question,
    )
    .hint(t("tools.enter_question"))
    .rows(4)
    .char_limit(POLL_MAX_QUESTION)
    .counter()
    .show(ui);
}

/// The option inputs; returns the index to remove, if its × was clicked.
fn options(ui: &mut Ui, form: &mut PollForm) -> Option<usize> {
    let mut remove = None;
    let count = form.draft.options.len();
    let removable = count > POLL_MIN_OPTIONS;
    let height = crate::input_mode::target(ui.ctx(), size::CONTROL);
    let rows = |ui: &mut Ui, form: &mut PollForm, remove: &mut Option<usize>| {
        for (i, option) in form.draft.options.iter_mut().enumerate() {
            if i > 0 {
                ui.add_space(space::M);
            }
            let hint = tf("tools.option_n", &[("n", &(i + 1).to_string())]);
            ui.horizontal(|ui| {
                let gap = if removable { height + space::XS } else { 0.0 };
                ui.allocate_ui(vec2(ui.available_width() - gap, height), |ui| {
                    TextField::new(&format!("poll-option-{i}"), option)
                        .hint(&hint)
                        .char_limit(zalor_model::group_tools::POLL_MAX_OPTION)
                        .show(ui);
                });
                if removable {
                    ui.add_space(space::XS);
                    if IconButton::new(icons::X, t("common.remove"))
                        .show(ui)
                        .clicked()
                    {
                        *remove = Some(i);
                    }
                }
            });
        }
    };
    if count > 5 {
        let scrolled = egui::ScrollArea::vertical()
            .id_salt("poll-options")
            .max_height(5.0 * height + 4.0 * space::M)
            .auto_shrink([false, true])
            .show(ui, |ui| rows(ui, form, &mut remove));
        finger_scroll(ui, &scrolled);
    } else {
        rows(ui, form, &mut remove);
    }
    remove
}

/// "+ Add option": a blue link.
fn add_option(ui: &mut Ui) -> bool {
    let p = theme::palette(ui);
    let height = crate::input_mode::target(ui.ctx(), 20.0);
    let (rect, response) = ui.allocate_exact_size(vec2(140.0, height), Sense::click());
    crate::components::named(&response, || t("tools.add_option_link").to_owned());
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
        theme::semibold(text::TITLE),
        p.primary,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A [`Switch`] in `rect`. Returns whether it was clicked.
fn switch(ui: &mut Ui, rect: Rect, on: bool, enabled: bool, id: Id, name: &str) -> bool {
    let response = Switch::new(id, on)
        .label(name)
        .enabled(enabled)
        .show_at(ui, rect);
    enabled && response.clicked()
}

/// One setting: its text, an optional "?" with a tooltip, and the switch at the right.
fn setting(ui: &mut Ui, text: &str, tip: Option<&str>, value: &mut bool, enabled: bool) {
    let p = theme::palette(ui);
    // Under a finger the rows are as tall as the switch's target, so targets do not overlap.
    let height = crate::input_mode::target(ui.ctx(), ROW);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    // The switch takes 34 px at the right, and the "?" 22 px after the text.
    let room = width - 34.0 - 6.0 - if tip.is_some() { 22.0 } else { 0.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        theme::regular(text::SMALL),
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
            FontId::proportional(size::ICON_SMALL),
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
        text,
    ) {
        *value = !*value;
    }
}

fn divider(ui: &mut Ui) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.divider);
}

/// The deadline field: "No due date" or the picked time, with a calendar icon, opening the
/// picker below it.
fn deadline_field(ui: &mut Ui, form: &mut PollForm, now: Timestamp) {
    let p = theme::palette(ui);
    let size = vec2(
        ui.available_width(),
        crate::input_mode::target(ui.ctx(), 40.0),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let shown = if form.has_deadline {
        form.deadline.resolve(now).map(time::when)
    } else {
        None
    };
    let painter = ui.painter();
    crate::components::named(&response, || {
        shown.as_deref().unwrap_or(t("tools.no_due")).to_owned()
    });
    painter.text(
        Pos2::new(rect.min.x + 13.0, rect.center().y),
        Align2::LEFT_CENTER,
        shown.as_deref().unwrap_or(t("tools.no_due")),
        theme::regular(text::SMALL),
        if shown.is_some() { p.text } else { hint(p) },
    );
    painter.text(
        Pos2::new(rect.max.x - 14.0, rect.center().y),
        Align2::RIGHT_CENTER,
        icons::CALENDAR_BLANK,
        crate::theme::regular(text::HEADLINE),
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
    // Seven days of a finger target each, as far as the window allows.
    let screen = ui.ctx().content_rect();
    let cell = crate::input_mode::target(ui.ctx(), RIGHT / 7.0);
    let width = (7.0 * cell).min(screen.width() - 2.0 * space::XL);
    let scrolled = egui::ScrollArea::vertical()
        .id_salt("poll-picker")
        .max_height(screen.height() - 2.0 * space::XL)
        .show(ui, |ui| picker_body(ui, form, now, width));
    finger_scroll(ui, &scrolled);
}

fn picker_body(ui: &mut Ui, form: &mut PollForm, now: Timestamp, width: f32) {
    let p = theme::palette(ui);
    ui.set_width(width);
    ui.spacing_mut().item_spacing = vec2(space::S, space::S);
    touch_rows(ui);
    let chips = [Quick::In15, Quick::In30, Quick::TomorrowNine].map(|q| (Some(q), q.label()));
    let mut chosen = form.has_deadline.then_some(form.deadline.quick);
    if tabs::show_wrapped(ui, "poll-deadline", &chips, &mut chosen)
        && let Some(q) = chosen
    {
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
    let today = Local::now().date_naive();
    let picked = time::parse(&form.deadline.date, "00:00")
        .map(|d| d.date())
        .filter(|_| form.has_deadline);
    let (year, month) = form
        .picker_month
        .unwrap_or_else(|| month_of(picked.unwrap_or(today)));
    ui.horizontal(|ui| {
        let step = |ui: &mut Ui, icon: &str| Button::text(icon).show(ui).clicked();
        let mut shift = 0;
        if step(ui, icons::CARET_LEFT) {
            shift = -1;
        }
        let name = NaiveDate::from_ymd_opt(year, month, 1)
            .map(|d| d.format("%m/%Y").to_string())
            .unwrap_or_default();
        ui.allocate_ui_with_layout(
            vec2(
                width - 2.0 * crate::input_mode::target(ui.ctx(), 26.0) - 12.0,
                24.0,
            ),
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
            |ui| {
                ui.label(
                    RichText::new(name)
                        .font(theme::semibold(text::BODY))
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
    ui.spacing_mut().item_spacing = vec2(space::S, space::S);
    ui.horizontal(|ui| {
        let height = crate::input_mode::target(ui.ctx(), size::CONTROL);
        ui.allocate_ui(vec2(96.0, height), |ui| {
            TextField::new("poll-deadline-time", &mut form.deadline.time)
                .hint("HH:MM")
                .enabled(form.has_deadline)
                .kind(Kind::Time)
                .show(ui);
        });
        if Button::text(t("tools.no_due")).show(ui).clicked() {
            form.has_deadline = false;
        }
    });
    if form.has_deadline
        && form.deadline.quick == Quick::Other
        && time::parse(&form.deadline.date, &form.deadline.time).is_none()
    {
        crate::components::note::error(ui, t("tools.err_deadline"));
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
    let cell = ui.available_width() / 7.0;
    let height = crate::input_mode::target(ui.ctx(), 28.0);
    ui.spacing_mut().item_spacing = vec2(0.0, space::XXS);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for d in ["M", "T", "W", "T", "F", "S", "S"] {
            let (rect, _) = ui.allocate_exact_size(vec2(cell, 20.0), Sense::hover());
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                d,
                theme::regular(text::CAPTION),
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
                    vec2(cell, height),
                    if past { Sense::hover() } else { Sense::click() },
                );
                let chosen = picked == Some(day);
                let disc = Rect::from_center_size(rect.center(), vec2(26.0, 26.0));
                let painter = ui.painter();
                if chosen {
                    painter.circle_filled(disc.center(), 13.0, p.primary_fill);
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
                    theme::regular(text::SMALL),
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

/// The question column, `width` wide and at least `height` tall.
fn left(ui: &mut Ui, form: &mut PollForm, width: f32, height: f32) {
    ui.set_width(width);
    ui.set_min_height(height);
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.add_space(space::XL);
    label(ui, t("tools.poll_question"), false);
    ui.add_space(space::XS);
    question(ui, form);
    ui.add_space(space::XXL);
    label(ui, t("tools.options"), false);
    ui.add_space(space::XS);
    if let Some(i) = options(ui, form) {
        form.draft.options.remove(i);
    }
    ui.add_space(space::XL);
    if form.draft.options.len() < POLL_MAX_OPTIONS && add_option(ui) {
        form.draft.options.push(String::new());
    }
    if let Some(e) = &form.error {
        ui.add_space(space::S);
        crate::components::note::error(ui, e);
    }
    ui.add_space(space::L);
}

/// The settings column: the deadline, the advanced settings and the anonymous voting ones.
fn right(ui: &mut Ui, form: &mut PollForm, now: Timestamp, width: f32, height: f32) {
    ui.set_width(width);
    ui.set_min_height(height);
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.add_space(space::XL);
    label(ui, t("tools.set_deadline"), true);
    ui.add_space(space::M);
    deadline_field(ui, form, now);
    ui.add_space(space::M);
    divider(ui);
    ui.add_space(space::XL);
    label(ui, t("tools.advanced"), true);
    ui.add_space(space::S);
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
    ui.add_space(space::M);
    divider(ui);
    ui.add_space(space::XL);
    label(ui, t("tools.anonymous"), true);
    ui.add_space(space::S);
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

/// The width the footer's three buttons want side by side, at the usual text size.
const FOOTER_ONE_LINE: f32 = 230.0;

/// The footer: the gear, Cancel and Create. Returns `(gear, cancel, create)`.
fn footer(ui: &mut Ui, form: &PollForm, enabled: bool) -> (bool, bool, bool) {
    let p = theme::palette(ui);
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(line, 0.0, p.divider);
    let mut clicked = (false, false, false);
    ui.add_space(space::L);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(SIDE as i8, 0))
        .show(ui, |ui| {
            let gear = |ui: &mut Ui| {
                IconButton::new(icons::GEAR_SIX, t("tools.settings"))
                    .active(form.settings_open)
                    .show(ui)
                    .clicked()
            };
            let create = || Button::primary(t("tools.create_poll_button")).enabled(enabled);
            let cancel = || Button::secondary(t("common.cancel"));
            if ui.available_width() < FOOTER_ONE_LINE * theme::text_scale() {
                ui.spacing_mut().item_spacing.y = space::M;
                clicked.2 = create().full_width().show(ui).clicked();
                clicked.1 = cancel().full_width().show(ui).clicked();
                clicked.0 = gear(ui);
            } else {
                ui.horizontal(|ui| {
                    clicked.0 = gear(ui);
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(right, |ui| {
                        ui.spacing_mut().item_spacing.x = space::M;
                        clicked.2 = create().show(ui).clicked();
                        clicked.1 = cancel().show(ui).clicked();
                    });
                });
            }
        });
    clicked
}

/// Draws the dialog's scrolling body.
pub(super) fn show(ui: &mut Ui, form: &mut PollForm, now: Timestamp) {
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(SIDE as i8, 0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let room = ui.available_width();
            if form.settings_open && room >= LEFT_NARROWEST + GAP + RIGHT {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    let width = LEFT.min(room - GAP - RIGHT);
                    ui.vertical(|ui| left(ui, form, width, LEFT_HEIGHT));
                    ui.add_space(GAP);
                    ui.vertical(|ui| right(ui, form, now, RIGHT, RIGHT_HEIGHT));
                });
            } else {
                let width = LEFT.min(room);
                let height = if form.settings_open { 0.0 } else { LEFT_HEIGHT };
                ui.vertical(|ui| left(ui, form, width, height));
                if form.settings_open {
                    ui.vertical(|ui| right(ui, form, now, width, 0.0));
                    ui.add_space(space::L);
                }
            }
        });
}

/// Draws the dialog's footer. Returns what it decided.
pub(super) fn buttons(ui: &mut Ui, form: &mut PollForm, conv: &ConvId, now: Timestamp) -> Outcome {
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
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

    #[test]
    fn the_menus_of_the_poll_form_fit() {
        let now = zalor_model::Timestamp(1_700_000_000_000);
        let menus = crate::menu_check::menus_fit("poll form", 1, || {
            let mut form = PollForm {
                settings_open: true,
                has_deadline: true,
                ..PollForm::default()
            };
            move |ui: &mut egui::Ui| {
                egui::ScrollArea::vertical().show(ui, |ui| show(ui, &mut form, now));
            }
        });
        crate::menu_check::assert_opens(&menus, "In 15 minutes");
    }
}
