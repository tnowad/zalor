//! The "Auto reply" dialog (`AR_MANAGE` / `AR_EDITOR`): the rules with their switches, and the
//! editor (message, daily time window, who gets the reply). Opened from the settings.
//!
//! The PC client offers preset windows and a full schedule picker; zalor asks for the two times
//! of day, which is what a rule's `startTime`/`endTime` mean. The same time twice is "all day".

use chrono::{Duration, NaiveDateTime, NaiveTime};
use egui::{Context, Id, RichText, ScrollArea, Ui};
use zalor_model::auto_reply::MAX_PICKED;
use zalor_model::{
    AutoReplyCommand, ConversationKind, ReplyRule, ReplyScope, RuleProblem, State, Timestamp,
};

use crate::i18n::{t, tf};
use crate::model::ModelCore;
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
        let ((), closed) = modal::show(
            ctx,
            "zalor-auto-reply",
            t("autoreply.title"),
            460.0,
            true,
            |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        if let Some(why) = core.state().auto_replies().error() {
                            let p = theme::palette(ui);
                            ui.label(RichText::new(why).small().color(p.error));
                        }
                        if self.editor.is_some() {
                            self.editor_page(ui, core);
                        } else {
                            self.list_page(ui, core);
                        }
                    });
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
            if ui.button(t("common.retry")).clicked() {
                send(core, AutoReplyCommand::Load);
            }
            return;
        }
        if !replies.is_loaded() {
            ui.spinner();
            return;
        }
        let rules = replies.rules().to_vec();
        let busy = replies.is_busy();
        let mut command = None;
        if rules.is_empty() {
            ui.add_space(8.0);
            ui.label(t("autoreply.empty"));
        }
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for rule in &rules {
                ui.separator();
                ui.horizontal(|ui| {
                    let mut on = rule.enable;
                    if ui
                        .add_enabled(!busy, egui::Checkbox::without_text(&mut on))
                        .changed()
                    {
                        command = Some(AutoReplyCommand::Save(ReplyRule {
                            enable: on,
                            ..rule.clone()
                        }));
                    }
                    ui.label(format!("{} · {}", range_text(rule), scope_text(rule.scope)));
                });
                ui.add(egui::Label::new(&rule.content).wrap());
                ui.horizontal(|ui| {
                    if ui.button(t("autoreply.edit")).clicked() {
                        self.editor = Some(editor_of(rule.clone()));
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new(t("autoreply.delete")))
                        .clicked()
                    {
                        command = Some(AutoReplyCommand::Delete {
                            id: rule.id.clone(),
                        });
                    }
                });
            }
        });
        ui.add_space(8.0);
        if ui.button(t("autoreply.create")).clicked() {
            // `createNewRule`: ten minutes from now to an hour from now.
            let now = time_fmt::now().millis();
            self.editor = Some(editor_of(ReplyRule {
                enable: true,
                start: now + 600_000,
                end: now + 3_600_000,
                ..ReplyRule::default()
            }));
        }
        if let Some(command) = command {
            send(core, command);
        }
    }

    fn editor_page(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let Some(mut ed) = self.editor.take() else {
            return;
        };
        let p = theme::palette(ui);
        ui.add(
            egui::TextEdit::multiline(&mut ed.rule.content)
                .hint_text(t("autoreply.placeholder"))
                .char_limit(zalor_model::auto_reply::MAX_CONTENT)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.add_space(8.0);
        ui.label(RichText::new(t("autoreply.time")).small());
        ui.horizontal(|ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut ed.from).desired_width(56.0));
            crate::keyboard::set(&field, crate::keyboard::Kind::Time);
            ui.label("-");
            let field = ui.add(egui::TextEdit::singleline(&mut ed.to).desired_width(56.0));
            crate::keyboard::set(&field, crate::keyboard::Kind::Time);
        });
        ui.add_space(8.0);
        ui.label(RichText::new(t("autoreply.send_to")).small());
        for scope in [
            ReplyScope::Everyone,
            ReplyScope::Strangers,
            ReplyScope::Except,
            ReplyScope::Only,
        ] {
            ui.radio_value(&mut ed.rule.scope, scope, scope_text(scope));
        }
        if ed.rule.scope.picks() {
            picker(ui, core.state(), &mut ed.rule.uids);
        }
        if let Some(problem) = ed.problem {
            ui.label(RichText::new(problem).small().color(p.error));
        }
        ui.add_space(8.0);
        let mut back = false;
        let mut save = false;
        ui.horizontal(|ui| {
            let busy = core.state().auto_replies().is_busy();
            save = ui
                .add_enabled(!busy, egui::Button::new(t("common.save")))
                .clicked();
            back = ui.button(t("common.cancel")).clicked();
        });
        if back {
            return;
        }
        if save {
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

/// The friends of the 1-1 chats, with a tick each.
fn picker(ui: &mut Ui, state: &State, picked: &mut Vec<String>) {
    ScrollArea::vertical()
        .id_salt("auto-reply-people")
        .max_height(120.0)
        .show(ui, |ui| {
            for c in state.conversations() {
                let ConversationKind::Direct { peer } = &c.kind else {
                    continue;
                };
                let id = peer.as_str();
                let mut on = picked.iter().any(|u| u == id);
                let room = on || picked.len() < MAX_PICKED;
                if ui
                    .add_enabled(room, egui::Checkbox::new(&mut on, &c.name))
                    .changed()
                {
                    if on {
                        picked.push(id.to_owned());
                    } else {
                        picked.retain(|u| u != id);
                    }
                }
            }
        });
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
}
