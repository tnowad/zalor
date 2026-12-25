//! Disappearing messages in the window ([`zalor_model::vanish`]): the info panel's row, the TTL
//! picker, the one-time introduction, the line that tells a change and the countdown mark.
//!
//! The original (`compact-app-pc`): the row is `chat-box-info-ttl` (`mr`, title
//! `STR_VANISH_MSGS`, description the humanized time, a disabled look with the reason when it
//! cannot be changed); the picker is the `TTL_PICKER` modal (`C`: title `STR_SET_TTL`, 336 wide,
//! one radio per duration, Confirm disabled until the choice differs); the line is `ni`
//! (stopwatch icon, who, `STR_SET_TTL_INFO` or `STR_STOP_TTL_INFO`, a "Change" link); the
//! countdown mark is `e5U2` (an 8-step circle, tooltip `STR_DISAPPEARING_AFTER`).

use crate::tokens::{pad, text};
use std::time::Duration;

use egui::{Align2, Color32, Context, Id, Pos2, Rect, Sense, Shape, Stroke, Ui, vec2};
use zalor_model::vanish::{DURATIONS_MS, Denied, Unit, humanize, parse_event_id, progress};
use zalor_model::{ConvId, Message, MsgId, State, Timestamp};

use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::radio;
use crate::i18n::{t, tf};
use crate::tokens::space;
use crate::{icons, modal, theme};

const BUS: &str = "zalor-vanish-requests";

/// How often the expired messages are looked for and the countdown marks redrawn.
const TICK: Duration = Duration::from_secs(1);

/// `Phosphor` stopwatch, the original's `icon-outline-stopwatch`.
pub const STOPWATCH: &str = icons::STOPWATCH;

/// The text of a duration in the language of the app: moment's `humanize` with the bundle's
/// thresholds, "Never" for 0 (`qQ5U` `c`).
pub fn duration_text(ms: i64) -> String {
    match humanize(ms) {
        Some((n, unit)) => unit_text(n, unit),
        None => t("vanish.never").to_owned(),
    }
}

/// The time left of a message ("Disappearing after $0$"): `humanize` of what remains, never
/// "Never" (`Z`: `c(max(ms, 0), locale, false)`).
pub fn countdown_text(remaining_ms: i64) -> String {
    let (n, unit) = humanize(remaining_ms.max(1)).unwrap_or((1, Unit::Second));
    unit_text(n, unit)
}

fn unit_text(n: i64, unit: Unit) -> String {
    let key = match (unit, n == 1) {
        (Unit::Second, true) => "vanish.unit.second_one",
        (Unit::Second, false) => "vanish.unit.second_many",
        (Unit::Minute, true) => "vanish.unit.minute_one",
        (Unit::Minute, false) => "vanish.unit.minute_many",
        (Unit::Hour, true) => "vanish.unit.hour_one",
        (Unit::Hour, false) => "vanish.unit.hour_many",
        (Unit::Day, true) => "vanish.unit.day_one",
        (Unit::Day, false) => "vanish.unit.day_many",
        (Unit::Month, true) => "vanish.unit.month_one",
        (Unit::Month, false) => "vanish.unit.month_many",
        (Unit::Year, true) => "vanish.unit.year_one",
        (Unit::Year, false) => "vanish.unit.year_many",
    };
    tf(key, &[("n", &n.to_string())])
}

/// Asks the window to open the picker for `conv` (the info panel's row, a line's "Change").
pub fn request(ctx: &Context, conv: &ConvId) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<ConvId>>(Id::NULL.with(BUS))
            .push(conv.clone());
    });
    ctx.request_repaint();
}

fn take_requests(ctx: &Context) -> Vec<ConvId> {
    ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<ConvId>>(Id::NULL.with(BUS))))
}

/// The open picker.
struct Picker {
    conv: ConvId,
    /// The chosen duration.
    selected: i64,
}

/// The windows of disappearing messages and the clock that deletes the expired ones.
#[derive(Default)]
pub struct VanishUi {
    picker: Option<Picker>,
    last_tick: i64,
}

impl VanishUi {
    /// One frame: opens what was asked for, draws the picker and the introduction, and once a
    /// second deletes the messages whose time is up.
    pub fn show(&mut self, ctx: &Context, core: &mut crate::model::ModelCore) {
        for conv in take_requests(ctx) {
            let state = core.state();
            if state.conversation(&conv).is_some() && state.ttl_denied(&conv).is_none() {
                self.picker = Some(Picker {
                    selected: state.conv_ttl(&conv),
                    conv,
                });
            }
        }
        self.tick(ctx, core);
        self.show_picker(ctx, core);
        if core.state().vanish().intro_due() {
            let mut done = false;
            let ((), closed) = modal::show(
                ctx,
                "vanish-intro",
                t("vanish.intro_title"),
                400.0,
                true,
                |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(pad::XL))
                        .show(ui, |ui| {
                            ui.label(t("vanish.intro_p1"));
                            ui.add_space(space::S);
                            ui.label(t("vanish.intro_p2"));
                            ui.add_space(space::L);
                            done = Button::primary(t("vanish.got_it")).show(ui).clicked();
                        });
                },
            );
            if done || closed {
                core.state_mut().vanish_intro_done();
            }
        }
    }

    fn tick(&mut self, ctx: &Context, core: &mut crate::model::ModelCore) {
        // A search's copies expire too, also with no message on a timer anywhere else.
        if !core.state().vanish().any_message() && core.state().next_vanish_ms().is_none() {
            return;
        }
        let now = crate::time_fmt::now().millis();
        if now - self.last_tick >= 1000 {
            self.last_tick = now;
            let gone = core.state_mut().sweep_vanished(now);
            core.dispatch_all(gone);
        }
        ctx.request_repaint_after(TICK);
    }

    fn show_picker(&mut self, ctx: &Context, core: &mut crate::model::ModelCore) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let state = core.state();
        let Some(current) = state
            .conversation(&picker.conv)
            .filter(|_| state.ttl_denied(&picker.conv).is_none())
            .map(|_| state.conv_ttl(&picker.conv))
        else {
            self.picker = None;
            return;
        };
        let selected = &mut picker.selected;
        let id = "vanish-picker";
        let (choice, ()) = ConfirmDialog::new(id, t("vanish.set_title"), t("vanish.confirm"))
            .width(336.0)
            .enabled(*selected != current)
            .show(ctx, |ui| {
                let durations = DURATIONS_MS.map(|ms| (ms, duration_text(ms)));
                radio::show(ui, id, &durations, selected);
            });
        let (conv, selected) = (picker.conv.clone(), picker.selected);
        match choice {
            Some(Choice::Confirm) => {
                self.picker = None;
                let command = core.state_mut().set_conv_ttl(&conv, selected);
                core.dispatch_all(command);
            }
            Some(Choice::Cancel) => self.picker = None,
            None => {}
        }
    }
}

/// The info panel's "Disappearing messages" row (`mr`): the stopwatch, the title and under it
/// the time, or why it cannot be changed. A click opens the picker when it can.
pub fn info_row(ui: &mut Ui, state: &State, conv: &ConvId) {
    let p = theme::palette(ui);
    let ttl = state.conv_ttl(conv);
    let denied = state.ttl_denied(conv);
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 60.0),
        if denied.is_none() {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, denied.is_none(), t("vanish.title"))
    });
    crate::components::focus_ring(ui, &response, rect, 0.0, p.primary);
    if denied.is_none() && response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.row_hover);
    }
    let (title, desc) = (p.text, p.text_secondary);
    let (title, desc) = if denied.is_some() && ttl == 0 {
        (desc, desc)
    } else {
        (title, desc)
    };
    crate::widgets::thin_glyph(
        ui.painter(),
        Pos2::new(rect.min.x + 29.0, rect.center().y),
        STOPWATCH,
        24.0,
        title,
    );
    ui.painter().text(
        Pos2::new(rect.min.x + 49.0, rect.center().y - 9.0),
        Align2::LEFT_CENTER,
        t("vanish.title"),
        theme::regular(text::BODY),
        title,
    );
    let text = if denied.is_none() || ttl > 0 {
        duration_text(ttl)
    } else if denied == Some(Denied::NotOwner) {
        t("vanish.only_owner").to_owned()
    } else {
        String::new()
    };
    ui.painter().text(
        Pos2::new(rect.min.x + 49.0, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        text,
        theme::regular(text::CAPTION),
        desc,
    );
    if denied.is_none()
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    {
        request(&ui.ctx().clone(), conv);
    }
}

/// How a ttl line is drawn: the text, where the actor's name starts and ends, and whether it
/// ends with a "Change" link.
pub struct EventLine {
    pub text: String,
    pub bold: Option<std::ops::Range<usize>>,
    pub change: bool,
}

/// The line of a ttl change in the language of the app (`ni`), or `None` when `m` is not one.
pub fn event_line(state: &State, m: &Message) -> Option<EventLine> {
    let (ttl, sub, actor) = parse_event_id(m.server_id.as_ref()?)?;
    let me = state
        .account()
        .is_some_and(|a| a.user_id.as_str() == actor.as_str());
    let who = if me {
        t("chats.you").to_owned()
    } else {
        state.display_name(&actor).to_owned()
    };
    // The log shows the open conversation, whose setting a "Change" link would open.
    let conv_can = state
        .active()
        .is_some_and(|conv| state.ttl_denied(conv).is_none());
    let (text, bold, change) = match sub {
        1 => (t("vanish.community").to_owned(), None, false),
        2 if me => (t("vanish.zbiz").to_owned(), None, false),
        3 if me => (t("vanish.owner_changed_you").to_owned(), None, conv_can),
        3 => (t("vanish.owner_changed_other").to_owned(), None, false),
        _ if ttl > 0 => (
            tf(
                "vanish.line_set",
                &[("who", &who), ("t", &duration_text(ttl))],
            ),
            Some(0..who.len()),
            conv_can,
        ),
        _ => (
            tf("vanish.line_stop", &[("who", &who)]),
            Some(0..who.len()),
            false,
        ),
    };
    Some(EventLine { text, bold, change })
}

/// Whether the line `id` turned the time on (`Some(true)`) or off, for the separator above it.
pub fn separator_of(id: Option<&MsgId>) -> Option<bool> {
    let (ttl, sub, _) = parse_event_id(id?)?;
    (sub == 0).then_some(ttl > 0)
}

/// Draws the countdown circle of a message at `center`: an outline with the remaining part
/// filled in `progress`/8 of a turn from the top (`EDDK`, 8 steps).
pub fn paint_countdown(ui: &Ui, center: Pos2, radius: f32, steps: u8, color: Color32) {
    let painter = ui.painter();
    painter.circle_stroke(center, radius, Stroke::new(1.2, color));
    if steps == 0 {
        return;
    }
    let sweep = f32::from(steps.min(8)) / 8.0 * std::f32::consts::TAU;
    let inner = radius - 1.8;
    let mut points = vec![center];
    let n = 12;
    for i in 0..=n {
        #[expect(clippy::cast_precision_loss, reason = "at most 12")]
        let a = -std::f32::consts::FRAC_PI_2 + sweep * (i as f32 / n as f32);
        points.push(center + vec2(a.cos(), a.sin()) * inner);
    }
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

/// The countdown mark of a message at `rect` (a circle `rect.width()` wide), with its tooltip.
pub fn countdown_mark(ui: &Ui, id: Id, rect: Rect, ttl_ms: i64, ts: Timestamp, color: Color32) {
    let now = crate::time_fmt::now().millis();
    let steps = progress(ttl_ms, ts, now);
    paint_countdown(ui, rect.center(), rect.width() / 2.0 - 0.6, steps, color);
    let tip = tf(
        "vanish.after",
        &[(
            "t",
            &countdown_text(zalor_model::vanish::remaining_ms(ttl_ms, ts, now)),
        )],
    );
    ui.interact(rect.expand(3.0), id, Sense::hover())
        .on_hover_text(tip);
    ui.ctx().request_repaint_after(TICK);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_works_under_a_finger_at_every_size() {
        use zalor_model::{ClientEvent, Conversation, ConversationKind, UserId};
        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let conv = ConvId::new("u:7");
        model
            .lock()
            .apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                conv.clone(),
                ConversationKind::Direct {
                    peer: UserId::new("7"),
                },
                "Lan",
            )]));
        let mut vanish = VanishUi {
            picker: Some(Picker { conv, selected: 0 }),
            last_tick: 0,
        };
        crate::responsive_tests::fits_a_finger("disappearing messages", |ui| {
            vanish.show(ui.ctx(), &mut model.lock());
        });
        assert!(vanish.picker.is_some(), "the chat may set it");
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_introduction_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut vanish = VanishUi::default();
        core.apply(zalor_model::ClientEvent::Vanish(
            zalor_model::VanishEvent::Changed(zalor_model::TtlChange {
                conv: zalor_model::ConvId::new("u:2"),
                ttl_ms: 86_400_000,
                actor: zalor_model::UserId::new("me"),
                ts: zalor_model::Timestamp(1),
                sub_act: 0,
                show_line: false,
            }),
        ));
        fits_a_finger("vanish-intro", |ui| {
            vanish.show(ui.ctx(), &mut core);
        });
    }
}
