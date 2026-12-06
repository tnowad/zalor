//! Conversations the official client draws differently (docs/re/oa-templates.md §3, §4):
//!
//! - "My Cloud" / "My Documents" (`send2me_id`): a cloud icon instead of an avatar, and the
//!   subtitle "Save and sync data across devices" instead of a last-seen line.
//! - Official Accounts: the avatar with a verified badge in its corner when verified, and the
//!   subtitle "Official account".

use egui::{Align2, Color32, FontId, Pos2, Ui};
use zalor_model::{Conversation, SpecialChat, State};

use crate::{avatar, icons};

/// The blue of the cloud tile and the verified badge.
const ZALO_BLUE: Color32 = Color32::from_rgb(0x00, 0x68, 0xff);

/// The header subtitle of a special conversation.
pub(crate) fn subtitle(c: &Conversation) -> Option<&'static str> {
    match c.special {
        SpecialChat::MyCloud => Some("Save and sync data across devices"),
        SpecialChat::Official { .. } => Some("Official account"),
        SpecialChat::None => None,
    }
}

/// The conversation's avatar centred on `center`: the cloud tile for My Cloud, the picture
/// (or initials) with a verified badge for verified Official Accounts, else the usual avatar.
pub(crate) fn avatar(ui: &Ui, state: &State, c: &Conversation, center: Pos2, diameter: f32) {
    if c.special == SpecialChat::MyCloud {
        let painter = ui.painter();
        painter.circle_filled(center, diameter / 2.0, ZALO_BLUE);
        painter.text(
            center,
            Align2::CENTER_CENTER,
            icons::CLOUD,
            FontId::proportional((diameter * 0.5).round()),
            Color32::WHITE,
        );
        return;
    }
    avatar::show(
        ui,
        state,
        center,
        diameter,
        (&c.name, c.id.as_str()),
        c.avatar_url.as_deref(),
    );
    if c.special == (SpecialChat::Official { verified: true }) {
        verified_badge(ui, center, diameter);
    }
}

/// A small check badge on the lower right of a `diameter` avatar at `center`.
pub(crate) fn verified_badge(ui: &Ui, center: Pos2, diameter: f32) {
    let r = (diameter * 0.18).max(6.0);
    let at = center + egui::vec2(diameter, diameter) * 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    let painter = ui.painter();
    painter.circle_filled(at, r + 1.5, Color32::WHITE);
    painter.circle_filled(at, r, ZALO_BLUE);
    painter.text(
        at,
        Align2::CENTER_CENTER,
        icons::CHECK,
        FontId::proportional((r * 1.4).round()),
        Color32::WHITE,
    );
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
