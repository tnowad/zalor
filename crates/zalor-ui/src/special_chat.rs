//! Conversations the official client draws differently (docs/re/oa-templates.md §3, §4):
//!
//! - "My Cloud" / "My Documents" (`send2me_id`): a cloud icon instead of an avatar, and the
//!   subtitle "Save and sync data across devices" instead of a last-seen line.
//! - Official Accounts: the avatar with a verified badge in its corner when verified, and the
//!   subtitle "Official account".

use crate::i18n::t;
use egui::{Pos2, Ui};
use zalor_model::{Conversation, SpecialChat, State};

use crate::avatar;

/// The header subtitle of a special conversation.
pub(crate) fn subtitle(c: &Conversation) -> Option<&'static str> {
    match c.special {
        SpecialChat::MyCloud => Some(t("special.cloud")),
        SpecialChat::Official { .. } => Some(t("special.oa")),
        SpecialChat::None => None,
    }
}

/// The conversation's avatar centred on `center`: the cloud tile for My Cloud, the picture
/// (or initials) with a verified badge for verified Official Accounts, a composite of the
/// members for a group without a picture, else the usual avatar ([`avatar::Avatar::conversation`]).
pub(crate) fn avatar(ui: &Ui, state: &State, c: &Conversation, center: Pos2, diameter: f32) {
    avatar::Avatar::conversation(c).paint(ui, state, center, diameter);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{ConvId, ConversationKind, UserId};

    fn conv(special: SpecialChat) -> Conversation {
        let mut c = Conversation::new(
            ConvId::new("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Zalo",
        );
        c.special = special;
        c
    }

    #[test]
    fn subtitles() {
        assert_eq!(subtitle(&conv(SpecialChat::None)), None);
        assert_eq!(
            subtitle(&conv(SpecialChat::MyCloud)),
            Some("Save and sync data across devices")
        );
        assert_eq!(
            subtitle(&conv(SpecialChat::Official { verified: false })),
            Some("Official account")
        );
    }

    #[test]
    fn avatars_draw_headless() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let state = State::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for s in [
                SpecialChat::None,
                SpecialChat::MyCloud,
                SpecialChat::Official { verified: true },
            ] {
                avatar(ui, &state, &conv(s), Pos2::new(30.0, 30.0), 48.0);
            }
        });
        out.textures_delta.clear();
    }
}
