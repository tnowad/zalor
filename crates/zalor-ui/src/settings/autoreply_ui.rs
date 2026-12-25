//! The "Auto reply" dialog (`AR_MANAGE` / `AR_EDITOR`): the rules with their switches, and the
//! editor (message, daily time window, who gets the reply). Opened from the settings.
//!
//! The PC client offers preset windows and a full schedule picker; zalor asks for the two times
//! of day, which is what a rule's `startTime`/`endTime` mean. The same time twice is "all day".

use crate::components::text_area::TextArea;
use crate::tokens::pad;
use chrono::{Duration, NaiveDateTime, NaiveTime};
use egui::{Context, Id, RichText, ScrollArea, Ui};
use zalor_model::auto_reply::MAX_PICKED;
use zalor_model::{
    AutoReplyCommand, ConversationKind, ReplyRule, ReplyScope, RuleProblem, State, Timestamp,
};

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, Footer};
use crate::components::empty_state::EmptyState;
use crate::components::scroll::finger_scroll;
use crate::components::switch::Switch;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{loading, radio};
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::tokens::space;
use crate::{modal, theme, time_fmt};

fn request_id() -> Id {
    Id::unique("zalor-auto-reply-open")
}

/// Asks for the dialog to open (the settings row).
pub fn request(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(request_id(), true));
}

/// The editor's input.
#[derive(Debug, Default)]
struct Editor {
    rule: ReplyRule,
    from: String,
    to: String,
    problem: Option<&'static str>,
}

#[derive(Debug, Default)]
pub struct AutoReplyUi {
    open: bool,
    editor: Option<Editor>,
}

fn clock_of(ms: i64) -> String {
    time_fmt::local_naive(Timestamp(ms)).map_or_else(String::new, |d| d.format("%H:%M").to_string())
}

/// The window from `from` to `to` (`HH:MM`) as two local times: today's, or tomorrow's when
/// today's is over. An end at or before the start is on the next day.
fn window(from: &str, to: &str, now: NaiveDateTime) -> Option<(NaiveDateTime, NaiveDateTime)> {
    let time = |s: &str| NaiveTime::parse_from_str(s.trim(), "%H:%M").ok();
    let start = now.date().and_time(time(from)?);
    let mut end = now.date().and_time(time(to)?);
    if end <= start {
        end += Duration::days(1);
    }
    let shift = if end <= now {
        Duration::days(1)
    } else {
        Duration::zero()
    };
    Some((start + shift, end + shift))
}

fn local_ms(at: NaiveDateTime) -> Option<i64> {
    use chrono::TimeZone as _;
    chrono::Local
        .from_local_datetime(&at)
        .earliest()
        .map(|d| d.timestamp_millis())
}

/// "all day" or "08:00 to 17:00".
fn range_text(rule: &ReplyRule) -> String {
    let (from, to) = (clock_of(rule.start), clock_of(rule.end));
    if from == to {
        t("autoreply.all_day").to_owned()
    } else {
        tf("autoreply.range", &[("from", &from), ("to", &to)])
    }
}

fn scope_text(scope: ReplyScope) -> &'static str {
    match scope {
        ReplyScope::Everyone => t("autoreply.everyone"),
        ReplyScope::Strangers => t("autoreply.strangers"),
        ReplyScope::Only => t("autoreply.only"),
        ReplyScope::Except => t("autoreply.except"),
    }
}

fn editor_of(rule: ReplyRule) -> Editor {
    Editor {
        from: clock_of(rule.start),
        to: clock_of(rule.end),
        rule,
        problem: None,
    }
}

impl AutoReplyUi {
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(request_id()))
            .is_some()
        {
            self.open = true;
            self.editor = None;
            send(core, AutoReplyCommand::Load);
        }
        if !self.open {
            return;
        }
        let ((), closed) = modal::show_form(
            ctx,
            "zalor-auto-reply",
            t("autoreply.title"),
            460.0,
            true,
            &mut (&mut *self, &mut *core),
            |ui, (this, core)| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(pad::XL))
                    .show(ui, |ui| {
                        if let Some(why) = core.state().auto_replies().error() {
                            let p = theme::palette(ui);
                            ui.label(RichText::new(why).small().color(p.error));
                        }
                        if this.editor.is_some() {
                            this.editor_page(ui, core);
                        } else {
                            this.list_page(ui, core);
                        }
                    });
            },
            |ui, (this, core)| {
                if this.editor.is_some() {
                    this.editor_buttons(ui, core);
                } else {
                    this.list_button(ui, core);
                }
            },
        );
        if closed {
            self.open = false;
            self.editor = None;
        }
    }

    fn list_page(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let p = theme::palette(ui);
        ui.label(
            RichText::new(t("autoreply.desc"))
                .small()
                .color(p.text_secondary),
        );
        let replies = core.state().auto_replies();
        if replies.failed() {
            ui.label(RichText::new(t("autoreply.load_failed")).color(p.error));
            if Button::secondary(t("common.retry")).show(ui).clicked() {
                send(core, AutoReplyCommand::Load);
            }
            return;
        }
        if !replies.is_loaded() {
            loading::show(ui, None);
            return;
        }
        let rules = replies.rules().to_vec();
        let busy = replies.is_busy();
        let mut command = None;
        if rules.is_empty() {
            EmptyState::new(t("autoreply.empty")).show(ui);
            ui.add_space(space::M);
        }
        let height = (ui.ctx().content_rect().height() / 2.0).min(320.0);
        let scrolled = ScrollArea::vertical().max_height(height).show(ui, |ui| {
            for rule in &rules {
                ui.separator();
                let line = format!("{} · {}", range_text(rule), scope_text(rule.scope));
                let mut on = rule.enable;
                let id = egui::Id::NULL.with(("auto-reply", &rule.id));
                if Switch::new(id, on)
                    .enabled(!busy)
                    .show_row(ui, &line, None)
                    .clicked()
                {
                    on = !on;
                    command = Some(AutoReplyCommand::Save(ReplyRule {
                        enable: on,
                        ..rule.clone()
                    }));
                }
                ui.add(egui::Label::new(&rule.content).wrap());
                ui.horizontal_wrapped(|ui| {
                    if Button::secondary(t("autoreply.edit")).show(ui).clicked() {
                        self.editor = Some(editor_of(rule.clone()));
                    }
                    if Button::danger(t("autoreply.delete"))
                        .enabled(!busy)
                        .show(ui)
                        .clicked()
                    {
                        command = Some(AutoReplyCommand::Delete {
                            id: rule.id.clone(),
                        });
                    }
                });
            }
        });
        finger_scroll(ui, &scrolled);
        if let Some(command) = command {
            send(core, command);
        }
    }

    /// The list page's button: a new rule.
    fn list_button(&mut self, ui: &mut Ui, core: &ModelCore) {
        let replies = core.state().auto_replies();
        if replies.failed() || !replies.is_loaded() {
            return;
        }
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(pad::XL, 0))
            .show(ui, |ui| {
                if Button::primary(t("autoreply.create")).show(ui).clicked() {
                    // `createNewRule`: ten minutes from now to an hour from now.
                    let now = time_fmt::now().millis();
                    self.editor = Some(editor_of(ReplyRule {
                        enable: true,
                        start: now + 600_000,
                        end: now + 3_600_000,
                        ..ReplyRule::default()
                    }));
                }
            });
    }

    fn editor_page(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let Some(mut ed) = self.editor.take() else {
            return;
        };
        let p = theme::palette(ui);
        let hint = t("autoreply.placeholder");
        TextArea::new("auto-reply-content", hint, &mut ed.rule.content)
            .hint(hint)
            .char_limit(zalor_model::auto_reply::MAX_CONTENT)
            .show(ui);
        ui.add_space(space::M);
        ui.label(RichText::new(t("autoreply.time")).small());
        ui.horizontal(|ui| {
            TextField::new("auto-reply-from", &mut ed.from)
                .submits()
                .name(t("a11y.reply_from"))
                .style(FieldStyle::Filled)
                .width(TIME_WIDTH)
                .kind(crate::keyboard::Kind::Time)
                .show(ui);
            ui.label("-");
            TextField::new("auto-reply-to", &mut ed.to)
                .submits()
                .name(t("a11y.reply_until"))
                .style(FieldStyle::Filled)
                .width(TIME_WIDTH)
                .kind(crate::keyboard::Kind::Time)
                .show(ui);
        });
        ui.add_space(space::M);
        ui.label(RichText::new(t("autoreply.send_to")).small());
        let scopes = [
            ReplyScope::Everyone,
            ReplyScope::Strangers,
            ReplyScope::Except,
            ReplyScope::Only,
        ]
        .map(|scope| (scope, scope_text(scope)));
        radio::show(ui, "auto-reply-scope", &scopes, &mut ed.rule.scope);
        if ed.rule.scope.picks() {
            picker(ui, core.state(), &mut ed.rule.uids);
        }
        if let Some(problem) = ed.problem {
            ui.label(RichText::new(problem).small().color(p.error));
        }
        self.editor = Some(ed);
    }

    /// Cancel and Save under the editor.
    fn editor_buttons(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let Some(mut ed) = self.editor.take() else {
            return;
        };
        let busy = core.state().auto_replies().is_busy();
        let choice = Footer::new(t("common.save")).enabled(!busy).show(ui);
        if choice == Some(Choice::Cancel) {
            return;
        }
        if choice == Some(Choice::Confirm) {
            let now = time_fmt::local_naive(time_fmt::now());
            let times = now
                .and_then(|now| window(&ed.from, &ed.to, now))
                .and_then(|(a, b)| Some((local_ms(a)?, local_ms(b)?)));
            ed.problem = match (times, ed.rule.problem()) {
                (_, Some(RuleProblem::Empty)) => Some(t("autoreply.err.empty")),
                (_, Some(RuleProblem::TooLong)) => Some(t("autoreply.err.long")),
                (_, Some(RuleProblem::NobodyPicked)) => Some(t("autoreply.err.nobody")),
                (None, None) => Some(t("autoreply.err.time")),
                (Some((start, end)), None) => {
                    let rule = ReplyRule {
                        content: ed.rule.content.trim().to_owned(),
                        start,
                        end,
                        ..ed.rule.clone()
                    };
                    send(core, AutoReplyCommand::Save(rule));
                    return;
                }
            };
        }
        self.editor = Some(ed);
    }
}

/// The height of the list of people, and the width of a `HH:MM` field.
const PICKER_HEIGHT: f32 = 160.0;
const TIME_WIDTH: f32 = 72.0;

/// The friends of the 1-1 chats, with a tick each.
pub(crate) fn picker(ui: &mut Ui, state: &State, picked: &mut Vec<String>) {
    let scrolled = ScrollArea::vertical()
        .id_salt("auto-reply-people")
        .max_height(PICKER_HEIGHT)
        .show(ui, |ui| {
            for c in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
                let ConversationKind::Direct { peer } = &c.kind else {
                    continue;
                };
                let id = peer.as_str();
                let on = picked.iter().any(|u| u == id);
                let room = on || picked.len() < MAX_PICKED;
                let row = egui::Id::NULL.with(("auto-reply-pick", id));
                if Checkbox::new(row, on, &c.name)
                    .enabled(room)
                    .show_row(ui, None)
                    .clicked()
                {
                    if on {
                        picked.retain(|u| u != id);
                    } else {
                        picked.push(id.to_owned());
                    }
                }
            }
        });
    finger_scroll(ui, &scrolled);
}

fn send(core: &mut ModelCore, command: AutoReplyCommand) {
    let command = core.state_mut().auto_reply(command);
    core.dispatch_all(command);
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;

    #[test]
    fn a_window_that_is_over_moves_to_tomorrow() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 24)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let say = |a: &str, b: &str| {
            let (a, b) = window(a, b, now).unwrap();
            format!("{} {}", a.format("%d %H:%M"), b.format("%d %H:%M"))
        };
        assert_eq!(say("13:00", "14:00"), "24 13:00 24 14:00");
        assert_eq!(say("08:00", "09:00"), "25 08:00 25 09:00");
        assert_eq!(say("18:00", "07:30"), "24 18:00 25 07:30");
        assert_eq!(say("00:00", "00:00"), "24 00:00 25 00:00");
        assert!(window("noon", "14:00", now).is_none());
    }

    #[test]
    fn the_dialog_works_under_a_finger_at_every_size() {
        use zalor_model::{AutoReplyEvent, ClientEvent};
        let (model, _commands) = crate::responsive_tests::signed_in_model();
        let rule = ReplyRule {
            enable: true,
            content: "A long answer that goes on and on until it has to wrap".into(),
            scope: ReplyScope::Except,
            ..ReplyRule::default()
        };
        model
            .lock()
            .apply(ClientEvent::AutoReply(AutoReplyEvent::Loaded(vec![
                rule.clone(),
            ])));
        for (what, editor) in [("auto reply list", false), ("auto reply editor", true)] {
            let mut dialog = AutoReplyUi {
                open: true,
                editor: editor.then(|| editor_of(rule.clone())),
            };
            crate::responsive_tests::fits_a_finger(what, |ui| {
                dialog.show(ui.ctx(), &mut model.lock());
            });
        }
    }
}
