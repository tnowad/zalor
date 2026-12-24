//! The Auto reply manager, after the official `STR_AR_*` popup: the rules with their switch,
//! time and audience, an editor (text, time of day, who gets it) and a delete confirmation.

use egui::{Context, RichText, Ui};
use zalor_model::auto_reply::{
    AutoReplyCommand, AutoReplyRule, DAY_MS, MAX_CONTENT, MAX_PEOPLE, ReplyScope, RuleProblem,
};
use zalor_model::{State, UserId};

use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::{modal, theme};

const WIDTH: f32 = 440.0;

/// `12:30` for milliseconds since midnight.
fn clock(ms: i64) -> String {
    let minutes = ms.rem_euclid(DAY_MS) / 60_000;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// `H:MM` or `HH:MM` as milliseconds since midnight.
fn parse_clock(text: &str) -> Option<i64> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some((h * 60 + m) * 60_000)
}

fn time_text(rule: &AutoReplyRule) -> String {
    if rule.all_day() {
        t("autoreply.all_day").to_owned()
    } else {
        format!("{} - {}", clock(rule.start_ms), clock(rule.end_ms))
    }
}

fn scope_key(scope: ReplyScope) -> &'static str {
    match scope {
        ReplyScope::Everyone => "autoreply.scope_all",
        ReplyScope::Strangers => "autoreply.scope_strangers",
        ReplyScope::FriendsOnly => "autoreply.scope_only",
        ReplyScope::FriendsExcept => "autoreply.scope_except",
    }
}

struct Form {
    rule: AutoReplyRule,
    all_day: bool,
    from: String,
    to: String,
    search: String,
}

impl Form {
    fn new(rule: AutoReplyRule) -> Self {
        let all_day = rule.all_day();
        // A new custom time starts at the PC's lunch preset.
        let (from, to) = if all_day {
            ("12:00".to_owned(), "13:30".to_owned())
        } else {
            (clock(rule.start_ms), clock(rule.end_ms))
        };
        Self {
            rule,
            all_day,
            from,
            to,
            search: String::new(),
        }
    }

    /// The rule to save, or the problem to show (a message key).
    fn result(&self) -> Result<AutoReplyRule, &'static str> {
        let mut rule = self.rule.clone();
        if self.all_day {
            (rule.start_ms, rule.end_ms) = (0, 0);
        } else {
            match (parse_clock(&self.from), parse_clock(&self.to)) {
                (Some(a), Some(b)) if a != b => (rule.start_ms, rule.end_ms) = (a, b),
                _ => return Err("autoreply.bad_time"),
            }
        }
        match rule.problem() {
            None => Ok(rule),
            Some(RuleProblem::EmptyContent) => Err("autoreply.empty_content"),
            Some(RuleProblem::TooLong) => Err("autoreply.too_long"),
            Some(RuleProblem::NoPeople) => Err("autoreply.no_people"),
            Some(RuleProblem::TooManyPeople) => Err("autoreply.too_many_people"),
        }
    }
}

/// The manager's state.
#[derive(Default)]
pub struct AutoReplyUi {
    open: bool,
    form: Option<Form>,
    confirm: Option<String>,
}

impl AutoReplyUi {
    pub fn open(&mut self, core: &mut ModelCore) {
        *self = Self {
            open: true,
            ..Self::default()
        };
        let command = core.state_mut().auto_reply(AutoReplyCommand::Load);
        core.dispatch_all(command);
    }

    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        if !self.open {
            return;
        }
        let mut send = None;
        let title = match &self.form {
            Some(f) if f.rule.id.is_some() => t("autoreply.edit_title"),
            Some(_) => t("autoreply.create_title"),
            None => t("autoreply.title"),
        };
        let (leave_form, closed) = modal::show(ctx, "zalor-auto-reply", title, WIDTH, true, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    let state = core.state();
                    if let Some(error) = state.auto_replies().error() {
                        ui.colored_label(theme::palette(ui).error, error);
                    }
                    if let Some(form) = &mut self.form {
                        editor(ui, state, form, &mut send)
                    } else {
                        list(ui, state, &mut self.form, &mut self.confirm, &mut send);
                        false
                    }
                })
                .inner
        });
        if leave_form || matches!(send, Some(AutoReplyCommand::Save(_))) {
            self.form = None;
        }
        if let Some(command) = send {
            if matches!(command, AutoReplyCommand::Delete(_)) {
                self.confirm = None;
            }
            let command = core.state_mut().auto_reply(command);
            core.dispatch_all(command);
        }
        if closed {
            // Closing the editor goes back to the list first.
            if self.form.take().is_none() {
                self.open = false;
            }
        }
    }
}

fn list(
    ui: &mut Ui,
    state: &State,
    form: &mut Option<Form>,
    confirm: &mut Option<String>,
    send: &mut Option<AutoReplyCommand>,
) {
    let p = theme::palette(ui);
    let replies = state.auto_replies();
    ui.label(
        RichText::new(t("autoreply.desc"))
            .size(12.0)
            .color(p.text_secondary),
    );
    ui.add_space(8.0);
    if !replies.loaded() && replies.pending() {
        ui.spinner();
        return;
    }
    if replies.loaded() && replies.rules().is_empty() {
        ui.label(t("autoreply.empty"));
    }
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            for rule in replies.rules() {
                let Some(id) = rule.id.clone() else { continue };
                ui.push_id(&id, |ui| {
                    ui.horizontal(|ui| {
                        let mut on = rule.enabled;
                        if ui
                            .add_enabled(!replies.pending(), egui::Checkbox::new(&mut on, ""))
                            .changed()
                        {
                            *send = Some(AutoReplyCommand::Save(AutoReplyRule {
                                enabled: on,
                                ..rule.clone()
                            }));
                        }
                        ui.vertical(|ui| {
                            ui.add(
                                egui::Label::new(rule.content.lines().next().unwrap_or(""))
                                    .truncate(),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}",
                                    time_text(rule),
                                    t(scope_key(rule.scope))
                                ))
                                .size(12.0)
                                .color(p.text_secondary),
                            );
                        });
                    });
                    ui.horizontal(|ui| {
                        if confirm.as_deref() == Some(id.as_str()) {
                            ui.label(t("autoreply.confirm_delete"));
                            if ui.button(t("autoreply.delete")).clicked() {
                                *send = Some(AutoReplyCommand::Delete(id.clone()));
                            }
                            if ui.button(t("autoreply.cancel")).clicked() {
                                *confirm = None;
                            }
                        } else {
                            if ui.button(t("autoreply.edit")).clicked() {
                                *form = Some(Form::new(rule.clone()));
                            }
                            if ui.button(t("autoreply.delete")).clicked() {
                                *confirm = Some(id.clone());
                            }
                        }
                    });
                    ui.separator();
                });
            }
        });
    if ui.button(t("autoreply.create")).clicked() {
        *form = Some(Form::new(AutoReplyRule {
            enabled: true,
            ..AutoReplyRule::default()
        }));
    }
}

/// The editor; returns whether to go back to the list.
fn editor(
    ui: &mut Ui,
    state: &State,
    form: &mut Form,
    send: &mut Option<AutoReplyCommand>,
) -> bool {
    let p = theme::palette(ui);
    ui.add(
        egui::TextEdit::multiline(&mut form.rule.content)
            .hint_text(t("autoreply.placeholder"))
            .desired_rows(4)
            .char_limit(MAX_CONTENT)
            .desired_width(f32::INFINITY),
    );
    ui.label(
        RichText::new(format!(
            "{}/{MAX_CONTENT}",
            form.rule.content.chars().count()
        ))
        .size(12.0)
        .color(p.text_secondary),
    );
    ui.add_space(8.0);
    ui.label(t("autoreply.time"));
    ui.horizontal(|ui| {
        ui.radio_value(&mut form.all_day, true, t("autoreply.all_day"));
        ui.radio_value(&mut form.all_day, false, t("autoreply.custom_time"));
        ui.add_enabled_ui(!form.all_day, |ui| {
            ui.add(egui::TextEdit::singleline(&mut form.from).desired_width(48.0));
            ui.label("-");
            ui.add(egui::TextEdit::singleline(&mut form.to).desired_width(48.0));
        });
    });
    ui.add_space(8.0);
    ui.label(t("autoreply.audience"));
    for scope in ReplyScope::ALL {
        ui.radio_value(&mut form.rule.scope, scope, t(scope_key(scope)));
    }
    if form.rule.scope.takes_people() {
        people(ui, state, form);
    }
    let result = form.result();
    let mut back = false;
    ui.add_space(8.0);
    if let Err(key) = result {
        // The empty form is not an error to shout about.
        if !form.rule.content.is_empty() {
            ui.label(RichText::new(t(key)).size(12.0).color(p.error));
        }
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(result.is_ok(), egui::Button::new(t("autoreply.save")))
            .clicked()
            && let Ok(rule) = form.result()
        {
            *send = Some(AutoReplyCommand::Save(rule));
        }
        back = ui.button(t("autoreply.cancel")).clicked();
    });
    back
}

fn people(ui: &mut Ui, state: &State, form: &mut Form) {
    ui.label(tf(
        "autoreply.picked",
        &[
            ("count", &form.rule.people.len().to_string()),
            ("max", &MAX_PEOPLE.to_string()),
        ],
    ));
    ui.add(egui::TextEdit::singleline(&mut form.search).hint_text(t("autoreply.search")));
    egui::ScrollArea::vertical()
        .id_salt("auto-reply-people")
        .max_height(120.0)
        .show(ui, |ui| {
            for (id, name) in crate::new_group::candidates(state, &form.search) {
                let mut on = form.rule.people.contains(&id);
                let room = on || form.rule.people.len() < MAX_PEOPLE;
                if ui
                    .add_enabled(room, egui::Checkbox::new(&mut on, name))
                    .changed()
                {
                    toggle(&mut form.rule.people, &id, on);
                }
            }
        });
}

fn toggle(people: &mut Vec<UserId>, id: &UserId, on: bool) {
    people.retain(|p| p != id);
    if on {
        people.push(id.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_and_print() {
        assert_eq!(parse_clock("07:30"), Some(27_000_000));
        assert_eq!(parse_clock("7:5"), Some(25_500_000));
        assert_eq!(parse_clock("24:00"), None);
        assert_eq!(parse_clock("12:60"), None);
        assert_eq!(parse_clock("noon"), None);
        assert_eq!(clock(48_600_000), "13:30");
    }

    #[test]
    fn a_custom_time_needs_two_different_times() {
        let mut form = Form::new(AutoReplyRule {
            content: "hi".into(),
            ..AutoReplyRule::default()
        });
        assert!(form.result().is_ok_and(|r| r.all_day()));
        form.all_day = false;
        assert_eq!(
            form.result().map(|r| (r.start_ms, r.end_ms)),
            Ok((43_200_000, 48_600_000))
        );
        form.to = form.from.clone();
        assert_eq!(form.result(), Err("autoreply.bad_time"));
    }
}
