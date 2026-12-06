//! The conversation info panel on the right (docs/ui-reference.md §2 S3/S4, §5 step 9): title,
//! avatar and name, quick actions, then collapsible sections for members, reminders, polls and
//! notes (`group_tools`), photos and videos, files and links found in the loaded messages.

use crate::i18n::{t, tf};
use std::collections::{HashMap, HashSet};

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, ScrollArea, Sense, Ui, Vec2, vec2};
use zalor_model::{
    AttachmentKind, ConvId, ConversationKind, Message, MessageBody, MessageWindow, State,
};

use crate::group_tools::{self, Intent, cards};
use crate::message_log::{find_links, human_size, link_url};
use crate::{avatar, icons, media, theme};

pub const WIDTH: f32 = 320.0;
const HEADER: f32 = 68.0;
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
}

/// Pictures (name, url, video), files and links of the loaded messages, newest first.
#[derive(Default)]
struct Shared {
    media: Vec<(String, Option<String>, bool)>,
    files: Vec<(String, u64)>,
    links: Vec<String>,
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
    /// The panel as a drawer over the window's right edge, above a scrim (medium and narrow
    /// layouts). Returns whether the user closed it (its close button, a click on the scrim or
    /// Escape) and what the user did in the poll, reminder and note sections.
    pub fn drawer(
        &mut self,
        ctx: &egui::Context,
        state: &State,
        conv: &ConvId,
    ) -> (bool, Vec<Intent>) {
        let screen = ctx.content_rect();
        let size = vec2(WIDTH.min(screen.width()), screen.height());
        let style = ctx.style_of(ctx.theme());
        let p = theme::palette_of(style.visuals.dark_mode);
        let id = egui::Id::unique("zalor-info-drawer");
        let area = egui::Modal::default_area(id).anchor(Align2::RIGHT_TOP, Vec2::ZERO);
        let mut close = false;
        let mut intents = Vec::new();
        let response = egui::Modal::new(id)
            .area(area)
            .backdrop_color(p.scrim)
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .shadow(style.visuals.window_shadow),
            )
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                let top = ui.max_rect().right_top();
                intents = self.show(ui, state, conv);
                let button = Rect::from_min_size(top + vec2(-44.0, 18.0), Vec2::splat(32.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
                close = crate::widgets::icon_button(
                    &mut child,
                    icons::X,
                    32.0,
                    t("common.close"),
                    true,
                    false,
                )
                .clicked();
            });
        (close || response.should_close(), intents)
    }

    /// The Mute button's choices since the last call: the same mutes as the chat list's menu.
    pub(crate) fn take_mutes(&mut self) -> Vec<crate::mute::MuteRequest> {
        std::mem::take(&mut self.mutes)
    }

    /// Draws the panel. Returns what the user did in the poll, reminder and note sections.
    #[expect(clippy::too_many_lines, reason = "the panel top to bottom")]
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<Intent> {
        let p = theme::palette(ui);
        let mut intents = Vec::new();
        let Some(c) = state.conversation(conv) else {
            return intents;
        };
        let group = c.is_group();
        let (header, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::hover());
        ui.painter().text(
            header.center(),
            Align2::CENTER_CENTER,
            if group {
                t("info.group_info")
            } else {
                t("info.conversation_info")
            },
            theme::semibold(17.0),
            p.text,
        );
        ui.painter()
            .hline(header.x_range(), header.max.y - 0.5, (1.0, p.divider));

        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                crate::special_chat::avatar(ui, state, c, rect.center(), avatar::size::XL);
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(&c.name)
                        .font(theme::semibold(16.0))
                        .color(p.text),
                );
            });
            ui.add_space(16.0);
            let muted =
                crate::mute::is_muted(ui.ctx(), conv.as_str(), crate::time_fmt::now().millis());
            if let Some(request) = quick_actions(ui, conv, group, c.is_pinned(), muted) {
                self.mutes.push(request);
            }
            ui.add_space(12.0);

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
                self.section(ui, t("info.members"), |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "{} {}",
                                icons::USERS,
                                tf("conv.members", &[("n", &member_count.to_string())])
                            ))
                            .color(p.text),
                        );
                    });
                });
            }
            if group {
                self.section(ui, t("gadmin.section"), |ui| {
                    crate::group_admin::rows(ui, state, conv);
                });
            }
            intents.extend(self.tool_sections(ui, state, conv, group));
            self.section(ui, t("info.photos_videos"), |ui| {
                media_grid(ui, state, &shared.media);
                crate::group_admin::storage_link(ui, conv, crate::group_admin::StorageTab::Media);
            });
            self.section(ui, t("info.files"), |ui| {
                list(
                    ui,
                    shared.files.iter().map(|(name, size)| {
                        (icons::FILE, format!("{name} · {}", human_size(*size)), None)
                    }),
                    t("info.no_files"),
                );
                crate::group_admin::storage_link(ui, conv, crate::group_admin::StorageTab::Files);
            });
            self.section(ui, t("info.links"), |ui| {
                list(
                    ui,
                    shared
                        .links
                        .iter()
                        .map(|url| (icons::LINK, url.clone(), Some(url.as_str()))),
                    t("info.no_links"),
                );
                crate::group_admin::storage_link(ui, conv, crate::group_admin::StorageTab::Links);
            });
            ui.add_space(16.0);
            self.shared = Some((conv.clone(), rev, shared));
        });
        intents
    }

    /// The reminder section, and for groups the poll and note sections (`group_tools`).
    fn tool_sections(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        group: bool,
    ) -> Vec<Intent> {
        let mut intents = Vec::new();
        let now = group_tools::now();
        self.section(ui, t("composer.reminders"), |ui| {
            intents.extend(cards::reminders_section(ui, state, conv, group, now));
        });
        if group {
            self.section(ui, t("composer.polls"), |ui| {
                intents.extend(cards::polls_section(ui, state, conv, now));
            });
            self.section(ui, t("composer.notes"), |ui| {
                intents.extend(cards::notes_section(ui, state, conv));
            });
        }
        intents
    }

    /// An 8 px band, then a section header with a caret that collapses `body`.
    fn section(&mut self, ui: &mut Ui, title: &'static str, body: impl FnOnce(&mut Ui)) {
        let p = theme::palette(ui);
        let (band, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAND), Sense::hover());
        ui.painter().rect_filled(band, 0.0, p.page_bg);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        let collapsed = self.collapsed.entry(title).or_default();
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *collapsed = !*collapsed;
        }
        ui.painter().text(
            Pos2::new(rect.min.x + 16.0, rect.center().y),
            Align2::LEFT_CENTER,
            title,
            theme::semibold(15.0),
            p.text,
        );
        ui.painter().text(
            Pos2::new(rect.max.x - 20.0, rect.center().y),
            Align2::CENTER_CENTER,
            if *collapsed {
                icons::CARET_RIGHT
            } else {
                icons::CARET_DOWN
            },
            FontId::proportional(14.0),
            p.text_secondary,
        );
        if !*collapsed {
            body(ui);
            ui.add_space(12.0);
        }
    }
}

/// Mute, pin, add members (groups) and settings. Mute opens the chat list menu's choices (or
/// turns notifications back on) and returns the choice; the others have no command yet.
#[expect(clippy::cast_precision_loss, reason = "at most four buttons")]
fn quick_actions(
    ui: &mut Ui,
    conv: &ConvId,
    group: bool,
    pinned: bool,
    muted: bool,
) -> Option<crate::mute::MuteRequest> {
    let p = theme::palette(ui);
    let mut request = None;
    let mut actions = vec![
        (
            if muted {
                icons::BELL
            } else {
                icons::BELL_SLASH
            },
            if muted {
                t("mute.turn_on")
            } else {
                t("info.mute")
            },
        ),
        (
            icons::PUSH_PIN,
            if pinned {
                t("info.unpin")
            } else {
                t("info.pin")
            },
        ),
    ];
    if group {
        actions.push((icons::USER_PLUS, t("info.add_members")));
    }
    actions.push((icons::GEAR_SIX, t("info.settings")));
    let width = ui.available_width();
    let cell = 72.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
    let start = rect.center().x - cell * actions.len() as f32 / 2.0;
    for (i, (icon, label)) in actions.into_iter().enumerate() {
        let x = start + cell * (i as f32 + 0.5);
        let circle = Pos2::new(x, rect.min.y + 16.0);
        ui.painter().circle_filled(circle, 16.0, p.input_bg);
        ui.painter().text(
            circle,
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(16.0),
            p.text_secondary,
        );
        ui.painter().text(
            Pos2::new(x, rect.min.y + 44.0),
            Align2::CENTER_CENTER,
            label,
            theme::regular(12.0),
            p.text_secondary,
        );
        let hit = Rect::from_center_size(Pos2::new(x, rect.center().y), vec2(cell, 64.0));
        if i > 0 {
            ui.interact(hit, ui.scope_id().with(("quick", label)), Sense::hover())
                .on_hover_text(tf("info.coming_soon", &[("label", label)]));
            continue;
        }
        // Mute: the same choices as the chat list's row menu.
        let button = ui
            .interact(hit, ui.scope_id().with(("quick", "mute")), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if muted {
            if button.clicked() {
                request = Some(crate::mute::MuteRequest {
                    conv: conv.as_str().to_owned(),
                    choice: None,
                });
            }
        } else {
            egui::Popup::menu(&button).show(|ui| {
                if let Some(choice) = crate::chat_list_menu::mute_choices(ui) {
                    request = Some(crate::mute::MuteRequest {
                        conv: conv.as_str().to_owned(),
                        choice: Some(choice),
                    });
                    ui.close();
                }
            });
        }
    }
    request
}

#[expect(clippy::cast_precision_loss, reason = "at most eight tiles")]
fn media_grid(ui: &mut Ui, state: &State, media: &[(String, Option<String>, bool)]) {
    let p = theme::palette(ui);
    if media.is_empty() {
        empty(ui, t("info.no_photos"));
        return;
    }
    let gap = 4.0;
    let inner = ui.available_width() - 32.0;
    let side = ((inner - 3.0 * gap) / 4.0).floor();
    let shown = &media[..media.len().min(SHOWN)];
    let rows = shown.len().div_ceil(4);
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), rows as f32 * (side + gap)),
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
        if let Some(texture) = texture.filter(|_| !video) {
            egui::Image::new(&texture)
                .uv(avatar::square_uv(texture.size_vec2()))
                .corner_radius(6.0)
                .paint_at(ui, tile);
        } else {
            ui.painter()
                .rect_filled(tile, CornerRadius::same(6), p.input_bg);
            ui.painter().text(
                tile.center(),
                Align2::CENTER_CENTER,
                if *video { icons::PLAY } else { icons::IMAGE },
                FontId::proportional(20.0),
                p.text_secondary,
            );
        }
        let response = ui
            .interact(tile, ui.scope_id().with(("media", i)), Sense::click())
            .on_hover_text(name.as_str());
        if let Some(url) = url
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    }
    more(ui, media.len());
}

fn list<'a>(
    ui: &mut Ui,
    items: impl Iterator<Item = (&'static str, String, Option<&'a str>)>,
    empty_text: &str,
) {
    let p = theme::palette(ui);
    let items: Vec<_> = items.collect();
    if items.is_empty() {
        empty(ui, empty_text);
        return;
    }
    for (icon, text, url) in items.iter().take(SHOWN) {
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), 36.0),
            if url.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if response.hovered() && url.is_some() {
            ui.painter().rect_filled(rect, 0.0, p.row_hover);
        }
        ui.painter().text(
            Pos2::new(rect.min.x + 26.0, rect.center().y),
            Align2::CENTER_CENTER,
            *icon,
            FontId::proportional(18.0),
            p.text_secondary,
        );
        let color = if url.is_some() { p.primary } else { p.text };
        let mut job =
            egui::text::LayoutJob::simple_singleline(text.clone(), theme::regular(14.0), color);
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
        ui.add_space(6.0);
        ui.vertical_centered(|ui| {
            ui.weak(tf(
                "common.and_more",
                &[("n", &(total - SHOWN).to_string())],
            ))
        });
    }
}

fn empty(ui: &mut Ui, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(4.0);
        ui.weak(text);
    });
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
