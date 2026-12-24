//! The hidden chats, shown in the chat list's place once the hidden-chat PIN is typed into the
//! search field (the official client's way in: "Enter PIN to view hidden conversation(s)",
//! `docs/re/chat-list-actions.md` §11). Each chat can be opened or unhidden; the PIN can be
//! changed from here.

use egui::{RichText, ScrollArea, Sense, Ui, vec2};
use zalor_model::{ConvId, State};

use crate::components::scroll::finger_scroll;
use crate::i18n::t;
use crate::{avatar, theme};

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
