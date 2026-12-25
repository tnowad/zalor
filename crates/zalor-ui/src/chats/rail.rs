//! The navigation rail on the left (docs/ui-reference.md §2 S2): the account's
//! avatar (opens the account dialog), Messages with the unread badge, Contacts, and Settings at
//! the bottom.

use crate::components::badge::{self, Badge};
use crate::components::focus_ring;
use crate::components::scroll::finger_scroll;
use crate::composer::quick_manager::{Manager, QuickAction};
use crate::composer::{ComposerOutput, Request};
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::tokens::text;
use crate::tokens::{radius, size, space};
use egui::scroll_area::ScrollBarVisibility;
use egui::{
    Align2, CornerRadius, FontId, Pos2, Rect, Role, ScrollArea, Sense, Ui, Vec2, WidgetInfo, vec2,
};
use egui::{Context, Response};
use zalor_model::Command;
use zalor_model::State;
use zalor_model::zalo_icons::{CHAT_FILLED, CLOUD_Z};

use crate::{avatar, icons, input_mode, theme};

pub const WIDTH: f32 = 70.0;
const TILE: Vec2 = vec2(54.0, 48.0);
/// From one tile's top to the next's.
const STEP: f32 = TILE.y + space::M;
const AVATAR: f32 = size::AVATAR_SMALL;
/// Above the avatar, under it, and below the last tile.
const TOP: f32 = 16.0;
const AVATAR_GAP: f32 = 22.0;
const BOTTOM: f32 = 15.0;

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
    /// Everything shared in every chat ([`crate::gallery`]).
    Gallery,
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
    Tool(crate::rail::Tool),
}

fn is_cloud(c: &zalor_model::Conversation) -> bool {
    c.special == zalor_model::SpecialChat::MyCloud
}

/// Draws the rail into `ui` (the whole rail panel). In a window too short for all of it,
/// Settings stays at the foot and the rest scrolls, with a caret where more is out of sight.
pub fn show(
    ui: &mut Ui,
    state: &State,
    section: Section,
    sidebar_collapsed: bool,
) -> Option<RailAction> {
    let room = ui.available_height();
    // Messages, Contacts, Starred and To-do; the sidebar toggle, My Cloud, storage, tools and
    // settings.
    let top_tiles = if state.todo().is_enabled() { 5.0 } else { 4.0 };
    let needed = TOP + AVATAR + AVATAR_GAP + (top_tiles + 5.0) * STEP + BOTTOM;
    let short = room < needed;
    let pinned = if short {
        TILE.y + space::M + BOTTOM
    } else {
        0.0
    };
    let scrolled = ScrollArea::vertical()
        .id_salt("rail-scroll")
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .auto_shrink(false)
        .max_height(room - pinned)
        .show(ui, |ui| {
            let height = if short { needed - STEP } else { room };
            let size = vec2(ui.available_width(), height);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            tiles(ui, rect, state, section, sidebar_collapsed, !short)
        });
    finger_scroll(ui, &scrolled);
    let mut action = scrolled.inner;
    if short {
        let view = scrolled.inner_rect;
        let offset = scrolled.state.clamped_offset().y;
        if offset > 0.5 {
            more_caret(ui, view, icons::CARET_UP, view.min.y);
        }
        if offset + view.height() < scrolled.content_size.y - 0.5 {
            more_caret(ui, view, icons::CARET_DOWN, view.max.y - size::ICON_SMALL);
        }
        let p = theme::palette(ui);
        let line = view.max.y + space::XXS;
        let inside = view.x_range().shrink(space::L);
        ui.painter()
            .hline(inside, line, (1.0, p.rail_icon.gamma_multiply(0.4)));
        let bottom = view.min.y + room - BOTTOM;
        let at = Rect::from_min_size(
            Pos2::new(view.center().x - TILE.x / 2.0, bottom - TILE.y),
            TILE,
        );
        if settings_tile(ui, at) {
            action = Some(RailAction::Settings);
        }
    }
    action
}

/// A caret over the edge of the scrolling rail, from `top` down. It takes no clicks.
fn more_caret(ui: &Ui, view: Rect, glyph: &str, top: f32) {
    let p = theme::palette(ui);
    // The strip that says the rail goes on, as tall as its caret.
    let height = size::ICON_SMALL;
    let strip = Rect::from_min_size(Pos2::new(view.min.x, top), vec2(view.width(), height));
    ui.painter().rect_filled(strip, 0.0, p.rail_bg);
    ui.painter().text(
        strip.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(height),
        p.rail_icon,
    );
}

fn settings_tile(ui: &Ui, at: Rect) -> bool {
    let icon = Icon::Glyph(icons::GEAR_SIX);
    tile(ui, at, icon, t("info.settings"), false, 0)
}

/// The avatar, the sections from the top and the other tiles from the bottom of `rect`;
/// Settings, the lowest, only `with_settings`.
#[expect(clippy::too_many_lines, reason = "the avatar and the two tile stacks")]
fn tiles(
    ui: &Ui,
    rect: Rect,
    state: &State,
    section: Section,
    sidebar_collapsed: bool,
    with_settings: bool,
) -> Option<RailAction> {
    let cloud = state
        .active()
        .and_then(|id| state.conversation(id))
        .is_some_and(is_cloud);
    let has_cloud = state
        .conversations()
        .any(|c| is_cloud(c) && !state.is_hidden(&c.id));
    let mut action = None;
    let p = theme::palette(ui);
    let x = rect.center().x;

    // Own avatar.
    let center = Pos2::new(x, rect.min.y + TOP + AVATAR / 2.0);
    let avatar_rect = Rect::from_center_size(center, Vec2::splat(AVATAR));
    if account_button(ui, state, "rail-account", center, AVATAR, f32::INFINITY) {
        action = Some(RailAction::Account);
    }
    if state.account().is_some() {
        ui.painter()
            .circle_stroke(center, 20.5, (1.0, p.rail_icon.gamma_multiply(0.8)));
        if state.user_mode().is_busy() {
            // The busy badge the official client puts on an avatar (`fa-busy`).
            let dot = center + vec2(14.0, 14.0);
            ui.painter().circle_filled(dot, 7.0, p.rail_bg);
            ui.painter().circle_filled(dot, 5.0, p.badge);
            ui.painter()
                .hline(dot.x - 3.0..=dot.x + 3.0, dot.y, (1.5, p.on_primary));
        }
    }

    let mut y = avatar_rect.max.y + AVATAR_GAP;
    let sections = [
        (
            Icon::Chat,
            t("rail.messages"),
            Section::Messages,
            state.total_unread(),
        ),
        (
            Icon::Glyph(icons::ADDRESS_BOOK),
            t("rail.contacts"),
            Section::Contacts,
            0,
        ),
        (
            Icon::Glyph(icons::STAR),
            t("rail.starred"),
            Section::Starred,
            0,
        ),
        (
            Icon::Glyph(icons::SQUARES_FOUR),
            t("gal.title"),
            Section::Gallery,
            0,
        ),
        (
            Icon::Glyph(icons::LIST_CHECKS),
            t("rail.todo"),
            Section::Todo,
            0,
        ),
    ];
    let todo_on = state.todo().is_enabled();
    for (icon, hint, target, unread) in sections {
        if target == Section::Todo && !todo_on {
            continue;
        }
        let at = Rect::from_min_size(Pos2::new(x - TILE.x / 2.0, y), TILE);
        // The cloud tile takes the highlight while My Cloud is the open conversation.
        let selected = section == target && !(cloud && target == Section::Messages);
        if tile(ui, at, icon, hint, selected, unread) {
            action = Some(RailAction::Section(target));
        }
        y += STEP;
    }

    // The bottom stack, bottom up: settings, tools, storage, My Cloud (the official rail's
    // order), then the chat list's toggle. Tools opens a menu ([`crate::tools_menu`]).
    let step = vec2(0.0, -STEP);
    let lowest = Rect::from_min_size(
        Pos2::new(x - TILE.x / 2.0, rect.max.y - BOTTOM - TILE.y),
        TILE,
    );
    let tools = if with_settings {
        if settings_tile(ui, lowest) {
            action = Some(RailAction::Settings);
        }
        lowest.translate(step)
    } else {
        lowest
    };
    let response = tile_response(
        ui,
        tools,
        Icon::Glyph(icons::BRIEFCASE),
        t("rail.tools"),
        false,
        0,
    );
    if let Some(tool) = crate::rail::popup(&response) {
        action = Some(RailAction::Tool(tool));
    }
    let storage = tools.translate(step);
    if tile(
        ui,
        storage,
        Icon::FolderCloud,
        t("rail.storage"),
        section == Section::Cloud,
        0,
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
        0,
    ) && has_cloud
    {
        action = Some(RailAction::Cloud);
    }
    // Its key with a pointer; lit while the list is hidden. The words name the default.
    let hint = if sidebar_collapsed {
        t("rail.show_sidebar")
    } else {
        t("rail.hide_sidebar")
    }
    .replace(
        "Ctrl+Shift+B",
        &crate::shortcuts::keys_text(ui.ctx(), crate::shortcuts::Action::ToggleSidebar),
    );
    if tile(
        ui,
        cloud_tile.translate(step),
        Icon::Glyph(icons::SIDEBAR_SIMPLE),
        &hint,
        sidebar_collapsed,
        0,
    ) {
        action = Some(RailAction::ToggleSidebar);
    }
    action
}

/// The account's avatar, `side` across: opens the account dialog.
fn account_button(
    ui: &Ui,
    state: &State,
    salt: &str,
    center: Pos2,
    side: f32,
    widest: f32,
) -> bool {
    let Some(account) = state.account() else {
        return false;
    };
    let target = input_mode::target(ui.ctx(), side);
    let area = Rect::from_center_size(center, vec2(target.min(widest), target));
    let hint = tf("rail.account", &[("name", &account.display_name)]);
    let response = ui
        .interact(area, ui.scope_id().with(salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&hint);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &hint));
    avatar::show(
        ui,
        state,
        center,
        side,
        (&account.display_name, account.user_id.as_str()),
        account.avatar_url.as_deref(),
    );
    let ring = theme::palette(ui).rail_icon;
    focus_ring(ui, &response, area, radius::CARD, ring);
    response.clicked()
}

/// Whether the bar of a window this wide leaves Cloud storage out.
pub(crate) fn bar_folds_storage(width: f32, state: &State) -> bool {
    let cells = if state.todo().is_enabled() { 8.0 } else { 7.0 };
    width / cells < crate::tokens::size::TOUCH_TARGET
}

/// The rail as a bottom bar for narrow windows (the whole bar panel): account, Messages,
/// Contacts, Starred, To-do, Cloud storage and Settings spread evenly.
pub fn show_bar(ui: &mut Ui, state: &State, section: Section) -> Option<RailAction> {
    let mut action = None;
    let p = theme::palette(ui);
    let rect = ui.max_rect();
    let cells = if state.todo().is_enabled() { 8.0 } else { 7.0 };
    // Where eight do not fit a finger each, Cloud storage is behind the gallery.
    let fold = bar_folds_storage(rect.width(), state);
    let cell = rect.width() / if fold { cells - 1.0 } else { cells };
    let center = |i: f32| Pos2::new(rect.min.x + cell * (i + 0.5), rect.center().y);

    if state.account().is_some() {
        let c = center(0.0);
        if account_button(ui, state, "bar-account", c, 32.0, cell) {
            action = Some(RailAction::Account);
        }
        ui.painter()
            .circle_stroke(c, 16.5, (1.5, p.rail_icon.gamma_multiply(0.6)));
    }
    let tiles = [
        (
            Icon::Chat,
            t("rail.messages"),
            Some(Section::Messages),
            state.total_unread(),
        ),
        (
            Icon::Glyph(icons::ADDRESS_BOOK),
            t("rail.contacts"),
            Some(Section::Contacts),
            0,
        ),
        (
            Icon::Glyph(icons::STAR),
            t("rail.starred"),
            Some(Section::Starred),
            0,
        ),
        (
            Icon::Glyph(icons::SQUARES_FOUR),
            t("gal.title"),
            Some(Section::Gallery),
            0,
        ),
        (
            Icon::Glyph(icons::LIST_CHECKS),
            t("rail.todo"),
            Some(Section::Todo),
            0,
        ),
        (
            Icon::FolderCloud,
            t("rail.storage"),
            Some(Section::Cloud),
            0,
        ),
        (Icon::Glyph(icons::GEAR_SIX), t("info.settings"), None, 0),
    ];
    let todo_on = state.todo().is_enabled();
    let shown = tiles
        .into_iter()
        .filter(|t| t.2 != Some(Section::Todo) || todo_on)
        .filter(|t| t.2 != Some(Section::Cloud) || !fold);
    // Seven cells on the narrowest phone are thinner than a tile.
    let width = TILE.x.min(cell);
    for (i, (icon, hint, target, unread)) in shown.enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "six tiles")]
        let tile_rect = Rect::from_center_size(center(i as f32 + 1.0), vec2(width, TILE.y));
        let selected = target == Some(section);
        if tile(ui, tile_rect, icon, hint, selected, unread) {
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
                    CornerRadius::same(radius::HAIR),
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
                theme::semibold(text::CAPTION),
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

fn tile(ui: &Ui, rect: Rect, icon: Icon, hint: &str, selected: bool, unread: u32) -> bool {
    tile_response(ui, rect, icon, hint, selected, unread).clicked()
}

fn tile_response(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    hint: &str,
    selected: bool,
    unread: u32,
) -> egui::Response {
    let p = theme::palette(ui);
    let response = ui
        .interact(rect, ui.scope_id().with(("rail", hint)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Button, true, hint);
        info.selected = selected.then_some(true);
        info
    });
    // Keyboard focus may be on a tile scrolled out of sight.
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let painter = ui.painter();
    let corner = CornerRadius::same(radius::CARD);
    if selected {
        painter.rect_filled(rect, corner, p.rail_active);
    } else if response.hovered() {
        painter.rect_filled(rect, corner, p.rail_active.gamma_multiply(0.5));
    }
    paint_icon(painter, p, rect.center(), icon, selected);
    if unread > 0 {
        // Over the icon's top right corner.
        let right = rect.center() + vec2(19.0, -12.0);
        Badge::new(unread)
            .cap(badge::CAP_CHAT_LIST)
            .paint(painter, p, right);
    }
    focus_ring(ui, &response, rect, corner, p.rail_icon);
    response
}

// The rail's Tools menu, after the official "zBusiness Tool" popover (`STR_BUSINESS_TOOL`):
// quick messages, conversation labels and auto reply. (Starred messages have their own rail tile; broadcast
// is a business-plan tool and is not offered.)

/// A menu entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    QuickMessages,
    Labels,
    AutoReply,
    CallHistory,
    /// Locks at once, as the keys do: a finger has no keys.
    LockNow,
}

impl Tool {
    pub const ALL: [Tool; 5] = [
        Tool::CallHistory,
        Tool::QuickMessages,
        Tool::Labels,
        Tool::AutoReply,
        Tool::LockNow,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Tool::QuickMessages => "tools.quick_messages",
            Tool::Labels => "list.manage_labels",
            Tool::AutoReply => "autoreply.title",
            Tool::CallHistory => "calls.history",
            Tool::LockNow => "tools.lock_now",
        }
    }
}

/// The menu on the rail's Tools tile; returns the entry that was clicked.
pub fn popup(tile: &Response) -> Option<Tool> {
    let mut picked = None;
    egui::Popup::menu(tile).show(|ui| {
        ui.set_min_width(200.0);
        crate::components::menu_body(ui, |ui| {
            for tool in Tool::ALL {
                if ui.button(t(tool.label_key())).clicked() {
                    picked = Some(tool);
                    ui.close();
                }
            }
        });
    });
    picked
}

/// The dialogs the menu opens (those that do not belong to the chat list).
#[derive(Default)]
pub struct ToolsUi {
    quick: Manager,
}

impl ToolsUi {
    pub fn open_quick_messages(&mut self, core: &mut ModelCore) {
        self.quick.open(core.state());
        let command = core.state_mut().request_quick_messages();
        core.dispatch_all(command);
    }

    /// Draws the open dialogs.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        let mut out = Vec::new();
        egui::Area::new(egui::Id::unique("zalor-tools"))
            .order(egui::Order::Background)
            .interactable(false)
            .show(ctx, |ui| self.quick.show(ui, core.state(), &mut out));
        for output in out {
            let command: Option<Command> = match output {
                ComposerOutput::Quick(QuickAction::Save { id, keyword, text }) => {
                    core.state_mut().save_quick_message(id, &keyword, &text)
                }
                ComposerOutput::Quick(QuickAction::Delete(id)) => {
                    core.state_mut().delete_quick_message(id)
                }
                ComposerOutput::Request(Request::QuickMessages) => {
                    core.state_mut().request_quick_messages()
                }
                _ => None,
            };
            core.dispatch_all(command);
        }
    }
}
