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
use crate::tokens::{pad, size, space, text};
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
    // The typed time and its button stay in view; the presets scroll on a low screen.
    let message = open.msg.is_some();
    let mut preset = None;
    let (own, closed) = modal::show_form(
        ctx,
        "zalor-snooze",
        title,
        360.0,
        true,
        &mut open,
        |ui, _| {
            let mut chosen = None;
            dialog::body(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::M;
                let note = if message {
                    t("snooze.message_note")
                } else {
                    t("snooze.chat_note")
                };
                let p = crate::theme::palette(ui);
                let note = RichText::new(note)
                    .size(crate::theme::scaled(text::CAPTION))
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
            });
            preset = chosen;
        },
        |ui, open| own_time(ui, open, typed),
    );
    let chosen = preset.or(own);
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

/// The typed date and time with their button; the time asked for, if any.
fn own_time(ui: &mut egui::Ui, open: &mut Open, typed: Option<Timestamp>) -> Option<Timestamp> {
    let mut chosen = None;
    // No space above or below: the modal keeps its own around a footer.
    let sides = egui::Margin::symmetric(pad::XL, 0);
    egui::Frame::new().inner_margin(sides).show(ui, |ui| {
        ui.set_width(ui.available_width());
        crate::components::touch_rows(ui);
        ui.spacing_mut().item_spacing.y = space::M;
        ui.label(t("snooze.own_time"));
        // Enter in either field sets the typed time, as the button does.
        let mut entered = false;
        ui.horizontal_wrapped(|ui| {
            let height = input_mode::target(ui.ctx(), size::CONTROL);
            ui.allocate_ui(egui::vec2(130.0, height), |ui| {
                let field = TextField::new("zalor-snooze-date", &mut open.date)
                    .hint("dd/mm/yyyy")
                    .kind(Kind::Date)
                    .show(ui);
                entered |= crate::components::text_field::entered(ui, &field);
            });
            ui.allocate_ui(egui::vec2(80.0, height), |ui| {
                let field = TextField::new("zalor-snooze-time", &mut open.time)
                    .hint("HH:MM")
                    .kind(Kind::Time)
                    .show(ui);
                entered |= crate::components::text_field::entered(ui, &field);
            });
            if Button::primary(t("snooze.set"))
                .enabled(typed.is_some())
                .show(ui)
                .clicked()
                || entered
            {
                chosen = typed;
            }
        });
    });
    chosen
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
pub(crate) mod tests {
    use super::*;
    use chrono::NaiveDate;
    use zalor_model::{Account, ClientEvent, Conversation, ConversationKind};

    use crate::model::{ModelOptions, SharedModel};

    /// A signed-in model with one chat.
    pub(crate) fn signed_in() -> SharedModel {
        let (tx, _commands) = std::sync::mpsc::channel();
        let model = SharedModel::new(
            Box::new(tx),
            &ModelOptions {
                auto_start_login: false,
                ..ModelOptions::default()
            },
        );
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let id = ConvId::new("u:an");
        let kind = ConversationKind::Direct {
            peer: UserId::new("an"),
        };
        core.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            id, kind, "An",
        )]));
        drop(core);
        model
    }

    /// Tabs to the first text field of the dialog that `show` draws, types `text` there and
    /// presses Enter.
    pub(crate) fn enter_after_tabbing(text: &str, mut show: impl FnMut(&Context)) {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(raw, |ui| show(ui.ctx())).textures_delta.clear();
            ctx.text_edit_focused()
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut focused = frame(Vec::new()) || frame(Vec::new());
        for _ in 0..30 {
            if focused {
                break;
            }
            focused = frame(vec![key(egui::Key::Tab)]) || frame(Vec::new());
        }
        assert!(focused, "no text field was reached");
        if !text.is_empty() {
            frame(vec![egui::Event::Text(text.to_owned())]);
        }
        frame(vec![key(egui::Key::Enter)]);
        frame(Vec::new());
    }

    #[test]
    fn enter_in_a_time_field_snoozes_until_the_typed_time() {
        let model = signed_in();
        let an = ConvId::new("u:an");
        let mut asked = false;
        enter_after_tabbing("", |ctx| {
            if !std::mem::replace(&mut asked, true) {
                request(ctx, an.clone(), None);
            }
            show(ctx, &mut model.lock());
        });
        assert!(model.lock().state().snoozed_until(&an).is_some());
    }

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

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn snoozing_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        fits_a_finger("zalor-snooze", |ui| {
            if ui
                .ctx()
                .data(|d| d.get_temp::<Option<Open>>(open_id()))
                .is_none()
            {
                request(ui.ctx(), zalor_model::ConvId::new("u:2"), None);
            }
            show(ui.ctx(), &mut core);
        });
    }
}
