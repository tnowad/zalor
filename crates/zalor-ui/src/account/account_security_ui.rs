//! The "Account security" card of Settings, Privacy: change or create the login password, and
//! turn two-step verification on or off. Every change is confirmed first.

use egui::Ui;
use zalor_model::{Secret, SecurityCommand, SecurityOutcome, State};

use crate::components::button::Button;
use crate::components::section::card;
use crate::components::text_field::{FieldStyle, TextField};
use crate::dialogs::DialogAction;
use crate::i18n::t;
use crate::theme;

/// What is waiting for the user's yes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Password,
    TwoFactor(bool),
}

#[derive(Default)]
pub(crate) struct SecurityView {
    old: String,
    new: String,
    again: String,
    code: String,
    confirm: Option<Confirm>,
}

fn field(ui: &mut Ui, label: &str, text: &mut String, password: bool) -> egui::Response {
    ui.label(label);
    let mut field = TextField::new(label, text)
        .name(label)
        .style(FieldStyle::Filled)
        .width(240.0)
        .char_limit(100);
    if password {
        field = field.password();
    }
    field.show(ui)
}

#[allow(clippy::too_many_lines, reason = "one card, state by state")]
pub(crate) fn show(
    ui: &mut Ui,
    state: &State,
    view: &mut SecurityView,
    actions: &mut Vec<DialogAction>,
) {
    let security = state.security();
    actions.push(DialogAction::Security(SecurityCommand::Load));
    card(ui, t("security.title"), |ui| {
        if let Some(outcome) = &security.outcome {
            let p = theme::palette(ui);
            match outcome {
                SecurityOutcome::PasswordChanged => ui.label(t("security.password_changed")),
                SecurityOutcome::TwoFactorChanged => ui.label(t("security.two_factor_changed")),
                SecurityOutcome::Failed(reason) => ui.colored_label(p.error, reason),
            };
        }
        let free = !security.busy;
        if let Some(on) = security.code_for {
            let code = field(ui, t("security.code"), &mut view.code, false);
            crate::keyboard::set(&code, crate::keyboard::Kind::Number);
            ui.horizontal_wrapped(|ui| {
                let ready = free && !view.code.trim().is_empty();
                if Button::primary(t("security.submit_code"))
                    .enabled(ready)
                    .show(ui)
                    .clicked()
                {
                    let otp = Some(Secret(std::mem::take(&mut view.code).trim().to_owned()));
                    actions.push(DialogAction::Security(SecurityCommand::SetTwoFactor {
                        on,
                        otp,
                    }));
                }
                if Button::secondary(t("common.cancel")).show(ui).clicked() {
                    view.code.clear();
                    actions.push(DialogAction::SecurityDismiss);
                }
            });
            return;
        }
        if let Some(confirm) = view.confirm {
            ui.label(t(match confirm {
                Confirm::Password => "security.confirm_password",
                Confirm::TwoFactor(true) => "security.confirm_2fa_on",
                Confirm::TwoFactor(false) => "security.confirm_2fa_off",
            }));
            ui.horizontal_wrapped(|ui| {
                if Button::primary(t("security.confirm"))
                    .enabled(free)
                    .show(ui)
                    .clicked()
                {
                    view.confirm = None;
                    actions.push(DialogAction::Security(match confirm {
                        Confirm::Password => SecurityCommand::ChangePassword {
                            old: Secret(std::mem::take(&mut view.old)),
                            new: Secret(std::mem::take(&mut view.new)),
                        },
                        Confirm::TwoFactor(on) => SecurityCommand::SetTwoFactor { on, otp: None },
                    }));
                    view.again.clear();
                }
                if Button::secondary(t("common.cancel")).show(ui).clicked() {
                    view.confirm = None;
                }
            });
            return;
        }
        // An account without a password creates one.
        let has_password = security.has_password != Some(false);
        if has_password {
            field(ui, t("security.current_password"), &mut view.old, true);
        }
        field(ui, t("security.new_password"), &mut view.new, true);
        field(ui, t("security.repeat_password"), &mut view.again, true);
        if !view.again.is_empty() && view.again != view.new {
            ui.colored_label(theme::palette(ui).error, t("security.mismatch"));
        }
        let ready = free
            && !view.new.is_empty()
            && view.new == view.again
            && (!has_password || !view.old.is_empty());
        let label = if has_password {
            t("security.change_password")
        } else {
            t("security.create_password")
        };
        if Button::secondary(label).enabled(ready).show(ui).clicked() {
            view.confirm = Some(Confirm::Password);
        }
        ui.separator();
        ui.label(t(match security.two_factor {
            Some(true) => "security.two_factor_on",
            Some(false) => "security.two_factor_off",
            None => "security.two_factor_unknown",
        }));
        if let Some(on) = security.two_factor {
            let label = if on {
                t("security.turn_off_2fa")
            } else {
                t("security.turn_on_2fa")
            };
            if Button::secondary(label).enabled(free).show(ui).clicked() {
                view.confirm = Some(Confirm::TwoFactor(!on));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use egui::{Event, Pos2, Rect, vec2};
    use zalor_model::{Account, ClientEvent, SecurityEvent, UserId};

    use super::*;
    use crate::i18n::{Lang, with_lang};

    fn frame(
        ctx: &egui::Context,
        state: &State,
        view: &mut SecurityView,
        actions: &mut Vec<DialogAction>,
        events: Vec<Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 900.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| show(ui, state, view, actions));
        out.textures_delta.clear();
        out.shapes
    }

    fn click(
        ctx: &egui::Context,
        state: &State,
        view: &mut SecurityView,
        actions: &mut Vec<DialogAction>,
        label: &str,
    ) {
        let mut shapes = Vec::new();
        for _ in 0..3 {
            shapes = frame(ctx, state, view, actions, Vec::new());
        }
        let pos = shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{label:?} is not painted"));
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![Event::PointerMoved(pos)],
            vec![button(true)],
            vec![button(false)],
        ] {
            frame(ctx, state, view, actions, events);
        }
    }

    #[test]
    fn a_password_field_does_not_keep_the_keypad_of_the_code_field() {
        use crate::keyboard::{self, Kind};
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut text = String::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let code = field(ui, "Code", &mut text, false);
            keyboard::set(&code, Kind::Number);
            assert_eq!(keyboard::of(ui.ctx(), code.id), Kind::Number);
            let password = field(ui, "Password", &mut text, true);
            assert_eq!(keyboard::of(ui.ctx(), password.id), Kind::Text);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_two_step_change_is_only_sent_after_the_confirmation() {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        state.apply(ClientEvent::Security(SecurityEvent::Loaded {
            has_password: Some(true),
            two_factor: Some(false),
        }));
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let (mut view, mut actions) = (SecurityView::default(), Vec::new());
        let change = DialogAction::Security(SecurityCommand::SetTwoFactor {
            on: true,
            otp: None,
        });
        with_lang(Lang::En, || {
            let label = "Turn on two-step verification";
            click(&ctx, &state, &mut view, &mut actions, label);
            assert!(!actions.contains(&change));
            click(&ctx, &state, &mut view, &mut actions, "Yes, do it");
            assert!(actions.contains(&change));
        });
    }
}
