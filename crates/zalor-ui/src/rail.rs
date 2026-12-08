//! The navigation rail on the left (docs/ui-reference.md §2 S2, §5 step 7): the account's
//! avatar (opens the account dialog), Messages with the unread badge, Contacts, and Settings at
//! the bottom.

use crate::i18n::{t, tf};
use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2, vec2};
use zalor_model::State;

use crate::{avatar, icons, theme};

pub const WIDTH: f32 = 70.0;
const TILE: Vec2 = vec2(54.0, 48.0);

/// The rail's sections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Messages,
    Contacts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailAction {
    Section(Section),
    Account,
    Settings,
    /// Collapse or expand the chat-list sidebar.
    ToggleSidebar,
}

/// The rail badge: the count, capped at "5+" like the reference.
pub fn badge_label(unread: u32) -> Option<String> {
    match unread {
        0 => None,
        1..=5 => Some(unread.to_string()),
        _ => Some("5+".to_owned()),
    }
}

/// Draws the rail into `ui` (the whole rail panel).
pub fn show(
    ui: &mut Ui,
    state: &State,
    section: Section,
    sidebar_collapsed: bool,
) -> Option<RailAction> {
    let mut action = None;
    let p = theme::palette(ui);
    let rect = ui.max_rect();
    let x = rect.center().x;

    // Own avatar.
    let center = Pos2::new(x, rect.min.y + 16.0 + 20.0);
    let avatar_rect = Rect::from_center_size(center, Vec2::splat(40.0));
    let response = ui
        .interact(
            avatar_rect,
            ui.scope_id().with("rail-account"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(account) = state.account() {
        avatar::show(
            ui,
            state,
            center,
            40.0,
            (&account.display_name, account.user_id.as_str()),
            account.avatar_url.as_deref(),
        );
        let response =
            response.on_hover_text(tf("rail.account", &[("name", &account.display_name)]));
        if response.clicked() {
            action = Some(RailAction::Account);
        }
        ui.painter()
            .circle_stroke(center, 20.5, (1.5, p.rail_icon.gamma_multiply(0.6)));
    }

    let mut y = avatar_rect.max.y + 20.0;
    let tiles = [
        (
            icons::CHAT_CIRCLE_DOTS,
            t("rail.messages"),
            Section::Messages,
            badge_label(state.total_unread()),
        ),
        (
            icons::ADDRESS_BOOK,
            t("rail.contacts"),
            Section::Contacts,
            None,
        ),
    ];
    for (icon, hint, target, badge) in tiles {
        let tile = Rect::from_min_size(Pos2::new(x - TILE.x / 2.0, y), TILE);
        if self::tile(ui, tile, icon, hint, section == target, badge.as_deref()) {
            action = Some(RailAction::Section(target));
        }
        y += TILE.y + 8.0;
    }

    let settings = Rect::from_min_size(
        Pos2::new(x - TILE.x / 2.0, rect.max.y - 12.0 - TILE.y),
        TILE,
    );
    if tile(
        ui,
        settings,
        icons::GEAR_SIX,
        t("info.settings"),
        false,
        None,
    ) {
        action = Some(RailAction::Settings);
    }
    // Above Settings: the sidebar toggle, lit while the sidebar is shown.
    let toggle = settings.translate(vec2(0.0, -(TILE.y + 8.0)));
    let hint = if sidebar_collapsed {
        t("rail.show_sidebar")
    } else {
        t("rail.hide_sidebar")
    };
    if tile(
        ui,
        toggle,
        icons::SIDEBAR_SIMPLE,
        hint,
        !sidebar_collapsed,
        None,
    ) {
        action = Some(RailAction::ToggleSidebar);
    }
    action
}

/// The rail as a bottom bar for narrow windows (the whole bar panel): account, Messages,
/// Contacts and Settings spread evenly.
pub fn show_bar(ui: &mut Ui, state: &State, section: Section) -> Option<RailAction> {
    let mut action = None;
    let p = theme::palette(ui);
    let rect = ui.max_rect();
    let cell = rect.width() / 4.0;
    let center = |i: f32| Pos2::new(rect.min.x + cell * (i + 0.5), rect.center().y);

    if let Some(account) = state.account() {
        let c = center(0.0);
        let response = ui
            .interact(
                Rect::from_center_size(c, TILE),
                ui.scope_id().with("bar-account"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tf("rail.account", &[("name", &account.display_name)]));
        avatar::show(
            ui,
            state,
            c,
            32.0,
            (&account.display_name, account.user_id.as_str()),
            account.avatar_url.as_deref(),
        );
        ui.painter()
            .circle_stroke(c, 16.5, (1.5, p.rail_icon.gamma_multiply(0.6)));
        if response.clicked() {
            action = Some(RailAction::Account);
        }
    }
    let tiles = [
        (
            icons::CHAT_CIRCLE_DOTS,
            t("rail.messages"),
            Some(Section::Messages),
            badge_label(state.total_unread()),
        ),
        (
            icons::ADDRESS_BOOK,
            t("rail.contacts"),
            Some(Section::Contacts),
            None,
        ),
        (icons::GEAR_SIX, t("info.settings"), None, None),
    ];
    for (i, (icon, hint, target, badge)) in tiles.into_iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "three tiles")]
        let tile_rect = Rect::from_center_size(center(i as f32 + 1.0), TILE);
        let selected = target == Some(section);
        if tile(ui, tile_rect, icon, hint, selected, badge.as_deref()) {
            action = Some(target.map_or(RailAction::Settings, RailAction::Section));
        }
    }
    action
}

fn tile(ui: &Ui, rect: Rect, icon: &str, hint: &str, selected: bool, badge: Option<&str>) -> bool {
    let p = theme::palette(ui);
    let response = ui
        .interact(rect, ui.scope_id().with(("rail", hint)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::same(8), p.rail_active);
    } else if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(8),
            p.rail_active.gamma_multiply(0.5),
        );
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(24.0),
        p.rail_icon,
    );
    if let Some(badge) = badge {
        let label = painter.layout_no_wrap(
            badge.to_owned(),
            theme::semibold(10.0),
            egui::Color32::WHITE,
        );
        let size = vec2((label.size().x + 8.0).max(16.0), 16.0);
        let badge_rect = Rect::from_center_size(rect.center() + vec2(12.0, -11.0), size);
        painter.rect(
            badge_rect,
            CornerRadius::same(8),
            p.badge,
            (1.5, p.rail_bg),
            egui::StrokeKind::Outside,
        );
        painter.galley(
            badge_rect.center() - label.size() / 2.0,
            label,
            egui::Color32::PLACEHOLDER,
        );
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_cap_at_five() {
        assert_eq!(badge_label(0), None);
        assert_eq!(badge_label(5).as_deref(), Some("5"));
        assert_eq!(badge_label(6).as_deref(), Some("5+"));
    }
}
