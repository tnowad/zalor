//! The conversation info panel on the right (a full page on a phone; docs/ui-reference.md §2
//! S3/S4): title,
//! avatar and name, quick actions, then collapsible sections for members, reminders, polls and
//! notes (`group_tools`), photos and videos, files and links found in the loaded messages.

use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use std::collections::{HashMap, HashSet};

use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Role, ScrollArea, Sense, Ui, Vec2,
    WidgetInfo, vec2,
};
use zalor_model::{
    AttachmentKind, ConvId, ConversationKind, Message, MessageBody, MessageWindow, State,
};

use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::{focus_ring, touch_rows};
use crate::group_tools::{self, Intent, cards};
use crate::layout::LayoutMode;
use crate::message_log::{find_links, link_url};
use crate::tokens::{radius, size, space, text};
use crate::{avatar, icons, input_mode, media, theme};

pub const WIDTH: f32 = 344.0;
/// Title bar, divider line included: its divider lines up with the conversation header's.
const HEADER: f32 = 69.0;
const BAND: f32 = 8.0;
const SHOWN: usize = 8;

#[derive(Default)]
pub struct InfoPanel {
    /// Collapsed sections, by title.
    collapsed: HashMap<&'static str, bool>,
    /// What [`collect`] found, for the conversation and window revision it was built from:
    /// scanning every loaded message for links each frame was a hot spot with long histories.
    shared: Option<(ConvId, u64, Shared)>,
    /// The Mute button's choices, until the window takes them ([`InfoPanel::take_mutes`]).
    mutes: Vec<crate::mute::MuteRequest>,
    /// The quick action "Add members" was clicked ([`InfoPanel::take_add_members`]).
    add_members: bool,
    /// "Export chat" was clicked for this chat ([`InfoPanel::take_export`]).
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "no export on the web")
    )]
    export: Option<ConvId>,
    /// The group board rows that are open, by key.
    boards: HashSet<&'static str>,
}

/// Pictures (name, url, video), files and links of the loaded messages, newest first.
#[derive(Default)]
struct Shared {
    media: Vec<(String, Option<String>, bool)>,
    files: Vec<(String, u64)>,
    links: Vec<String>,
    places: Vec<crate::place_ui::Entry>,
}

fn collect<'a>(messages: impl DoubleEndedIterator<Item = &'a Message>) -> Shared {
    let mut shared = Shared::default();
    let mut seen = HashSet::new();
    for m in messages.rev() {
        match &m.body {
            MessageBody::Attachment(a) => match a.kind {
                AttachmentKind::Image { .. } | AttachmentKind::Gif { .. } => {
                    let url = a.preview_url().map(str::to_owned);
                    shared.media.push((a.name.clone(), url, false));
                }
                AttachmentKind::Video { .. } => {
                    let url = a.preview_url().map(str::to_owned);
                    shared.media.push((a.name.clone(), url, true));
                }
                AttachmentKind::File | AttachmentKind::Voice => {
                    shared.files.push((a.name.clone(), a.size));
                }
            },
            MessageBody::Link(l) => {
                if seen.insert(l.url.clone()) {
                    shared.links.push(l.url.clone());
                }
            }
            MessageBody::Location(_) => shared.places.extend(crate::place_ui::entry(m)),
            MessageBody::Text(text) | MessageBody::RichText(zalor_model::RichText { text, .. }) => {
                for range in find_links(text) {
                    let url = link_url(&text[range]);
                    if seen.insert(url.clone()) {
                        shared.links.push(url);
                    }
                }
            }
            _ => {}
        }
    }
    shared
}

impl InfoPanel {
    /// The panel over the conversation: a drawer on the window's right edge, above a scrim (the
    /// medium layout), or a page of its own with a back button (the narrow one). Returns whether
    /// the user closed it (that button, a click on the scrim or Escape) and what the user did in the poll, reminder and note sections.
    pub fn drawer(
        &mut self,
        ctx: &egui::Context,
        state: &State,
        conv: &ConvId,
    ) -> (bool, Vec<Intent>) {
        let screen = ctx.content_rect();
        let page = LayoutMode::for_width(screen.width()).single_pane();
        let size = if page {
            screen.size()
        } else {
            vec2(WIDTH, screen.height())
        };
        let style = ctx.style_of(ctx.theme());
        let p = theme::palette_in(ctx, style.visuals.dark_mode);
        let id = egui::Id::unique("zalor-info-drawer");
        let area = egui::Modal::default_area(id).anchor(Align2::RIGHT_TOP, Vec2::ZERO);
        let mut close = false;
        let mut intents = Vec::new();
        let response = egui::Modal::new(id)
            .area(area)
            .backdrop_color(p.scrim)
            .frame(egui::Frame::new().fill(p.surface).shadow(if page {
                egui::Shadow::NONE
            } else {
                style.visuals.window_shadow
            }))
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                crate::modal::name_dialog(ui, t("conv.show_info"));
                let body = ui.max_rect();
                intents = self.show(ui, state, conv);
                let button = if page {
                    IconButton::new(icons::CARET_LEFT, t("conv.back"))
                } else {
                    IconButton::new(icons::X, t("common.close"))
                };
                // Centred on the title bar: back on the left, close on the right.
                let button_side = input_mode::target(ui.ctx(), size::CONTROL);
                let x = if page {
                    body.min.x + space::M
                } else {
                    body.max.x - space::L - button_side
                };
                let at = Pos2::new(x, body.min.y + (HEADER - 1.0 - button_side) / 2.0);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(Rect::from_min_size(at, Vec2::splat(button_side))),
                );
                close = button.show(&mut child).clicked();
            });
        let under = crate::front::viewer_over(ctx, response.response.layer_id);
        (close || !under && response.should_close(), intents)
    }

    /// The Mute button's choices since the last call: the same mutes as the chat list's menu.
    pub(crate) fn take_mutes(&mut self) -> Vec<crate::mute::MuteRequest> {
        std::mem::take(&mut self.mutes)
    }

    /// Whether "Add members" was clicked since the last call.
    pub(crate) fn take_add_members(&mut self) -> bool {
        std::mem::take(&mut self.add_members)
    }

    /// The chat whose "Export chat" was clicked since the last call.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "no export on the web")
    )]
    pub(crate) fn take_export(&mut self) -> Option<ConvId> {
        self.export.take()
    }

    /// Draws the panel. Returns what the user did in the poll, reminder and note sections.
    #[expect(clippy::too_many_lines, reason = "the sections of one panel")]
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<Intent> {
        let p = theme::palette(ui);
        let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        let mut intents = Vec::new();
        let Some(c) = state.conversation(conv) else {
            return intents;
        };
        let group = c.is_group();
        let (header, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::hover());
        let title = if group {
            t("info.group_info")
        } else {
            t("info.conversation_info")
        };
        crate::components::say(ui, ui.scope_id().with("title"), header, || title.to_owned());
        ui.painter().text(
            header.center(),
            Align2::CENTER_CENTER,
            title,
            theme::semibold(text::HEADLINE),
            p.text,
        );
        ui.painter()
            .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));

        let scrolled = ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let muted =
                crate::mute::is_muted(ui.ctx(), conv.as_str(), crate::time_fmt::now().millis());
            let (request, add_members) = top_block(ui, state, conv, c, muted);
            if let Some(request) = request {
                self.mutes.push(request);
            }
            self.add_members |= add_members;
            if state.ttl_row_shown(conv) {
                let (band, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), BAND), Sense::hover());
                ui.painter().rect_filled(band, 0.0, p.page_bg);
                crate::vanish_ui::info_row(ui, state, conv);
            }
            crate::sharing_ui::info_row(ui, state, conv);
            if row(ui, icons::IMAGE, t("look.background_chat")) {
                crate::backdrop_ui::request(ui.ctx(), Some(conv.clone()));
            }
            // Android's own settings of this chat's notifications.
            if crate::mobile_notify::has_conversation_settings()
                && !state.is_hidden(conv)
                && row(ui, icons::BELL, t("info.sound_priority"))
            {
                crate::mobile_notify::open_conversation_settings(
                    &crate::mobile_notify::ConversationSettings {
                        conv,
                        name: &c.name,
                        avatar: &crate::notify_faces::Avatar::chat(c),
                        group,
                    },
                );
            }

            let rev = state.messages(conv).map_or(0, MessageWindow::rev);
            if !matches!(&self.shared, Some((c, r, _)) if c == conv && *r == rev) {
                let shared = collect(
                    state
                        .messages(conv)
                        .into_iter()
                        .flat_map(MessageWindow::iter),
                );
                self.shared = Some((conv.clone(), rev, shared));
            }
            let Some((_, _, shared)) = self.shared.take() else {
                return;
            };
            if let ConversationKind::Group { member_count } = c.kind {
                self.section(ui, t("info.group_member"), |ui| {
                    let text = tf("conv.members", &[("n", &member_count.to_string())]);
                    if row(ui, icons::USERS, &text) {
                        crate::group_admin::request(
                            &ui.ctx().clone(),
                            crate::group_admin::Request::Members(conv.clone()),
                        );
                    }
                });
            }
            intents.extend(self.board_sections(ui, state, conv, group));
            self.section(ui, t("info.photos_videos"), |ui| {
                media_grid(ui, state, &shared.media, state.sharing_blocked(conv));
                if !shared.media.is_empty() {
                    crate::group_admin::storage_link(
                        ui,
                        conv,
                        crate::group_admin::StorageTab::Media,
                    );
                    ui.add_space(space::M);
                }
            });
            self.section(ui, t("info.sec_files"), |ui| {
                list(
                    ui,
                    shared.files.iter().map(|(name, size)| {
                        (
                            icons::FILE,
                            format!("{name} · {}", crate::locale_fmt::size(*size)),
                            None,
                        )
                    }),
                    t("info.no_files"),
                );
                if !shared.files.is_empty() {
                    crate::group_admin::storage_link(
                        ui,
                        conv,
                        crate::group_admin::StorageTab::Files,
                    );
                }
            });
            self.section(ui, t("info.sec_links"), |ui| {
                list(
                    ui,
                    shared
                        .links
                        .iter()
                        .map(|url| (icons::LINK, url.clone(), Some(url.as_str()))),
                    t("info.no_links"),
                );
                if !shared.links.is_empty() {
                    crate::group_admin::storage_link(
                        ui,
                        conv,
                        crate::group_admin::StorageTab::Links,
                    );
                }
            });
            self.section(ui, t("info.places"), |ui| {
                crate::place_ui::rows(ui, conv, &shared.places);
            });
            if group {
                self.section(ui, t("info.privacy"), |ui| {
                    crate::group_admin::rows(ui, state, conv);
                });
            }
            if crate::home_view::options().is_some() {
                self.section(ui, t("home.section"), |ui| {
                    crate::home_view::pin_rows(ui, state, conv);
                });
            }
            crate::chat_heads::float_row(ui, state, conv);
            #[cfg(not(target_arch = "wasm32"))]
            if row(ui, crate::icons::DOWNLOAD_SIMPLE, t("export.title")) {
                self.export = Some(conv.clone());
            }
            ui.add_space(space::XL);
            self.shared = Some((conv.clone(), rev, shared));
        });
        finger_scroll(ui, &scrolled);
        ui.spacing_mut().item_spacing.y = spacing;
        intents
    }

    /// A group's "Group board": the reminder board and "Note, pin, poll" rows, each opening its
    /// cards (`group_tools`) below it. A direct chat has a plain "Reminders" section.
    fn board_sections(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        group: bool,
    ) -> Vec<Intent> {
        let mut intents = Vec::new();
        let now = group_tools::now();
        if !group {
            self.section(ui, t("composer.reminders"), |ui| {
                intents.extend(cards::reminders_section(ui, state, conv, group, now));
            });
            return intents;
        }
        let mut open = std::mem::take(&mut self.boards);
        self.section(ui, t("info.group_board"), |ui| {
            if row(ui, icons::FILE, t("info.open_board")) {
                intents.push(Intent::Open(group_tools::ToolDialog::Board {
                    conv: conv.clone(),
                    view: group_tools::board::BoardView::default(),
                }));
            }
            for (key, icon, label) in [
                ("reminders", icons::ALARM, t("info.reminder_board")),
                ("notes", icons::FILE, t("info.note_pin_poll")),
            ] {
                let expanded = open.contains(key);
                if row(ui, icon, label) && !open.remove(key) {
                    open.insert(key);
                }
                if !expanded {
                    continue;
                }
                if key == "reminders" {
                    intents.extend(cards::reminders_section(ui, state, conv, group, now));
                } else {
                    intents.extend(cards::polls_section(ui, state, conv, now));
                    intents.extend(cards::notes_section(ui, state, conv));
                }
            }
        });
        self.boards = open;
        intents
    }

    /// An 8 px band, then a section header with a caret that collapses `body`.
    fn section(&mut self, ui: &mut Ui, title: &'static str, body: impl FnOnce(&mut Ui)) {
        let p = theme::palette(ui);
        let (band, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAND), Sense::hover());
        ui.painter().rect_filled(band, 0.0, p.page_bg);
        let height = input_mode::target(ui.ctx(), 41.0);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, title));
        focus_ring(ui, &response, rect, radius::SMALL, p.primary);
        let collapsed = self.collapsed.entry(title).or_default();
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *collapsed = !*collapsed;
        }
        ui.painter().text(
            Pos2::new(rect.min.x + space::XL, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            theme::semibold(text::SUBTITLE),
            p.text,
        );
        paint_caret(
            ui.painter(),
            Pos2::new(rect.max.x - 24.0, rect.center().y),
            *collapsed,
            p.text_secondary,
        );
        if !*collapsed {
            body(ui);
        }
    }
}

/// A solid triangle: pointing down for an open section, right for a collapsed one.
fn paint_caret(painter: &egui::Painter, center: Pos2, collapsed: bool, color: Color32) {
    let points = if collapsed {
        [(-2.5, -5.0), (3.0, 0.0), (-2.5, 5.0)]
    } else {
        [(-5.0, -2.5), (5.0, -2.5), (0.0, 3.0)]
    };
    painter.add(egui::Shape::convex_polygon(
        points.iter().map(|&(x, y)| center + vec2(x, y)).collect(),
        color,
        egui::Stroke::NONE,
    ));
}

/// A row of a section: an icon and a label. Returns whether it was clicked.
fn row(ui: &mut Ui, icon: &str, label: &str) -> bool {
    ListRow::new(Id::unique(("info-row", label)), label)
        .icon(icon)
        .show(ui)
        .clicked()
}

/// Where things sit in the top block, from its top (just under the title bar's divider).
const AVATAR_TOP: f32 = 23.0;
const NAME_Y: f32 = 105.0;
/// The name of the cloud chat, which has no pencil and sits a little lower.
const CLOUD_NAME_Y: f32 = 107.0;
const CIRCLES_TOP: f32 = 133.0;
const CIRCLE: f32 = 32.0;
const LABELS_TOP: f32 = 174.0;
const LABEL_WIDTH: f32 = 72.0;
const CELL: f32 = 78.0;
const BLOCK_BOTTOM: f32 = 13.0;
const RENAME_BUTTON: f32 = 24.0;

/// A text of `width` at most, centred on each line.
fn centered(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            line_height: Some(18.0),
            ..egui::TextFormat::default()
        },
    );
    job.wrap.max_width = width;
    job.halign = egui::Align::Center;
    ui.painter().layout_job(job)
}

/// The avatar, the name (with the rename pencil of a group) and the quick actions; a cloud chat
/// has a description instead of the actions. Returns Mute's choice.
#[expect(
    clippy::too_many_lines,
    reason = "one painted block: picture, name, actions"
)]
fn top_block(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    c: &zalor_model::Conversation,
    muted: bool,
) -> (Option<crate::mute::MuteRequest>, bool) {
    let p = theme::palette(ui);
    let cloud = c.special == zalor_model::SpecialChat::MyCloud;
    let group = c.is_group();
    let width = ui.available_width();
    let actions = if cloud {
        Vec::new()
    } else {
        quick_action_list(group, c.is_pinned(), muted)
    };
    let labels: Vec<_> = actions
        .iter()
        .map(|(_, label)| {
            centered(
                ui,
                label,
                theme::regular(text::CAPTION),
                p.text,
                LABEL_WIDTH,
            )
        })
        .collect();
    let description = cloud.then(|| {
        centered(
            ui,
            cloud_description(),
            theme::regular(text::SMALL),
            p.text_secondary,
            width - 64.0,
        )
    });
    let height = if let Some(d) = &description {
        CLOUD_NAME_Y + 30.0 + d.size().y + 20.0
    } else {
        LABELS_TOP + labels.iter().map(|l| l.size().y).fold(0.0, f32::max) + BLOCK_BOTTOM
    };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    let mid = rect.center().x;
    crate::special_chat::avatar(
        ui,
        state,
        c,
        Pos2::new(mid, rect.min.y + AVATAR_TOP + 28.0),
        avatar::size::XL,
    );
    // The name, with the pencil beside it.
    let pencil = group;
    let room = width - 32.0 - if pencil { RENAME_BUTTON + 12.0 } else { 0.0 };
    let mut job = crate::emoji_art::single_line(&c.name, theme::semibold(text::TITLE), p.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.min(250.0));
    let name = painter.layout_job(job);
    let total = name.size().x + if pencil { RENAME_BUTTON + 12.0 } else { 0.0 };
    let left = mid - total / 2.0;
    let cy = rect.min.y + if cloud { CLOUD_NAME_Y } else { NAME_Y };
    crate::emoji_art::paint_galley(
        painter,
        Pos2::new(left, cy - name.size().y / 2.0),
        &name,
        p.text,
    );
    if pencil {
        let button = Rect::from_center_size(
            Pos2::new(left + name.size().x + 12.0 + RENAME_BUTTON / 2.0, cy),
            Vec2::splat(RENAME_BUTTON),
        );
        // The drawn circle is small; what takes the finger is not.
        let side = input_mode::target(ui.ctx(), RENAME_BUTTON);
        let hit = Rect::from_center_size(button.center(), Vec2::splat(side));
        let response = ui
            .interact(hit, ui.scope_id().with("rename"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(t("gadmin.group_name"));
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, t("gadmin.group_name")));
        focus_ring(ui, &response, hit, radius::CONTROL, p.primary);
        let painter = ui.painter();
        painter.circle_filled(
            button.center(),
            RENAME_BUTTON / 2.0,
            if response.hovered() {
                p.row_hover
            } else {
                p.input_bg
            },
        );
        painter.text(
            button.center(),
            Align2::CENTER_CENTER,
            icons::PENCIL_SIMPLE,
            FontId::proportional(size::ICON_SMALL),
            p.text,
        );
        if response.clicked() {
            crate::group_admin::request(
                &ui.ctx().clone(),
                crate::group_admin::Request::Settings(conv.clone()),
            );
        }
    }
    if let Some(d) = description {
        ui.painter().galley(
            Pos2::new(mid - d.rect.center().x, rect.min.y + CLOUD_NAME_Y + 30.0),
            d,
            Color32::PLACEHOLDER,
        );
        return (None, false);
    }
    quick_actions(ui, conv, rect, actions, &labels, muted)
}

/// What the cloud chat's info panel says about it.
fn cloud_description() -> &'static str {
    t("info.cloud_description")
}

/// The icon of a quick action.
#[derive(Clone, Copy)]
enum QuickIcon {
    Glyph(&'static str),
    UsersPlus,
}

fn quick_action_list(group: bool, pinned: bool, muted: bool) -> Vec<(QuickIcon, &'static str)> {
    let mut actions = vec![
        (
            QuickIcon::Glyph(if muted {
                icons::BELL_SLASH
            } else {
                icons::BELL
            }),
            if muted {
                t("mute.turn_on")
            } else {
                t("info.mute")
            },
        ),
        (
            QuickIcon::Glyph(icons::PUSH_PIN),
            if pinned {
                t("info.unpin")
            } else {
                t("info.pin")
            },
        ),
    ];
    if group {
        actions.push((QuickIcon::UsersPlus, t("info.add_members")));
    }
    actions.push((
        QuickIcon::Glyph(icons::GEAR_SIX),
        if group {
            t("info.manage_group")
        } else {
            t("info.settings")
        },
    ));
    actions
}

/// Mute, pin, add members (groups) and settings, in a row of grey circles with their labels
/// (dark, 12 px, wrapped) under them. Mute opens the chat list menu's choices (or turns
/// notifications back on) and returns the choice; Add members and the group settings open
/// their dialogs; pin has no command yet. The flag is whether Add members was clicked.
#[expect(clippy::cast_precision_loss, reason = "at most four buttons")]
fn quick_actions(
    ui: &mut Ui,
    conv: &ConvId,
    block: Rect,
    actions: Vec<(QuickIcon, &'static str)>,
    labels: &[std::sync::Arc<egui::Galley>],
    muted: bool,
) -> (Option<crate::mute::MuteRequest>, bool) {
    let p = theme::palette(ui);
    let mut request = None;
    let mut add_members = false;
    let is_group = actions
        .iter()
        .any(|(icon, _)| matches!(icon, QuickIcon::UsersPlus));
    let count = actions.len();
    let cell = CELL.min(block.width() / count.max(1) as f32);
    let start = block.center().x - cell * count as f32 / 2.0;
    for (i, ((icon, label), galley)) in actions.into_iter().zip(labels).enumerate() {
        let x = start + cell * (i as f32 + 0.5);
        let circle = Pos2::new(x, block.min.y + CIRCLES_TOP + CIRCLE / 2.0);
        ui.painter().circle_filled(circle, CIRCLE / 2.0, p.input_bg);
        match icon {
            QuickIcon::Glyph(g) => {
                crate::widgets::thin_glyph(ui.painter(), circle, g, 18.0, p.text);
            }
            QuickIcon::UsersPlus => {
                crate::widgets::paint_users_plus(ui.painter(), circle, 17.0, p.text);
            }
        }
        ui.painter().galley(
            Pos2::new(x - galley.rect.center().x, block.min.y + LABELS_TOP),
            galley.clone(),
            Color32::PLACEHOLDER,
        );
        let hit = Rect::from_min_max(
            Pos2::new(x - cell / 2.0, block.min.y + CIRCLES_TOP),
            Pos2::new(x + cell / 2.0, block.min.y + LABELS_TOP + galley.size().y),
        );
        if i == 0 {
            // Mute: the same choices as the chat list's row menu.
            let button = ui
                .interact(hit, ui.scope_id().with(("quick", "mute")), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            button.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
            focus_ring(ui, &button, hit, radius::CONTROL, p.primary);
            if muted {
                if button.clicked() {
                    request = Some(crate::mute::MuteRequest {
                        conv: conv.as_str().to_owned(),
                        choice: None,
                        exceptions: None,
                    });
                }
            } else {
                egui::Popup::menu(&button).show(|ui| {
                    touch_rows(ui);
                    if let Some(choice) = crate::chat_list_menu::mute_choices(ui) {
                        request = Some(crate::mute::MuteRequest {
                            conv: conv.as_str().to_owned(),
                            choice: Some(choice),
                            exceptions: None,
                        });
                        ui.close();
                    }
                });
            }
            continue;
        }
        let response = ui.interact(hit, ui.scope_id().with(("quick", label)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
        focus_ring(ui, &response, hit, radius::CONTROL, p.primary);
        match icon {
            QuickIcon::UsersPlus => {
                add_members |= response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked();
            }
            QuickIcon::Glyph(_) if is_group && i + 1 == count => {
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    crate::group_admin::request(
                        &ui.ctx().clone(),
                        crate::group_admin::Request::Settings(conv.clone()),
                    );
                }
            }
            QuickIcon::Glyph(_) => {
                response.on_hover_text(tf("info.coming_soon", &[("label", label)]));
            }
        }
    }
    (request, add_members)
}

#[expect(clippy::cast_precision_loss, reason = "at most eight tiles")]
fn media_grid(
    ui: &mut Ui,
    state: &State,
    media: &[(String, Option<String>, bool)],
    // Block sharing: the tiles only show (opening one in the browser would let it be saved).
    blocked: bool,
) {
    let p = theme::palette(ui);
    if media.is_empty() {
        EmptyState::new(t("info.no_photos")).compact().show(ui);
        return;
    }
    let gap = 8.0;
    let inner = ui.available_width() - 32.0;
    let side = ((inner - 3.0 * gap) / 4.0).floor();
    let shown = &media[..media.len().min(SHOWN)];
    let rows = shown.len().div_ceil(4);
    ui.add_space(2.0 - 0.0);
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), rows as f32 * (side + gap) - gap),
        Sense::hover(),
    );
    for (i, (name, url, video)) in shown.iter().enumerate() {
        let (row, col) = (i / 4, i % 4);
        let tile = Rect::from_min_size(
            Pos2::new(
                rect.min.x + 16.0 + col as f32 * (side + gap),
                rect.min.y + row as f32 * (side + gap),
            ),
            Vec2::splat(side),
        );
        let url = url.as_deref();
        let texture = url.and_then(|u| media::texture(ui, state, u));
        if let Some(texture) = texture {
            egui::Image::new(&texture)
                .uv(avatar::square_uv(texture.size_vec2()))
                .corner_radius(radius::SMALL)
                .paint_at(ui, tile);
        } else {
            ui.painter()
                .rect_filled(tile, CornerRadius::same(radius::SMALL), p.input_bg);
            if !*video {
                ui.painter().text(
                    tile.center(),
                    Align2::CENTER_CENTER,
                    icons::IMAGE,
                    FontId::proportional(size::ICON),
                    p.text_secondary,
                );
            }
        }
        ui.painter().rect_stroke(
            tile,
            CornerRadius::same(radius::SMALL),
            egui::Stroke::new(1.0, p.divider),
            egui::StrokeKind::Inside,
        );
        if *video {
            // A dark disc with a white triangle over the picture's centre.
            let c = tile.center();
            ui.painter()
                .circle_filled(c, 17.0, crate::tokens::overlay::SHADE_STRONG);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-4.5, -7.5),
                    c + vec2(-4.5, 7.5),
                    c + vec2(8.0, 0.0),
                ],
                crate::tokens::overlay::FG,
                egui::Stroke::NONE,
            ));
        }
        let response = ui
            .interact(tile, ui.scope_id().with(("media", i)), Sense::click())
            .on_hover_text(name.as_str());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name.as_str()));
        focus_ring(ui, &response, tile, radius::SMALL, p.primary);
        if let Some(url) = url
            && !blocked
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }
    ui.add_space(space::M);
}

fn list<'a>(
    ui: &mut Ui,
    items: impl Iterator<Item = (&'static str, String, Option<&'a str>)>,
    empty_text: &str,
) {
    let p = theme::palette(ui);
    let items: Vec<_> = items.collect();
    if items.is_empty() {
        EmptyState::new(empty_text).compact().show(ui);
        return;
    }
    let height = input_mode::target(ui.ctx(), 36.0);
    for (icon, text, url) in items.iter().take(SHOWN) {
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), height),
            if url.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if url.is_some() {
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, text.as_str()));
            focus_ring(ui, &response, rect, radius::SMALL, p.primary);
        }
        if response.hovered() && url.is_some() {
            ui.painter().rect_filled(rect, 0.0, p.row_hover);
        }
        ui.painter().text(
            Pos2::new(rect.min.x + 26.0, rect.center().y),
            Align2::CENTER_CENTER,
            *icon,
            FontId::proportional(size::ICON),
            p.text_secondary,
        );
        let color = if url.is_some() { p.primary } else { p.text };
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.clone(),
            theme::regular(text::BODY),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 60.0);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(
            Pos2::new(rect.min.x + 44.0, rect.center().y - galley.size().y / 2.0),
            galley,
            Color32::PLACEHOLDER,
        );
        if let Some(url) = url
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(*url)
                .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(*url));
        }
    }
    more(ui, items.len());
}

fn more(ui: &mut Ui, total: usize) {
    if total > SHOWN {
        ui.add_space(space::S);
        ui.vertical_centered(|ui| {
            crate::components::note::muted(
                ui,
                tf("common.and_more", &[("n", &(total - SHOWN).to_string())]),
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Attachment, DeliveryStatus, Timestamp, UserId};

    fn message(uid: u64, body: MessageBody) -> Message {
        Message {
            uid,
            local_id: None,
            server_id: None,
            sender: UserId::new("lan"),
            outgoing: false,
            ts: Timestamp(i64::try_from(uid).unwrap()),
            body,
            status: DeliveryStatus::Sent,
            reactions: zalor_model::Reactions::default(),
            rev: 0,
        }
    }

    #[test]
    fn shared_items_newest_first_without_duplicate_links() {
        let attachment = |kind, name: &str| {
            MessageBody::Attachment(Attachment {
                kind,
                name: name.into(),
                size: 2048,
                url: Some(format!("https://cdn.test/{name}")),
                ..Attachment::default()
            })
        };
        let messages = [
            message(
                1,
                attachment(
                    AttachmentKind::Image {
                        width: 1,
                        height: 1,
                    },
                    "a.jpg",
                ),
            ),
            message(2, MessageBody::Text("https://x.test and www.y.test".into())),
            message(3, attachment(AttachmentKind::File, "b.pdf")),
            message(
                4,
                attachment(
                    AttachmentKind::Video {
                        width: 0,
                        height: 0,
                    },
                    "c.mp4",
                ),
            ),
            message(5, MessageBody::Text("again https://x.test".into())),
        ];
        let shared = collect(messages.iter());
        let media: Vec<(&str, bool)> = shared.media.iter().map(|m| (m.0.as_str(), m.2)).collect();
        assert_eq!(media, [("c.mp4", true), ("a.jpg", false)]);
        assert_eq!(shared.files, [("b.pdf".to_owned(), 2048)]);
        assert_eq!(shared.links, ["https://x.test", "https://www.y.test"]);
    }
}
