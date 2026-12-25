//! The hidden chats, shown in the chat list's place once the hidden-chat PIN is typed into the
//! search field (the official client's way in: "Enter PIN to view hidden conversation(s)",
//! `docs/re/chat-list-actions.md` §11). Each chat can be opened or unhidden; the PIN can be
//! changed from here.

use crate::tokens::{space, text};
use egui::{Context, Id, RichText, ScrollArea, Ui};
use zalor_model::{ConvId, HiddenPin, State};

use crate::components::button::Button;
use crate::components::dialog::{self, Footer};
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::components::scroll::finger_scroll;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::keyboard::Kind;
use crate::model::ModelCore;
use crate::tokens::size;
use crate::{avatar, modal, theme};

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
    let font = theme::semibold(text::BODY);
    let width = |words: &str| {
        ui.painter()
            .layout_no_wrap(words.to_owned(), font.clone(), p.text)
            .size()
            .x
    };
    // Each button is its words and some padding.
    let needed = width(t("hidden.title"))
        + width(t("common.close"))
        + width(t("hidden.change_pin"))
        + 6.0 * space::L;
    let title = RichText::new(t("hidden.title"))
        .font(font.clone())
        .color(p.text);
    let mut buttons = |ui: &mut Ui| {
        if Button::text(t("common.close")).show(ui).clicked() {
            out.push(HiddenAction::Close);
        }
        if Button::text(t("hidden.change_pin")).show(ui).clicked() {
            out.push(HiddenAction::ChangePin);
        }
    };
    if needed > ui.available_width() {
        ui.label(title);
        ui.horizontal_wrapped(&mut buttons);
    } else {
        ui.horizontal(|ui| {
            ui.label(title);
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, &mut buttons);
        });
    }
    ui.add_space(space::XS);
    let chats = state.hidden_conversations();
    if chats.is_empty() {
        EmptyState::new(t("hidden.none")).show(ui);
        return out;
    }
    let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for c in chats {
            let paint = |ui: &Ui, center: egui::Pos2| {
                avatar::Avatar::conversation(c).paint(ui, state, center, size::AVATAR_SMALL);
            };
            let mut unhide = false;
            let response = ListRow::new(Id::unique(("hidden-chat", c.id.as_str())), &c.name)
                .avatar_sized(size::AVATAR_SMALL, &paint)
                .show_with(ui, |ui| {
                    unhide = Button::secondary(t("hidden.unhide")).show(ui).clicked();
                });
            if unhide {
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
}

impl PinGate {
    /// Draws the question while one is open. Returns the chat whose PIN was just given, for
    /// the caller to open.
    pub(crate) fn show(&mut self, ctx: &Context, core: &mut ModelCore) -> Option<ConvId> {
        if core.state().pin_request().is_none() {
            *self = Self::default();
            return None;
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
            if let Some(conv) = core.state_mut().answer_pin_request(&self.pin) {
                return Some(conv);
            }
            self.wrong = true;
            self.pin.clear();
        }
        if closed {
            core.state_mut().cancel_pin_request();
        }
        None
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
            ui.add_space(space::M);
            TextField::new("hidden-pin-open", &mut self.pin)
                .name(t("hidden.pin_title"))
                .password()
                .char_limit(4)
                .kind(Kind::Number)
                .autofocus()
                .submits()
                .show(ui);
            if self.wrong {
                crate::components::note::error(ui, t("hidden.open_wrong"));
            }
            ui.add_space(space::M);
            let footer = Footer::new(t("common.open")).without_cancel().flush();
            submit = footer.show(ui).is_some();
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
