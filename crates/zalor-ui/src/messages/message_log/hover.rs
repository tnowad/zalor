//! The react button and the buttons beside a hovered bubble.

use super::LogAction;
use super::blocks::stands_alone;
use super::menu::menu_items;
use super::metrics::MENU_BUTTON;
use super::metrics::MENU_OFFSET;
use super::metrics::MENU_SPACING;
use super::metrics::REACT_INSET;
use super::metrics::REACT_SIZE;
use super::metrics::touch_react_space;
use super::paint::tapped;
use crate::i18n::t;
use crate::icons;
use crate::input_mode;
use crate::look::Density;
use crate::msg_select;
use crate::reactions;
use crate::theme;
use crate::tokens::size;
use crate::tokens::text;
use egui::Align2;
use egui::FontId;
use egui::Pos2;
use egui::Rect;
use egui::Sense;
use egui::Ui;
use egui::Vec2;
use egui::vec2;
use zalor_model::ConvId;
use zalor_model::Message;
use zalor_model::State;

/// Where the react button sits: straddling the bubble's bottom edge, near its right side.
pub(super) fn react_rect(bubble: Rect) -> Rect {
    Rect::from_center_size(
        Pos2::new(bubble.max.x - REACT_INSET - REACT_SIZE / 2.0, bubble.max.y),
        Vec2::splat(REACT_SIZE),
    )
}

/// What takes the react button's clicks: the button itself, or for a finger 44 pt around it that
/// start at the bubble's bottom padding, so they stay off the file card's button. A compact row
/// without reactions keeps no room under its bubble: there the target only widens, as whatever
/// reached further down would take the taps of the next message, unseen.
pub(super) fn react_target(ctx: &egui::Context, bubble: Rect, reacted: bool) -> Rect {
    let button = react_rect(bubble);
    if !input_mode::is_touch(ctx) {
        return button;
    }
    let density = crate::look::density(ctx);
    if !reacted && density == Density::Compact {
        return Rect::from_center_size(button.center(), vec2(size::TOUCH_TARGET, REACT_SIZE));
    }
    let pad = density.pad().y;
    Rect::from_center_size(
        Pos2::new(
            button.center().x,
            bubble.max.y + touch_react_space(pad) / 2.0 - pad / 2.0,
        ),
        Vec2::splat(size::TOUCH_TARGET),
    )
}

/// The hover menu's buttons, left to right: beside the bubble (right of others' bubbles, left of
/// own ones), their bottom [`MENU_OFFSET`] above the bubble's.
pub(super) fn menu_rects(bubble: Rect, outgoing: bool, count: usize) -> Vec<Rect> {
    #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
    let width = count as f32 * MENU_BUTTON + (count.saturating_sub(1)) as f32 * MENU_SPACING;
    let left = if outgoing {
        bubble.min.x - MENU_OFFSET - width
    } else {
        bubble.max.x + MENU_OFFSET
    };
    let top = (bubble.max.y - MENU_OFFSET - MENU_BUTTON).max(bubble.min.y);
    (0..count)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
            let x = left + i as f32 * (MENU_BUTTON + MENU_SPACING);
            Rect::from_min_size(Pos2::new(x, top), Vec2::splat(MENU_BUTTON))
        })
        .collect()
}

/// One round button of the hover menu.
pub(super) fn menu_button(
    ui: &Ui,
    id: egui::Id,
    rect: Rect,
    icon: &str,
    hint: &str,
) -> egui::Response {
    let p = theme::palette(ui);
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    crate::components::named(&response, || hint.to_owned());
    let painter = ui.painter();
    let r = rect.width() / 2.0;
    painter.circle_filled(rect.center(), r + 1.0, p.bubble_halo);
    painter.circle_filled(rect.center() + vec2(0.0, 1.0), r, p.bubble_shadow);
    painter.circle_filled(rect.center(), r, p.reaction_bg);
    painter.circle_filled(rect.center(), r, p.floating_menu);
    let color = if response.hovered() {
        p.primary
    } else {
        p.text_secondary
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        crate::theme::regular(text::TITLE),
        color,
    );
    response
}

/// The newest message from someone else: its react button always shows.
pub(super) fn last_incoming(state: &State, conv: &ConvId) -> Option<u64> {
    state
        .messages(conv)?
        .iter()
        .rev()
        .find(|m| !m.outgoing && !stands_alone(&m.body))
        .map(|m| m.uid)
}

/// A react button still to be painted. It hangs below its bubble, into the next row, so it is
/// painted after all the rows: on top of that row and taking its clicks.
pub(super) struct ReactButton {
    pub(super) uid: u64,
    pub(super) rect: Rect,
    pub(super) target: Rect,
    pub(super) current: Option<String>,
    pub(super) has_mine: bool,
}

pub(super) fn paint_react_buttons(ui: &Ui, buttons: &[ReactButton], actions: &mut Vec<LogAction>) {
    for b in buttons {
        if let Some(pick) = reactions::react_button(
            ui,
            b.uid,
            b.rect,
            b.target,
            b.current.as_deref(),
            b.has_mine,
        ) {
            actions.push(LogAction::React {
                uid: b.uid,
                emoji: pick.icon().map(str::to_owned),
            });
        }
    }
}

/// The react button on the bubble's bottom edge (shown on hover, and always on the newest
/// message from someone else; a click reacts, hovering opens the palette), the round reply and
/// "more" buttons beside a hovered bubble, and the context menu.
pub(super) fn hover_actions(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    m: &Message,
    bubble: Rect,
    response: &egui::Response,
    react_buttons: &mut Vec<ReactButton>,
) -> Vec<LogAction> {
    let mut actions = Vec::new();
    // Reacting, replying and pinning need the server id: pending and failed sends have none.
    let reactable = m.server_id.is_some();
    let me = state.account().map(|a| a.user_id.clone());
    let current = me.as_ref().and_then(|me| m.reactions.last_of(me));
    let has_mine = current.is_some();
    let like = react_rect(bubble);
    let buttons = menu_rects(bubble, m.outgoing, 2);
    let more_id = ui.scope_id().with(("more", m.uid));
    let more_open = egui::Popup::is_id_open(ui.ctx(), more_id.with("popup"));
    let mut area = bubble.union(like);
    for b in &buttons {
        area = area.union(*b);
    }
    // A finger resting or scrolling is not a hover: it has the long-press menu instead of the
    // buttons beside the bubble, and a tap instead of the hover for the react button.
    let touch = msg_select::touch_input(ui.ctx());
    let hovered = !touch && ui.rect_contains_pointer(area);
    if reactable
        && crate::chat_prefs::react_button(ui.ctx())
        && (hovered
            || touch && tapped(ui.ctx()) == Some(m.uid)
            || response.context_menu_opened()
            || reactions::palette_open(ui, m.uid)
            || !m.reactions.is_empty()
            || last_incoming(state, conv) == Some(m.uid))
    {
        react_buttons.push(ReactButton {
            uid: m.uid,
            rect: like,
            target: react_target(ui.ctx(), bubble, !m.reactions.is_empty()),
            current: current.map(str::to_owned),
            has_mine,
        });
    }
    if (hovered || more_open) && !reactions::palette_open(ui, m.uid) {
        if reactable
            && menu_button(
                ui,
                ui.scope_id().with(("reply", m.uid)),
                buttons[0],
                icons::ARROW_BEND_UP_LEFT,
                t("common.reply"),
            )
            .clicked()
        {
            actions.push(LogAction::Reply(m.uid));
        }
        let more = menu_button(ui, more_id, buttons[1], icons::DOTS_THREE, t("common.more"));
        egui::Popup::menu(&more)
            .align(egui::RectAlign::TOP_START)
            .show(|ui| menu_items(ui, state, conv, m, has_mine, false, &mut actions));
    }
    response.context_menu(|ui| menu_items(ui, state, conv, m, has_mine, true, &mut actions));
    actions
}
