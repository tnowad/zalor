//! The chat list: search, avatar, name, last message, time and unread badge
//! (docs/ui-reference.md §3).

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Galley, Pos2, Rect, ScrollArea, Sense,
    TextFormat, Ui, vec2,
};
use zalor_model::text::matches_search;
use zalor_model::{ConvId, Conversation, State, Timestamp};

use crate::theme::{self, Palette};
use crate::{avatar, icons, time_fmt};

const ROW_HEIGHT: f32 = 72.0;
const AVATAR: f32 = 48.0;
/// Horizontal inset of the selection / hover fill.
const INSET: f32 = 4.0;
const SEARCH_HEIGHT: f32 = 32.0;

#[derive(Default)]
pub struct ChatList {
    search: String,
}

impl ChatList {
    /// Shows the list. Returns the conversation the user clicked.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        search_field(ui, "zalor-chat-search", &mut self.search);
        ui.add_space(8.0);

        let rows: Vec<&Conversation> = state
            .conversations()
            .filter(|c| self.search.is_empty() || matches_search(&c.name, &self.search))
            .collect();
        if rows.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.weak(if self.search.is_empty() {
                    "No conversations yet"
                } else {
                    "No matches"
                });
            });
            return None;
        }

        let now = time_fmt::now();
        let mut clicked = None;
        ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            ROW_HEIGHT,
            rows.len(),
            |ui, range| {
                for conv in &rows[range] {
                    let selected = state.active() == Some(&conv.id);
                    if row(ui, state, conv, selected, now) {
                        clicked = Some(conv.id.clone());
                    }
                }
            },
        );
        clicked
    }
}

/// A filled, frameless search field with a magnifier and a clear button.
pub(crate) fn search_field(ui: &mut Ui, id: &str, search: &mut String) {
    let p = theme::palette(ui);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), SEARCH_HEIGHT), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), p.input_bg);
    ui.painter().text(
        Pos2::new(rect.min.x + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        icons::MAGNIFYING_GLASS,
        FontId::proportional(16.0),
        p.text_secondary,
    );
    let clear = !search.is_empty();
    let right_room = if clear { 28.0 } else { 8.0 };
    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.min.x + 32.0, rect.min.y),
        Pos2::new(rect.max.x - right_room, rect.max.y),
    );
    ui.put(
        edit_rect,
        egui::TextEdit::singleline(search)
            .id_salt(id)
            .hint_text("Search")
            .frame(Frame::NONE)
            .margin(egui::Margin::ZERO)
            .min_size(edit_rect.size())
            .align(Align2::LEFT_CENTER)
            .font(theme::regular(14.0))
            .desired_width(edit_rect.width()),
    );
    if clear {
        let x_rect = Rect::from_center_size(
            Pos2::new(rect.max.x - 16.0, rect.center().y),
            vec2(20.0, 20.0),
        );
        let response = ui
            .interact(x_rect, ui.scope_id().with((id, "clear")), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Clear");
        ui.painter().text(
            x_rect.center(),
            Align2::CENTER_CENTER,
            icons::X,
            FontId::proportional(14.0),
            if response.hovered() {
                p.text
            } else {
                p.text_secondary
            },
        );
        if response.clicked() {
            search.clear();
        }
    }
}

/// One line of text cut with an ellipsis to `max_width`.
fn elided(ui: &Ui, job: LayoutJob, max_width: f32) -> Arc<Galley> {
    let mut job = job;
    job.wrap = TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

fn format(font: FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font,
        color,
        valign: egui::Align::Center,
        ..Default::default()
    }
}

/// The unread badge text: the count, capped at "99+".
pub(crate) fn badge_label(unread: u32) -> String {
    if unread > 99 {
        "99+".to_owned()
    } else {
        unread.to_string()
    }
}

/// Splits a chat-list preview into a type icon and its text: the `[Image]`, `[Video]`,
/// `[File] name` and `[Sticker]` markers of `MessageBody::preview_text` become icons, and call
/// lines get a phone.
pub(crate) fn preview_parts(text: &str) -> (Option<&'static str>, String) {
    if text == "[Image]" {
        (Some(icons::IMAGE), "Photo".to_owned())
    } else if text == "[Video]" {
        (Some(icons::VIDEO), "Video".to_owned())
    } else if text == "[Sticker]" {
        (Some(icons::STICKER), "Sticker".to_owned())
    } else if text == "[GIF]" {
        (Some(icons::IMAGE), "GIF".to_owned())
    } else if text == "[Voice]" {
        (Some(icons::MICROPHONE), "Voice message".to_owned())
    } else if let Some(name) = text.strip_prefix("[File] ") {
        (Some(icons::FILE), name.to_owned())
    } else if let Some(rest) = text.strip_prefix("[Link]") {
        (Some(icons::LINK), rest.trim_start().to_owned())
    } else if let Some(rest) = text.strip_prefix("[Location]") {
        (Some(icons::MAP_PIN), or_label(rest, "Location"))
    } else if let Some(rest) = text.strip_prefix("[Contact]") {
        (Some(icons::USER), or_label(rest, "Contact"))
    } else if let Some(rest) = text.strip_prefix("[Poll]") {
        (Some(icons::CHART_BAR), or_label(rest, "Poll"))
    } else if let Some(rest) = text.strip_prefix("[To-do]") {
        (Some(icons::LIST_CHECKS), or_label(rest, "To-do"))
    } else if is_call_line(text) {
        (Some(icons::PHONE), text.to_owned())
    } else {
        (None, text.to_owned())
    }
}

/// The detail after a `[Tag]` marker, or `label` without one.
fn or_label(rest: &str, label: &str) -> String {
    let rest = rest.trim_start();
    if rest.is_empty() { label } else { rest }.to_owned()
}

/// Whether `text` looks like `CallRecord::describe` output.
fn is_call_line(text: &str) -> bool {
    let first_line = text.lines().next().unwrap_or_default();
    ["Outgoing ", "Incoming ", "Missed ", "Declined "]
        .iter()
        .any(|p| first_line.starts_with(p))
        && (first_line.contains(" call") || first_line.ends_with("call"))
        && first_line.len() < 80
}

fn row(ui: &mut Ui, state: &State, conv: &Conversation, selected: bool, now: Timestamp) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let p = theme::palette(ui);
    let painter = ui.painter();
    let fill_rect = rect.shrink2(vec2(INSET, 0.0));
    if selected {
        painter.rect_filled(fill_rect, CornerRadius::same(6), p.row_selected);
    } else if response.hovered() {
        painter.rect_filled(fill_rect, CornerRadius::same(6), p.row_hover);
    }

    let center = Pos2::new(fill_rect.min.x + 8.0 + AVATAR / 2.0, rect.center().y);
    avatar::show(
        ui,
        state,
        center,
        AVATAR,
        (&conv.name, conv.id.as_str()),
        conv.avatar_url.as_deref(),
    );

    let unread = conv.unread > 0;
    let text_left = center.x + AVATAR / 2.0 + 12.0;
    let right = fill_rect.max.x - 10.0;
    let line1 = rect.min.y + 24.0;
    let line2 = rect.min.y + 49.0;

    // Line 1, right: [pin] time.
    let x = paint_time_and_pin(painter, p, conv, unread, now, right, line1);

    // Line 1, left: [group icon] name.
    let mut job = LayoutJob::default();
    if conv.is_group() {
        job.append(
            icons::USERS,
            0.0,
            format(FontId::proportional(15.0), p.text_secondary),
        );
        job.append(" ", 0.0, format(theme::regular(15.0), p.text));
    }
    let name_font = if unread {
        theme::semibold(16.0)
    } else {
        theme::regular(16.0)
    };
    job.append(&conv.name, 0.0, format(name_font, p.text));
    let name = elided(ui, job, (x - 8.0 - text_left).max(20.0));
    painter.galley(
        Pos2::new(text_left, line1 - name.size().y / 2.0),
        name,
        Color32::PLACEHOLDER,
    );

    // Line 2, right: unread badge.
    let mut preview_right = right;
    if unread {
        let badge_rect = paint_badge(painter, p, conv.unread, Pos2::new(right, line2), false);
        preview_right = badge_rect.min.x - 8.0;
    }

    // Line 2, left: [type icon] sender: preview.
    if let Some(preview) = &conv.last_message {
        let prefix = if state.account().is_some_and(|a| a.user_id == preview.sender) {
            "You: ".to_owned()
        } else if conv.is_group() {
            format!("{}: ", state.display_name(&preview.sender))
        } else {
            String::new()
        };
        let color = if unread { p.text } else { p.text_secondary };
        let (icon, text) = preview_parts(&preview.text);
        let mut job = LayoutJob::default();
        job.append(&prefix, 0.0, format(theme::regular(14.0), color));
        if let Some(icon) = icon {
            job.append(icon, 0.0, format(FontId::proportional(14.0), color));
            job.append(" ", 0.0, format(theme::regular(14.0), color));
        }
        job.append(&text, 0.0, format(theme::regular(14.0), color));
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        painter.galley(
            Pos2::new(text_left, line2 - galley.size().y / 2.0),
            galley,
            Color32::PLACEHOLDER,
        );
    }
    response.clicked()
}

/// Paints the time (and a pin for pinned conversations) right-aligned at `right` on the line
/// centred at `line1`. Returns the left edge of what it painted.
fn paint_time_and_pin(
    painter: &egui::Painter,
    p: &Palette,
    conv: &Conversation,
    unread: bool,
    now: Timestamp,
    right: f32,
    line1: f32,
) -> f32 {
    let time = conv
        .last_message
        .as_ref()
        .map(|m| time_fmt::list_time_relative(m.ts, now))
        .unwrap_or_default();
    let time_font = if unread {
        theme::semibold(12.0)
    } else {
        theme::regular(12.0)
    };
    let time_color = if unread { p.text } else { p.text_secondary };
    let time_galley = painter.layout_no_wrap(time, time_font, time_color);
    let mut x = right - time_galley.size().x;
    painter.galley(
        Pos2::new(x, line1 - time_galley.size().y / 2.0),
        time_galley,
        Color32::PLACEHOLDER,
    );
    if conv.pinned {
        let pin = painter.layout_no_wrap(
            icons::PUSH_PIN.to_owned(),
            FontId::proportional(13.0),
            p.text_secondary,
        );
        x -= pin.size().x + 6.0;
        painter.galley(
            Pos2::new(x, line1 - pin.size().y / 2.0),
            pin,
            Color32::PLACEHOLDER,
        );
    }
    x
}

/// Paints an unread badge whose right edge is at `right_center.x`, vertically centred on it.
/// `muted` draws the grey variant (for when the model knows muted conversations).
pub(crate) fn paint_badge(
    painter: &egui::Painter,
    p: &Palette,
    unread: u32,
    right_center: Pos2,
    muted: bool,
) -> Rect {
    let label = painter.layout_no_wrap(badge_label(unread), theme::semibold(11.0), Color32::WHITE);
    let size = vec2((label.size().x + 10.0).max(18.0), 18.0);
    let rect = Rect::from_min_size(
        Pos2::new(right_center.x - size.x, right_center.y - size.y / 2.0),
        size,
    );
    painter.rect_filled(
        rect,
        CornerRadius::same(9),
        if muted { p.badge_muted } else { p.badge },
    );
    painter.galley(
        rect.center() - label.size() / 2.0,
        label,
        Color32::PLACEHOLDER,
    );
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_labels_cap_at_99() {
        assert_eq!(badge_label(1), "1");
        assert_eq!(badge_label(99), "99");
        assert_eq!(badge_label(100), "99+");
    }

    #[test]
    fn preview_markers_become_icons() {
        assert_eq!(
            preview_parts("[Image]"),
            (Some(icons::IMAGE), "Photo".into())
        );
        assert_eq!(
            preview_parts("[File] báo cáo.pdf"),
            (Some(icons::FILE), "báo cáo.pdf".into())
        );
        assert_eq!(
            preview_parts("Missed call"),
            (Some(icons::PHONE), "Missed call".into())
        );
        assert_eq!(
            preview_parts("Outgoing video call · 1:05"),
            (Some(icons::PHONE), "Outgoing video call · 1:05".into())
        );
        assert_eq!(preview_parts("xin chào"), (None, "xin chào".into()));
        assert_eq!(
            preview_parts("Missed the bus, sorry"),
            (None, "Missed the bus, sorry".into())
        );
    }

    /// Draws a list with every row variant (group, pinned, unread, media preview) headless.
    #[test]
    fn rows_draw_headless() {
        use zalor_model::{Account, ClientEvent, ConversationKind, Preview, UserId};

        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        let mut group = Conversation::new(
            ConvId::new("g"),
            ConversationKind::Group { member_count: 4 },
            "Nhóm Gia Đình",
        );
        group.unread = 120;
        group.pinned = true;
        group.last_message = Some(Preview {
            sender: UserId::new("lan"),
            text: "[Image]".into(),
            ts: time_fmt::now(),
        });
        let mut direct = Conversation::new(
            ConvId::new("d"),
            ConversationKind::Direct {
                peer: UserId::new("an"),
            },
            "Trần Văn An",
        );
        direct.last_message = Some(Preview {
            sender: UserId::new("me"),
            text: "hẹn gặp lại".into(),
            ts: Timestamp(time_fmt::now().millis() - 3 * 86_400_000),
        });
        state.apply(ClientEvent::ConversationsLoaded(vec![group, direct]));

        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut list = ChatList::default();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(list.show(ui, &state), None);
            });
            out.textures_delta.clear();
        }
        list.search = "zzz".into();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            list.show(ui, &state);
        });
        out.textures_delta.clear();
    }
}
