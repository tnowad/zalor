//! "Snooze": a chat or a message until tonight, tomorrow morning, next week or a chosen time.
//! The dialog is asked for from the row menu and the message menu ([`request`]).

use std::sync::Arc;

use chrono::{Datelike, Duration, NaiveDateTime};
use egui::{Context, Id, RichText};
use zalor_model::organizer::arrange::Arrangement;
use zalor_model::{ConvId, MsgId, Timestamp, UserId};

use crate::components::button::Button;
use crate::components::dialog;
use crate::components::text_field::TextField;
use crate::group_tools::time::{from_local, parse, when};
use crate::i18n::{t, tf};
use crate::keyboard::Kind;
use crate::model::ModelCore;
use crate::tokens::{size, space, text};
use crate::{input_mode, modal};

/// One of the ready-made times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Preset {
    Tonight,
    Tomorrow,
    NextWeek,
}

impl Preset {
    pub const ALL: [Self; 3] = [Self::Tonight, Self::Tomorrow, Self::NextWeek];

    fn key(self) -> &'static str {
        match self {
            Self::Tonight => "snooze.tonight",
            Self::Tomorrow => "snooze.tomorrow",
            Self::NextWeek => "snooze.next_week",
        }
    }

    /// The local time of it seen from `now`: 20:00 today (gone once that is under half an hour
    /// away), 08:00 tomorrow, 08:00 next Monday.
    pub fn at(self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        let today = now.date();
        match self {
            Self::Tonight => {
                let evening = today.and_hms_opt(20, 0, 0)?;
                (now + Duration::minutes(30) <= evening).then_some(evening)
            }
            Self::Tomorrow => (today + Duration::days(1)).and_hms_opt(8, 0, 0),
            Self::NextWeek => {
                let days = 7 - i64::from(today.weekday().num_days_from_monday());
                (today + Duration::days(days)).and_hms_opt(8, 0, 0)
            }
        }
    }
}

#[derive(Clone)]
struct Open {
    conv: ConvId,
    msg: Option<MsgId>,
    date: String,
    time: String,
}

/// A chat was snoozed: the arrangement before, for "Undo", and when.
#[derive(Clone)]
struct Done {
    arranged: Arc<(Arrangement, Arrangement)>,
    until: Timestamp,
    at: f64,
    account: Option<UserId>,
}

fn open_id() -> Id {
    Id::unique("zalor-snooze")
}

fn done_id() -> Id {
    Id::unique("zalor-snoozed")
}

/// Asks until when to snooze `conv`, or its message `msg`.
pub(crate) fn request(ctx: &Context, conv: ConvId, msg: Option<MsgId>) {
    let tomorrow = crate::time_fmt::local_naive(crate::time_fmt::now())
        .and_then(|now| Preset::Tomorrow.at(now))
        .unwrap_or_default();
    let open = Open {
        conv,
        msg,
        date: tomorrow.format("%d/%m/%Y").to_string(),
        time: tomorrow.format("%H:%M").to_string(),
    };
    ctx.data_mut(|d| d.insert_temp(open_id(), Some(open)));
    ctx.request_repaint();
}

/// The chat snooze made in the last few seconds, once: what to say, and the way back.
pub(crate) fn take_done(
    ctx: &Context,
    account: Option<&UserId>,
) -> Option<(String, Box<(Arrangement, Arrangement)>)> {
    let done = ctx.data_mut(|d| d.remove_temp::<Option<Done>>(done_id()))??;
    // Another account's arrangement must never be put back.
    let fresh = ctx.input(|i| i.time) - done.at < crate::undo_delete::SECONDS;
    (fresh && done.account.as_ref() == account).then(|| {
        (
            tf("undo.snoozed", &[("time", &when(done.until))]),
            Box::new(Arc::unwrap_or_clone(done.arranged)),
        )
    })
}

/// The dialog, while one is asked for.
pub(crate) fn show(ctx: &Context, core: &mut ModelCore) {
    let Some(mut open) = ctx
        .data(|d| d.get_temp::<Option<Open>>(open_id()))
        .flatten()
    else {
        return;
    };
    // Gone, or hidden since it was asked for.
    if core.state().conversation(&open.conv).is_none() || core.state().is_hidden(&open.conv) {
        ctx.data_mut(|d| d.remove_temp::<Option<Open>>(open_id()));
        return;
    }
    let now = crate::time_fmt::now();
    let local = crate::time_fmt::local_naive(now);
    let typed = parse(&open.date, &open.time)
        .and_then(from_local)
        .filter(|at| *at > now);
    let title = if open.msg.is_some() {
        t("snooze.message_title")
    } else {
        t("snooze.chat_title")
    };
    let (chosen, closed) = modal::show(ctx, "zalor-snooze", title, 360.0, true, |ui| {
        let mut chosen = None;
        dialog::body(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::M;
            let note = if open.msg.is_some() {
                t("snooze.message_note")
            } else {
                t("snooze.chat_note")
            };
            let p = crate::theme::palette(ui);
            let note = RichText::new(note)
                .size(text::CAPTION)
                .color(p.text_secondary);
            ui.add(egui::Label::new(note).wrap());
            for preset in Preset::ALL {
                let Some(at) = local.and_then(|now| preset.at(now)).and_then(from_local) else {
                    continue;
                };
                let label = tf(
                    "snooze.preset",
                    &[("name", t(preset.key())), ("time", &when(at))],
                );
                if Button::secondary(&label).full_width().show(ui).clicked() {
                    chosen = Some(at);
                }
            }
            ui.label(t("snooze.own_time"));
            ui.horizontal_wrapped(|ui| {
                let height = input_mode::target(ui.ctx(), size::CONTROL);
                ui.allocate_ui(egui::vec2(130.0, height), |ui| {
                    TextField::new("zalor-snooze-date", &mut open.date)
                        .hint("dd/mm/yyyy")
                        .kind(Kind::Date)
                        .show(ui);
                });
                ui.allocate_ui(egui::vec2(80.0, height), |ui| {
                    TextField::new("zalor-snooze-time", &mut open.time)
                        .hint("HH:MM")
                        .kind(Kind::Time)
                        .show(ui);
                });
                if Button::primary(t("snooze.set"))
                    .enabled(typed.is_some())
                    .show(ui)
                    .clicked()
                {
                    chosen = typed;
                }
            });
        });
        chosen
    });
    if let Some(until) = chosen {
        apply(ctx, core, &open, until);
    }
    ctx.data_mut(|d| {
        if chosen.is_some() || closed {
            d.remove_temp::<Option<Open>>(open_id());
        } else {
            d.insert_temp(open_id(), Some(open));
        }
    });
}

fn apply(ctx: &Context, core: &mut ModelCore, open: &Open, until: Timestamp) {
    let before = core.state().arrangement().clone();
    let state = core.state_mut();
    match &open.msg {
        Some(msg) => {
            if state.snooze_message(&open.conv, msg, until) {
                state.set_info(tf("undo.snoozed", &[("time", &when(until))]));
            }
        }
        None => {
            if state.snooze_chat(&open.conv, until) {
                let done = Done {
                    arranged: Arc::new((before, core.state().arrangement().clone())),
                    until,
                    at: ctx.input(|i| i.time),
                    account: core.state().account().map(|a| a.user_id.clone()),
                };
                ctx.data_mut(|d| d.insert_temp(done_id(), Some(done)));
            }
        }
    }
    core.reschedule();
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
    }

    #[test]
    fn the_presets() {
        // Thursday 24 December 2026.
        let now = at(24, 10, 0);
        assert_eq!(Preset::Tonight.at(now), Some(at(24, 20, 0)));
        assert_eq!(Preset::Tonight.at(at(24, 19, 31)), None);
        assert_eq!(Preset::Tomorrow.at(now), Some(at(25, 8, 0)));
        assert_eq!(Preset::NextWeek.at(now), Some(at(28, 8, 0)));
        // From a Monday it is the one after.
        assert_eq!(Preset::NextWeek.at(at(21, 7, 0)), Some(at(28, 8, 0)));
    }
}
