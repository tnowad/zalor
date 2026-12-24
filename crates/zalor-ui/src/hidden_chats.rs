//! The hidden chats, shown in the chat list's place once the hidden-chat PIN is typed into the
//! search field (the official client's way in: "Enter PIN to view hidden conversation(s)",
//! `docs/re/chat-list-actions.md` §11). Each chat can be opened or unhidden; the PIN can be
//! changed from here.

use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::tokens::size;
use egui::{Id, RichText, ScrollArea, Ui};
use zalor_model::{ConvId, State};

use crate::components::scroll::finger_scroll;
use crate::i18n::t;
use crate::{avatar, theme};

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
            if Button::text(t("common.close")).show(ui).clicked() {
                out.push(HiddenAction::Close);
            }
            if Button::text(t("hidden.change_pin")).show(ui).clicked() {
                out.push(HiddenAction::ChangePin);
            }
        });
    });
    ui.add_space(4.0);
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
