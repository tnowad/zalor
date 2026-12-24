//! "Use avatar as background" (Settings, Chat background; Zalo PC `STR_USER_AVATAR_AS_BACKGROUND`,
//! `useChatBg`, off by default): a soft copy of the conversation's picture behind the messages,
//! for groups and friends, in the light theme only.

use egui::{Context, Id, Rect, Ui, vec2};
use zalor_model::{ConvId, Conversation, SpecialChat, State};

use crate::{avatar, media};

fn id() -> Id {
    Id::unique("zalor-avatar-background")
}

/// The setting, handed in by the app each frame.
pub(crate) fn set(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(id(), on));
}

fn on(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(id())).unwrap_or(false)
}

/// The picture to put behind `c`, if it gets one.
fn picture(c: &Conversation) -> Option<&str> {
    let friend_or_group = c.is_group() || (!c.stranger && c.special == SpecialChat::None);
    c.avatar_url
        .as_deref()
        .filter(|url| friend_or_group && !avatar::is_default_url(url))
}

/// Paints the background of `conv` over the whole of `ui`, before the messages.
pub(crate) fn paint(ui: &Ui, state: &State, conv: &ConvId) {
    if !on(ui.ctx()) || ui.visuals().dark_mode {
        return;
    }
    let Some(url) = state.conversation(conv).and_then(picture) else {
        return;
    };
    // The smallest size the server has: stretched over the view it is already soft.
    let Some(texture) = media::texture(ui, state, &avatar::thumb_url(url, 120.0)) else {
        return;
    };
    let area = ui.max_rect();
    let side = area.width().max(area.height());
    let square = Rect::from_center_size(area.center(), vec2(side, side));
    let painter = ui.painter().with_clip_rect(area);
    let uv = avatar::square_uv(texture.size_vec2());
    painter.image(texture.id(), square, uv, crate::tokens::overlay::UNTINTED);
    // A few faint shifted copies blur the edges the stretch leaves.
    let step = side / 24.0;
    for offset in [
        vec2(-step, 0.0),
        vec2(step, 0.0),
        vec2(0.0, -step),
        vec2(0.0, step),
        vec2(-step, -step),
        vec2(step, step),
    ] {
        painter.image(
            texture.id(),
            square.translate(offset),
            uv,
            crate::tokens::overlay::FILL_STRONG,
        );
    }
    // Mostly the chat colour on top, so text stays as readable as without a picture.
    let veil = crate::theme::palette(ui).chat_bg.gamma_multiply(0.82);
    painter.rect_filled(area, 0.0, veil);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{ConversationKind, UserId};

    #[test]
    fn friends_and_groups_with_a_picture_get_one() {
        let mut c = Conversation::new(
            ConvId::new("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Lan",
        );
        assert_eq!(picture(&c), None, "no picture");
        c.avatar_url = Some("https://ex.test/a.jpg".into());
        assert_eq!(picture(&c), Some("https://ex.test/a.jpg"));
        c.stranger = true;
        assert_eq!(picture(&c), None, "a stranger");
    }
}
