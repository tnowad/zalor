//! The hidden chats, shown in the chat list's place once the hidden-chat PIN is typed into the
//! search field (the official client's way in: "Enter PIN to view hidden conversation(s)",
//! `docs/re/chat-list-actions.md` §11). Each chat can be opened or unhidden; the PIN can be
//! changed from here.

use egui::{Context, RichText, ScrollArea, Sense, Ui, vec2};
use zalor_model::{ConvId, HiddenPin, State};

use crate::components::button::Button;
use crate::components::dialog;
use crate::components::scroll::finger_scroll;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::keyboard::Kind;
use crate::model::ModelCore;
use crate::{avatar, modal, theme};

const ROW_HEIGHT: f32 = 56.0;

/// What the viewer asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HiddenAction {
    Open(ConvId),
    Unhide(ConvId),
    ChangePin,
    /// Leave the viewer (clear the search).
    Close,
}

/// Draws the hidden chats. Returns what the user did.
pub fn show(ui: &mut Ui, state: &State) -> Vec<HiddenAction> {
    let p = theme::palette(ui);
    let mut out = Vec::new();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(t("hidden.title"))
                .font(theme::semibold(14.0))
                .color(p.text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(t("common.close")).clicked() {
                out.push(HiddenAction::Close);
            }
            if ui.small_button(t("hidden.change_pin")).clicked() {
                out.push(HiddenAction::ChangePin);
            }
        });
    });
    ui.add_space(4.0);
    let chats = state.hidden_conversations();
    if chats.is_empty() {
        ui.add_space(16.0);
        ui.vertical_centered(|ui| ui.weak(t("hidden.none")));
        return out;
    }
    let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for c in chats {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
            if response.hovered() {
                ui.painter().rect_filled(rect, 8.0, p.row_hover);
            }
            avatar::Avatar::conversation(c).paint(
                ui,
                state,
                rect.left_center() + vec2(32.0, 0.0),
                40.0,
            );
            crate::emoji_art::text(
                ui.painter(),
                rect.left_center() + vec2(64.0, 0.0),
                egui::Align2::LEFT_CENTER,
                &c.name,
                theme::regular(14.0),
                p.text,
            );
            let button = egui::Rect::from_center_size(
                rect.right_center() - vec2(44.0, 0.0),
                vec2(76.0, 28.0),
            );
            let unhide = ui.put(button, egui::Button::new(t("hidden.unhide")));
            if unhide.clicked() {
                out.push(HiddenAction::Unhide(c.id.clone()));
            } else if response.clicked() {
                out.push(HiddenAction::Open(c.id.clone()));
            }
        }
    });
    finger_scroll(ui, &scrolled);
    out
}

/// The PIN question for a hidden chat opened from anywhere but the viewer above (Contacts, a
/// link, a notification). It names no chat.
#[derive(Default)]
pub(crate) struct PinGate {
    pin: String,
    wrong: bool,
    /// The field has taken the focus once.
    focused: bool,
}

impl PinGate {
    /// Draws the question while one is open. Returns whether the chat was opened.
    pub(crate) fn show(&mut self, ctx: &Context, core: &mut ModelCore) -> bool {
        if core.state().pin_request().is_none() {
            *self = Self::default();
            return false;
        }
        let checkable = matches!(core.state().hidden_pin(), HiddenPin::Set(_));
        let (submit, closed) = modal::show(
            ctx,
            "hidden-pin-gate",
            t("hidden.title"),
            380.0,
            true,
            |ui| self.body(ui, checkable),
        );
        if submit {
            if let Some((_, commands)) = core.state_mut().answer_pin_request(&self.pin) {
                core.dispatch_all(commands);
                return true;
            }
            self.wrong = true;
            self.pin.clear();
        }
        if closed {
            core.state_mut().cancel_pin_request();
        }
        false
    }

    fn body(&mut self, ui: &mut Ui, checkable: bool) -> bool {
        let p = theme::palette(ui);
        let mut submit = false;
        dialog::body(ui, |ui| {
            let intro = if checkable {
                "hidden.open_intro"
            } else {
                "hidden.open_unavailable"
            };
            ui.label(RichText::new(t(intro)).color(p.text_secondary));
            if !checkable {
                return;
            }
            ui.add_space(8.0);
            let field = TextField::new("hidden-pin-open", &mut self.pin)
                .password()
                .char_limit(4)
                .kind(Kind::Number)
                .show(ui);
            if !std::mem::replace(&mut self.focused, true) {
                field.request_focus();
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if self.wrong {
                ui.label(RichText::new(t("hidden.open_wrong")).color(p.error));
            }
            ui.add_space(8.0);
            submit = Button::primary(t("common.open")).show(ui).clicked() || enter;
        });
        submit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{
        Account, ClientEvent, Conversation, ConversationKind, ListEvent, Timestamp, UserId,
    };

    #[test]
    fn the_hidden_chats_draw_headless_in_both_themes() {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut c = Conversation::new(
            ConvId::new("u:a"),
            ConversationKind::Direct {
                peer: UserId::new("a"),
            },
            "Bí mật",
        );
        c.last_activity = Timestamp(3);
        s.apply(ClientEvent::ConversationsLoaded(vec![c]));
        s.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
            "u:a",
        )])));
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(show(ui, &s).is_empty());
            });
            out.textures_delta.clear();
        }
        assert_eq!(s.hidden_conversations().len(), 1);
    }
}
