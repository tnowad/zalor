//! The navigation rail on the left (docs/ui-reference.md §2 S2, §5 step 7): the account's
//! avatar (opens the account dialog), Messages with the unread badge, Contacts, and Settings at
//! the bottom.

use crate::i18n::{t, tf};
use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2, vec2};
use zalor_model::State;
use zalor_model::zalo_icons::{CHAT_FILLED, CLOUD_Z};

use crate::{avatar, icons, theme};

pub const WIDTH: f32 = 70.0;
const TILE: Vec2 = vec2(54.0, 48.0);

/// The rail's sections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Messages,
    Contacts,
    /// The Starred tab (`SidebarTab.STAR_TAB`): the starred messages in the chat list's place.
    Starred,
    /// The zCloud tab's My Documents page (`SidebarTab.ZCLOUD_TAB`, `SHOW_ZCLOUD_PAGE`).
    Cloud,
    /// The To-do board (`TODO_TAB`): tasks assigned to and by the account, in the chat list's
    /// place (docs/re/todo.md).
    Todo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailAction {
    Section(Section),
    Account,
    Settings,
    /// Open the "My Cloud" conversation.
    Cloud,
    /// Collapse or expand the chat-list sidebar.
    ToggleSidebar,
    /// An entry of the Tools menu.
    Tool(crate::tools_menu::Tool),
}

fn is_cloud(c: &zalor_model::Conversation) -> bool {
    c.special == zalor_model::SpecialChat::MyCloud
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
#[expect(clippy::too_many_lines, reason = "the avatar and the two tile stacks")]
pub fn show(
    ui: &mut Ui,
    state: &State,
    section: Section,
    sidebar_collapsed: bool,
) -> Option<RailAction> {
    let cloud = state
        .active()
        .and_then(|id| state.conversation(id))
        .is_some_and(is_cloud);
    let has_cloud = state.conversations().any(is_cloud);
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
            .circle_stroke(center, 20.5, (1.0, p.rail_icon.gamma_multiply(0.8)));
        if state.user_mode().is_busy() {
            // The busy badge the official client puts on an avatar (`fa-busy`).
            let dot = center + vec2(14.0, 14.0);
            ui.painter().circle_filled(dot, 7.0, p.rail_bg);
            ui.painter().circle_filled(dot, 5.0, p.error);
            ui.painter()
                .hline(dot.x - 3.0..=dot.x + 3.0, dot.y, (1.5, p.on_primary));
        }
    }

    let mut y = avatar_rect.max.y + 22.0;
    let tiles = [
        (
            Icon::Chat,
            t("rail.messages"),
            Section::Messages,
            badge_label(state.total_unread()),
        ),
        (
            Icon::Glyph(icons::ADDRESS_BOOK),
            t("rail.contacts"),
            Section::Contacts,
            None,
        ),
        (
            Icon::Glyph(icons::STAR),
            t("rail.starred"),
            Section::Starred,
            None,
        ),
        (
            Icon::Glyph(icons::LIST_CHECKS),
            t("rail.todo"),
            Section::Todo,
            None,
        ),
    ];
    let todo_on = state.todo().is_enabled();
    for (icon, hint, target, badge) in tiles {
        if target == Section::Todo && !todo_on {
            continue;
        }
        let tile = Rect::from_min_size(Pos2::new(x - TILE.x / 2.0, y), TILE);
        // The cloud tile takes the highlight while My Cloud is the open conversation.
        let selected = section == target && !(cloud && target == Section::Messages);
        if self::tile(ui, tile, icon, hint, selected, badge.as_deref()) {
            action = Some(RailAction::Section(target));
        }
        y += TILE.y + 8.0;
    }

    // The bottom stack, bottom up: settings, tools, storage, My Cloud (the official rail's
    // order). Tools opens a menu ([`crate::tools_menu`]).
    let step = vec2(0.0, -(TILE.y + 8.0));
    let settings = Rect::from_min_size(
        Pos2::new(x - TILE.x / 2.0, rect.max.y - 15.0 - TILE.y),
        TILE,
    );
    if tile(
        ui,
        settings,
        Icon::Glyph(icons::GEAR_SIX),
        t("info.settings"),
        false,
        None,
    ) {
        action = Some(RailAction::Settings);
    }
    let tools = settings.translate(step);
    let response = tile_response(
        ui,
        tools,
        Icon::Glyph(icons::BRIEFCASE),
        t("rail.tools"),
        false,
        None,
    );
    if let Some(tool) = crate::tools_menu::popup(&response) {
        action = Some(RailAction::Tool(tool));
    }
    let storage = tools.translate(step);
    if tile(
        ui,
        storage,
        Icon::FolderCloud,
        t("rail.storage"),
        section == Section::Cloud,
        None,
    ) {
        action = Some(RailAction::Section(Section::Cloud));
    }
    let cloud_tile = storage.translate(step);
    if tile(
        ui,
        cloud_tile,
        Icon::CloudZ,
        t("special.cloud"),
        cloud && section == Section::Messages,
        None,
    ) && has_cloud
    {
        action = Some(RailAction::Cloud);
    }
    // The chat list's toggle (Ctrl+Shift+B) shows up on the rail only while the list is hidden.
    if sidebar_collapsed {
        let toggle = cloud_tile.translate(step);
        if tile(
            ui,
            toggle,
            Icon::Glyph(icons::SIDEBAR_SIMPLE),
            t("rail.show_sidebar"),
            true,
            None,
        ) {
            action = Some(RailAction::ToggleSidebar);
        }
    }
    action
}

/// The rail as a bottom bar for narrow windows (the whole bar panel): account, Messages,
/// Contacts, Starred, To-do, Cloud storage and Settings spread evenly.
pub fn show_bar(ui: &mut Ui, state: &State, section: Section) -> Option<RailAction> {
    let mut action = None;
    let p = theme::palette(ui);
    let rect = ui.max_rect();
    let cell = rect.width() / if state.todo().is_enabled() { 7.0 } else { 6.0 };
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
            Icon::Chat,
            t("rail.messages"),
            Some(Section::Messages),
            badge_label(state.total_unread()),
        ),
        (
            Icon::Glyph(icons::ADDRESS_BOOK),
            t("rail.contacts"),
            Some(Section::Contacts),
            None,
        ),
        (
            Icon::Glyph(icons::STAR),
            t("rail.starred"),
            Some(Section::Starred),
            None,
        ),
        (
            Icon::Glyph(icons::LIST_CHECKS),
            t("rail.todo"),
            Some(Section::Todo),
            None,
        ),
        (
            Icon::FolderCloud,
            t("rail.storage"),
            Some(Section::Cloud),
            None,
        ),
        (Icon::Glyph(icons::GEAR_SIX), t("info.settings"), None, None),
    ];
    let todo_on = state.todo().is_enabled();
    let shown = tiles
        .into_iter()
        .filter(|t| t.2 != Some(Section::Todo) || todo_on);
    for (i, (icon, hint, target, badge)) in shown.enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "six tiles")]
        let tile_rect = Rect::from_center_size(center(i as f32 + 1.0), TILE);
        let selected = target == Some(section);
        if tile(ui, tile_rect, icon, hint, selected, badge.as_deref()) {
            action = Some(target.map_or(RailAction::Settings, RailAction::Section));
        }
    }
    action
}

/// What a rail tile shows.
#[derive(Clone, Copy)]
enum Icon {
    Glyph(&'static str),
    /// The Messages bubble: solid when its tile is selected, an outline otherwise.
    Chat,
    /// A cloud with a "Z" in it: My Cloud.
    CloudZ,
    /// A folder with a small cloud at its corner: cloud storage.
    FolderCloud,
}

fn paint_icon(painter: &egui::Painter, p: &theme::Palette, at: Pos2, icon: Icon, selected: bool) {
    let white = p.rail_icon;
    if matches!(icon, Icon::Chat) {
        crate::widgets::locator(painter, at, icons::CHAT_CIRCLE_DOTS);
    }
    let glyph = |c: Pos2, g: &str, size: f32, color| {
        painter.text(
            c,
            Align2::CENTER_CENTER,
            g,
            FontId::proportional(size),
            color,
        );
    };
    let original = |c| crate::zalo_icons::has(painter.ctx(), c);
    match icon {
        Icon::Chat if selected && original(CHAT_FILLED) => {
            glyph(at, &CHAT_FILLED.to_string(), 28.0, white);
        }
        Icon::CloudZ if original(CLOUD_Z) => glyph(at, &CLOUD_Z.to_string(), 30.0, white),
        Icon::Glyph(g) => glyph(at, g, 28.0, white),
        Icon::Chat if !selected => glyph(at, icons::CHAT_CIRCLE_TEXT, 28.0, white),
        Icon::Chat => {
            // A solid bubble with a tail at the lower left and two bars of the tile's colour.
            painter.circle_filled(at + vec2(1.0, -1.0), 10.5, white);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    at + vec2(-8.0, 4.0),
                    at + vec2(-12.0, 12.0),
                    at + vec2(-2.0, 9.5),
                ],
                white,
                egui::Stroke::NONE,
            ));
            for (dy, w) in [(-3.0, 9.0), (1.0, 7.0)] {
                painter.rect_filled(
                    Rect::from_min_size(at + vec2(-3.5, dy - 1.0), vec2(w, 2.0)),
                    CornerRadius::same(1),
                    p.rail_active,
                );
            }
        }
        Icon::CloudZ => {
            glyph(at, icons::CLOUD, 30.0, white);
            painter.text(
                at + vec2(0.0, 2.0),
                Align2::CENTER_CENTER,
                "Z",
                theme::semibold(12.0),
                white,
            );
        }
        Icon::FolderCloud => {
            glyph(at + vec2(-1.0, -1.0), icons::FOLDER, 30.0, white);
            painter.circle_filled(at + vec2(7.0, 7.0), 7.5, p.rail_bg);
            glyph(at + vec2(7.0, 7.5), icons::CLOUD, 15.0, white);
        }
    }
}

fn tile(ui: &Ui, rect: Rect, icon: Icon, hint: &str, selected: bool, badge: Option<&str>) -> bool {
    tile_response(ui, rect, icon, hint, selected, badge).clicked()
}

fn tile_response(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    hint: &str,
    selected: bool,
    badge: Option<&str>,
) -> egui::Response {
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
    paint_icon(painter, p, rect.center(), icon, selected);
    if let Some(badge) = badge {
        let label = painter.layout_no_wrap(
            badge.to_owned(),
            theme::semibold(10.0),
            egui::Color32::WHITE,
        );
        let size = vec2((label.size().x + 8.0).max(16.0), 16.0);
        let badge_rect = Rect::from_center_size(rect.center() + vec2(9.5, -12.0), size);
        painter.rect_filled(badge_rect, CornerRadius::same(8), p.badge);
        painter.galley(
            badge_rect.center() - label.size() / 2.0,
            label,
            egui::Color32::PLACEHOLDER,
        );
    }
    response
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
