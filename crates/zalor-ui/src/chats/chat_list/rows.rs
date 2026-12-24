//! The filters, tabs and rows the chat list paints.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;
use crate::tokens::{pad, size, text};

/// Whether the label filter and the unread filter let `conv` through. The open conversation
/// stays under "Unread", so reading it does not take its row away from under the pointer.
pub(super) fn passes(
    state: &State,
    label: Option<i64>,
    unread_only: bool,
    conv: &Conversation,
) -> bool {
    label.is_none_or(|id| state.label_of(&conv.id).is_some_and(|l| l.id == id))
        && (!unread_only || conv.has_unread() || state.active() == Some(&conv.id))
}

/// Whether the search text is a phone number: 9 to 15 digits, with the usual separators.
pub(super) fn looks_like_phone(query: &str) -> bool {
    let digits = query.chars().filter(char::is_ascii_digit).count();
    (9..=15).contains(&digits)
        && query
            .chars()
            .all(|c| c.is_ascii_digit() || " +.-()".contains(c))
}

/// "Find friend via phone number": the server is asked only on the click.
pub(super) fn find_phone_row(ui: &mut Ui, phone: &str) -> bool {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad::L, pad::XS))
        .show(ui, |ui| {
            let label = tf("search.find_phone", &[("phone", phone)]);
            Button::secondary(&label).full_width().show(ui).clicked()
        })
        .inner
}

/// Whether the "Mentions me" filter lets `conv` through; the open conversation stays.
pub(super) fn mentioned_in(state: &State, days: Option<i64>, conv: &Conversation) -> bool {
    days.is_none_or(|days| {
        let since = Timestamp(time_fmt::now().millis() - days * 86_400_000);
        state.active() == Some(&conv.id) || state.mentioned_since(&conv.id, since)
    })
}

/// The look-back choices of "Mentions me", in days; the first one is the default.
const MENTION_DAYS: [i64; 3] = [7, 1, 30];

/// What the label filter dropdown or the "…" menu picked.
pub(super) enum FilterPick {
    All,
    Unread,
    /// "Mentions me" over this many days, or off.
    Mentions(Option<i64>),
    Label(i64),
    Manage,
    MarkAllRead,
}

/// The right end of the tab row: the "Labels" dropdown and the "…" menu, as plain text and
/// icons (no button fill). Labels filters the list; "…" holds "Mark all as read".
pub(super) fn label_filter(
    ui: &mut Ui,
    state: &State,
    current: Option<i64>,
    unread_only: bool,
    mention_days: Option<i64>,
    tab_row: Rect,
) -> Option<FilterPick> {
    let p = theme::palette(ui);
    let mut picked = None;
    let selected = current.and_then(|id| state.labels().iter().find(|l| l.id == id));
    let title = match selected {
        Some(l) => l.display_name(),
        None if unread_only => t("list.filter_unread").to_owned(),
        None if mention_days.is_some() => t("list.filter_mentions").to_owned(),
        None => t("list.filter_title").to_owned(),
    };
    let centre_y = tab_row.center().y - 1.0;
    let response = more_button(ui, tab_row.max.x - HEADER_INSET, centre_y);
    egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(170.0);
        menu_body(ui, |ui| {
            if ui.button(t("list.mark_all_read")).clicked() {
                picked = Some(FilterPick::MarkAllRead);
                ui.close();
            }
        });
    });

    // "Labels" with its caret, left of the dots; a long label name is cut short of the tabs.
    let right = response.rect.min.x - 10.0;
    let caret = ui.painter().layout_no_wrap(
        icons::CARET_DOWN.to_owned(),
        FontId::proportional(size::ICON),
        p.text,
    );
    let room = right - tab_row.min.x - space::M - caret.size().x;
    let mut job = LayoutJob::default();
    job.append(&title, 0.0, format(theme::regular(text::BODY), p.text));
    let galley = elided(ui, job, room.max(20.0));
    let width = galley.size().x + space::M + caret.size().x;
    let height = input_mode::target(ui.ctx(), 24.0);
    let area = Rect::from_min_size(
        Pos2::new(right - width, centre_y - height / 2.0),
        vec2(width, height),
    );
    let response = ui
        .interact(area, ui.scope_id().with("list-labels"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &title));
    focus_ring(ui, &response, area, radius::SMALL, p.primary);
    ui.painter().galley(
        Pos2::new(area.min.x, centre_y - galley.size().y / 2.0),
        galley.clone(),
        Color32::PLACEHOLDER,
    );
    ui.painter().galley(
        Pos2::new(
            area.min.x + galley.size().x + space::M,
            centre_y - caret.size().y / 2.0 + 1.0,
        ),
        caret,
        Color32::PLACEHOLDER,
    );
    egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(170.0);
        menu_body(ui, |ui| {
            filter_menu(ui, state, current, unread_only, mention_days, &mut picked);
        });
    });
    picked
}

/// The "…" button, its right edge at `right`.
fn more_button(ui: &mut Ui, right: f32, centre_y: f32) -> Response {
    let side = input_mode::target(ui.ctx(), 24.0);
    let rect = Rect::from_min_size(
        Pos2::new(right - side, centre_y - side / 2.0),
        vec2(side, side),
    );
    let dots = |painter: &egui::Painter, centre: Pos2, color: Color32| {
        for dx in [-6.0, 0.0, 6.0] {
            painter.circle_filled(centre + vec2(dx, 0.0), 1.6, color);
        }
    };
    place(
        ui,
        rect,
        IconButton::painted(t("common.more"), &dots).size(24.0),
    )
}

/// The entries of the "Labels" dropdown: all, unread, each label, manage.
fn filter_menu(
    ui: &mut Ui,
    state: &State,
    current: Option<i64>,
    unread_only: bool,
    mention_days: Option<i64>,
    picked: &mut Option<FilterPick>,
) {
    ui.set_min_width(170.0);
    if ui
        .selectable_label(
            current.is_none() && !unread_only && mention_days.is_none(),
            t("list.filter_all"),
        )
        .clicked()
    {
        *picked = Some(FilterPick::All);
        ui.close();
    }
    if ui
        .selectable_label(unread_only, t("list.filter_unread"))
        .clicked()
    {
        *picked = Some(FilterPick::Unread);
        ui.close();
    }
    if ui
        .selectable_label(mention_days.is_some(), t("list.filter_mentions"))
        .clicked()
    {
        *picked = Some(FilterPick::Mentions(
            mention_days.is_none().then_some(MENTION_DAYS[0]),
        ));
        ui.close();
    }
    if let Some(current) = mention_days {
        ui.horizontal(|ui| {
            for days in MENTION_DAYS {
                let label = tf("list.mention_days", &[("n", &days.to_string())]);
                if ui.selectable_label(current == days, label).clicked() {
                    *picked = Some(FilterPick::Mentions(Some(days)));
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    for l in state.labels() {
        if chat_list_menu::label_entry(ui, l, current == Some(l.id), false).clicked() {
            *picked = Some(FilterPick::Label(l.id));
            ui.close();
        }
    }
    ui.separator();
    if ui.button(t("list.manage_labels")).clicked() {
        *picked = Some(FilterPick::Manage);
        ui.close();
    }
}

/// The "@" marker: a small round badge ("you were mentioned") whose right edge is at
/// `right_center.x`. Returns its rectangle.
fn paint_mention(painter: &egui::Painter, p: &Palette, right_center: Pos2) -> Rect {
    let rect = Rect::from_center_size(right_center - vec2(9.0, 0.0), vec2(18.0, 18.0));
    painter.circle_filled(rect.center(), 9.0, p.badge);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "@",
        theme::semibold(text::CAPTION),
        crate::tokens::overlay::FG,
    );
    rect
}

/// The "Focused" / "Other" tabs. Returns the tab clicked and the row's rectangle.
pub(super) fn tabs(ui: &mut Ui, state: &State, current: ChatTab) -> (Option<ChatTab>, Rect) {
    let p = theme::palette(ui);
    let height = tab_height(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let mut clicked = None;
    let mut x = rect.min.x + HEADER_INSET;
    let mut shown = vec![
        (ChatTab::Focused, t("chats.focused")),
        (ChatTab::Other, t("chats.other")),
    ];
    // Without the split there is nothing to switch between; the row keeps the label filter.
    if !state.privacy().separate_tabs() {
        shown.clear();
    }
    for (tab, label) in shown {
        let active = tab == current;
        let color = if active { p.primary } else { p.text_secondary };
        let galley =
            ui.painter()
                .layout_no_wrap(label.to_owned(), theme::semibold(text::BODY), color);
        let unread = tab != current && state.unread_in(tab) > 0;
        let width = galley.size().x + if unread { 10.0 } else { 0.0 };
        let hit = Rect::from_min_size(Pos2::new(x - 6.0, rect.min.y), vec2(width + 12.0, height));
        let response = ui
            .interact(hit, ui.scope_id().with(("chat-tab", label)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, label));
        focus_ring(ui, &response, hit, radius::SMALL, p.primary);
        ui.painter().galley(
            Pos2::new(x, rect.center().y - galley.size().y / 2.0),
            galley.clone(),
            Color32::PLACEHOLDER,
        );
        if unread {
            ui.painter().circle_filled(
                Pos2::new(x + galley.size().x + 6.0, rect.center().y - 5.0),
                3.5,
                p.badge,
            );
        }
        if active {
            let y = rect.max.y - 1.0;
            ui.painter().line_segment(
                [Pos2::new(x, y), Pos2::new(x + galley.size().x, y)],
                egui::Stroke::new(2.0, p.primary),
            );
        }
        if response.clicked() && !active {
            clicked = Some(tab);
        }
        x += width + 12.0;
    }
    ui.painter().hline(
        rect.x_range(),
        rect.max.y - 0.5,
        egui::Stroke::new(1.0, p.divider),
    );
    // What is left of the row, past the tabs.
    (clicked, rect.with_min_x(x))
}

pub(super) enum StrangersAction {
    Back,
    MarkAllRead,
    DeleteAll,
}

/// "< Strangers" above the stranger conversations, with the folder's "…" menu.
pub(super) fn strangers_header(ui: &mut Ui) -> Option<StrangersAction> {
    let p = theme::palette(ui);
    let height = tab_height(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, t("chats.strangers")));
    focus_ring(ui, &response, rect, radius::SMALL, p.primary);
    let mut job = LayoutJob::default();
    job.append(
        icons::CARET_LEFT,
        0.0,
        format(FontId::proportional(size::ICON_SMALL), p.text),
    );
    job.append(
        &format!("  {}", t("chats.strangers")),
        0.0,
        format(theme::semibold(text::BODY), p.text),
    );
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        Pos2::new(rect.min.x + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        Color32::PLACEHOLDER,
    );
    let mut action = response.clicked().then_some(StrangersAction::Back);
    let more = more_button(ui, rect.max.x - HEADER_INSET, rect.center().y);
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(170.0);
        menu_body(ui, |ui| {
            if ui.button(t("list.mark_all_read")).clicked() {
                action = Some(StrangersAction::MarkAllRead);
                ui.close();
            }
            let delete = egui::RichText::new(t("list.delete_all")).color(p.error);
            if ui.button(delete).clicked() {
                action = Some(StrangersAction::DeleteAll);
                ui.close();
            }
        });
    });
    action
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

pub(super) fn format(font: FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font,
        color,
        valign: egui::Align::Center,
        ..Default::default()
    }
}

/// Splits a chat-list preview into a type icon and its text: the `[Image]`, `[Video]`,
/// `[File] name` and `[Sticker]` markers of `MessageBody::preview_text` become icons, and call
/// lines get a phone.
pub(crate) fn preview_parts(text: &str) -> (Option<&'static str>, String) {
    if zalor_model::system_line::decode(text).is_some() {
        return (None, crate::system_line::localize(text));
    }
    for (tag, key) in [
        ("[Urgent] ", "urgency.urgent"),
        ("[Important] ", "urgency.important"),
    ] {
        if let Some(rest) = text.strip_prefix(tag) {
            return (None, format!("[{}] {rest}", t(key)));
        }
    }
    if text == zalor_model::VANISHED_TEXT {
        (None, t("vanish.deleted").to_owned())
    } else if text == "[Image]" {
        (Some(icons::IMAGE), t("common.photo").to_owned())
    } else if text == "[Video]" {
        (Some(icons::VIDEO), t("preview.video").to_owned())
    } else if text == "[Sticker]" {
        (Some(icons::STICKER), t("preview.sticker").to_owned())
    } else if text == "[GIF]" {
        (Some(icons::IMAGE), t("preview.gif").to_owned())
    } else if text == "[Voice]" {
        (Some(icons::MICROPHONE), t("parts.voice_message").to_owned())
    } else if let Some(name) = text.strip_prefix("[File] ") {
        (Some(icons::FILE), name.to_owned())
    } else if let Some(name) = text.strip_prefix("[Folder] ") {
        (Some(icons::FOLDER), name.to_owned())
    } else if let Some(rest) = text.strip_prefix("[Link]") {
        (Some(icons::LINK), rest.trim_start().to_owned())
    } else if let Some(rest) = text.strip_prefix("[Location]") {
        (Some(icons::MAP_PIN), or_label(rest, t("parts.location")))
    } else if let Some(rest) = text.strip_prefix("[Contact]") {
        (Some(icons::USER), or_label(rest, t("preview.contact")))
    } else if let Some(rest) = text.strip_prefix("[Poll]") {
        (Some(icons::CHART_BAR), or_label(rest, t("parts.poll")))
    } else if let Some(rest) = text.strip_prefix("[To-do]") {
        (Some(icons::LIST_CHECKS), or_label(rest, t("preview.todo")))
    } else if text.starts_with(zalor_model::CALL_MARKER) {
        (Some(icons::PHONE), crate::system_line::localize(text))
    } else if is_call_line(text) {
        // A chat-list row from the server, or a line cached before calls were markers.
        (Some(icons::PHONE), crate::system_line::localize(text))
    } else {
        (None, crate::system_line::localize(text))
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

#[allow(
    clippy::too_many_lines,
    reason = "one row: its fill, text lines and badges"
)]
pub(super) fn row(
    ui: &mut Ui,
    state: &State,
    conv: &Conversation,
    selected: bool,
    now: Timestamp,
    favorite: bool,
    menu: &mut MenuOutput,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let muted = crate::mute::is_muted(ui.ctx(), conv.id.as_str(), now.millis());
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Button, true, &conv.name);
        info.selected = selected.then_some(true);
        info
    });
    response.context_menu(|ui| {
        menu_body(ui, |ui| {
            chat_list_menu::show_menu(ui, state, &conv.id, (muted, favorite), menu);
        });
    });
    let p = theme::palette(ui);
    focus_ring(
        ui,
        &response,
        row_geometry(rect).fill,
        radius::CARD,
        p.primary,
    );
    let painter = ui.painter();
    let RowGeometry {
        fill: fill_rect,
        avatar_center: center,
        text_left,
        right,
        line1,
        line2,
    } = row_geometry(rect);
    if selected {
        painter.rect_filled(fill_rect, CornerRadius::same(radius::CARD), p.row_selected);
    } else if response.hovered() {
        painter.rect_filled(fill_rect, CornerRadius::same(radius::CARD), p.row_hover);
    }

    crate::special_chat::avatar(ui, state, conv, center, AVATAR);

    crate::presence::dot_for(ui, state, conv, center, AVATAR);
    let unread = conv.has_unread();

    // Line 1, right: [pin] time.
    let draft = state.draft_preview(&conv.id);
    let x = paint_time_and_pin(
        painter,
        p,
        conv,
        unread,
        muted,
        now,
        right,
        line1,
        draft.is_some(),
    );

    // Line 1, left: [group icon] name.
    let mut job = LayoutJob::default();
    // A group with its own picture gets the people glyph; one without shows the cluster.
    if conv.is_group() && conv.avatar_url.is_some() {
        job.append(
            icons::USERS,
            0.0,
            format(FontId::proportional(size::ICON_SMALL), p.text_secondary),
        );
        job.append(" ", 0.0, format(theme::regular(text::SUBTITLE), p.text));
    }
    let name_font = if unread {
        theme::semibold(text::TITLE)
    } else {
        theme::regular(text::TITLE)
    };
    crate::emoji_art::append_text(&mut job, &conv.name, 0.0, &format(name_font, p.text));
    let name = elided(ui, job, (x - 8.0 - text_left).max(20.0));
    let name_at = Pos2::new(text_left, line1 - name.size().y / 2.0);
    crate::emoji_art::paint_galley(painter, name_at, &name, p.text);

    // Line 2, right: unread badge (grey when muted; a dot for a conversation marked unread by
    // hand), or the bell-slash of a muted one, with the "@" marker to its left.
    let mut preview_right = right;
    if conv.unread > 0 {
        let badge_rect = Badge::new(conv.unread)
            .cap(badge::CAP_CHAT_LIST)
            .muted(muted)
            .paint(painter, p, Pos2::new(right - 4.0, line2));
        preview_right = badge_rect.min.x - 8.0;
    } else if conv.marked_unread {
        painter.circle_filled(Pos2::new(right - 5.0, line2), 5.0, p.badge);
        preview_right = right - 18.0;
    }
    if state.has_mention(&conv.id) {
        let at = paint_mention(painter, p, Pos2::new(preview_right, line2));
        preview_right = at.min.x - 6.0;
    }

    // Line 2, left of the preview: the sending / failed icon, then the label's tag.
    let mut text_left = text_left;
    if let Some(send) = state.send_state(&conv.id) {
        let (glyph, color) = match send {
            SendState::Sending => (icons::CLOCK, p.text_secondary),
            SendState::Failed => (icons::WARNING_CIRCLE, p.error),
        };
        painter.text(
            Pos2::new(text_left + 7.0, line2),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(text::BODY),
            color,
        );
        text_left += 20.0;
    }
    if let Some(label) = state.label_of(&conv.id) {
        chat_list_menu::tag_glyph(
            painter,
            Pos2::new(text_left + 7.0, line2),
            13.0,
            chat_list_menu::label_color(&label.color),
        );
        text_left += 20.0;
    }

    // Line 2, left: [type icon] sender: preview, or who is typing.
    if let Some(typing) = crate::presence::list_typing(state, conv, now) {
        let galley = elided(
            ui,
            crate::presence::text_job(&typing, &format(theme::regular(text::BODY), p.primary)),
            (preview_right - text_left).max(20.0),
        );
        let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
        crate::presence::paint_text(painter, at, &galley);
    } else if let Some(text) = draft {
        // Pictures alone have no words of their own.
        let text = if text.is_empty() {
            t("chats.draft_photo")
        } else {
            text
        };
        // The draft's text, without a sender (the original's `senderName` is dropped for a draft).
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut job = LayoutJob::default();
        job.append(
            &flat,
            0.0,
            format(theme::regular(text::BODY), p.text_secondary),
        );
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        painter.galley(
            Pos2::new(text_left, line2 - galley.size().y / 2.0),
            galley,
            Color32::PLACEHOLDER,
        );
    } else if let Some(line) = state.reaction_line(&conv.id) {
        let color = if unread { p.text } else { p.text_secondary };
        let text = tf(
            "list.reacted",
            &[
                ("name", state.display_name(&line.user)),
                ("icon", &line.icon),
            ],
        );
        let mut job = LayoutJob::default();
        crate::emoji_art::append_text(
            &mut job,
            &text,
            0.0,
            &format(theme::regular(text::BODY), color),
        );
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
        crate::emoji_art::paint_galley(painter, at, &galley, color);
    } else if let Some(preview) = &conv.last_message {
        let prefix = if state.account().is_some_and(|a| a.user_id == preview.sender) {
            format!("{}: ", t("chats.you"))
        } else if conv.is_group() {
            format!("{}: ", state.display_name(&preview.sender))
        } else {
            String::new()
        };
        let color = if unread { p.text } else { p.text_secondary };
        let (icon, text) = preview_parts(&preview.text);
        let mut job = LayoutJob::default();
        crate::emoji_art::append_text(
            &mut job,
            &prefix,
            0.0,
            &format(theme::regular(text::BODY), color),
        );
        if let Some(icon) = icon {
            job.append(icon, 0.0, format(FontId::proportional(text::BODY), color));
            job.append(" ", 0.0, format(theme::regular(text::BODY), color));
        }
        crate::emoji_art::append_text(
            &mut job,
            &text,
            0.0,
            &format(theme::regular(text::BODY), color),
        );
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
        crate::emoji_art::paint_galley(painter, at, &galley, color);
    }
    response.clicked()
}

/// The line that stands for the folded stranger conversations: "Strangers (n)", the newest
/// one's sender and preview, its time and the unread total. Returns whether it was clicked.
pub(super) fn strangers_row(
    ui: &mut Ui,
    count: usize,
    unread: u32,
    newest: &Conversation,
    now: Timestamp,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let p = theme::palette(ui);
    response.widget_info(|| {
        let label = tf("chats.strangers_n", &[("count", &count.to_string())]);
        WidgetInfo::labeled(Role::Button, true, label)
    });
    focus_ring(
        ui,
        &response,
        row_geometry(rect).fill,
        radius::CARD,
        p.primary,
    );
    let painter = ui.painter();
    let RowGeometry {
        fill: fill_rect,
        avatar_center: center,
        text_left,
        right,
        line1,
        line2,
    } = row_geometry(rect);
    if response.hovered() {
        painter.rect_filled(fill_rect, CornerRadius::same(radius::CARD), p.row_hover);
    }
    painter.circle_filled(center, AVATAR / 2.0, p.input_bg);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        icons::USER_PLUS,
        FontId::proportional(size::ICON_LARGE),
        p.text_secondary,
    );
    let has_unread = unread > 0;
    let mut view = newest.clone();
    view.pin_ts = None;
    let x = paint_time_and_pin(
        painter, p, &view, has_unread, false, now, right, line1, false,
    );
    let name_font = if has_unread {
        theme::semibold(text::TITLE)
    } else {
        theme::regular(text::TITLE)
    };
    let mut job = LayoutJob::default();
    job.append(
        &tf("chats.strangers_n", &[("count", &count.to_string())]),
        0.0,
        format(name_font, p.text),
    );
    let name = elided(ui, job, (x - 8.0 - text_left).max(20.0));
    painter.galley(
        Pos2::new(text_left, line1 - name.size().y / 2.0),
        name,
        Color32::PLACEHOLDER,
    );
    let mut preview_right = right;
    if has_unread {
        let badge_rect =
            Badge::new(unread)
                .cap(badge::CAP_CHAT_LIST)
                .paint(painter, p, Pos2::new(right, line2));
        preview_right = badge_rect.min.x - 8.0;
    }
    let color = if has_unread { p.text } else { p.text_secondary };
    let text = newest.last_message.as_ref().map_or_else(String::new, |m| {
        let (_, text) = preview_parts(&m.text);
        text
    });
    let line = if text.is_empty() {
        newest.name.clone()
    } else {
        format!("{}: {text}", newest.name)
    };
    let mut job = LayoutJob::default();
    crate::emoji_art::append_text(
        &mut job,
        &line,
        0.0,
        &format(theme::regular(text::BODY), color),
    );
    let galley = elided(ui, job, (preview_right - text_left).max(20.0));
    let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
    crate::emoji_art::paint_galley(painter, at, &galley, color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Paints the time (and a pin for pinned conversations) right-aligned at `right` on the line
/// centred at `line1`. Returns the left edge of what it painted.
#[expect(
    clippy::too_many_arguments,
    reason = "the row's time, pin and mute state"
)]
fn paint_time_and_pin(
    painter: &egui::Painter,
    p: &Palette,
    conv: &Conversation,
    unread: bool,
    muted: bool,
    now: Timestamp,
    right: f32,
    line1: f32,
    draft: bool,
) -> f32 {
    let ts = conv
        .last_message
        .as_ref()
        .map_or(conv.last_activity, |m| m.ts);
    // An unsent draft takes the place of the time, in the warning colour (`STR_DRAFT`).
    let time = if draft {
        t("chats.draft").to_owned()
    } else if ts.millis() > 0 {
        time_fmt::list_time_relative(ts, now)
    } else {
        String::new()
    };
    let time_font = if unread {
        theme::semibold(text::CAPTION)
    } else {
        theme::regular(text::CAPTION)
    };
    let time_color = if draft {
        p.error
    } else if unread {
        p.text
    } else {
        p.text_secondary
    };
    let time_galley = painter.layout_no_wrap(time, time_font, time_color);
    let mut x = right - time_galley.size().x;
    painter.galley(
        Pos2::new(x, line1 - time_galley.size().y / 2.0),
        time_galley,
        Color32::PLACEHOLDER,
    );
    if muted {
        // The bell with a slash before the time, as the official list draws a muted chat.
        let bell = painter.layout_no_wrap(
            icons::BELL_SLASH.to_owned(),
            FontId::proportional(size::ICON_SMALL),
            p.time_text,
        );
        x -= bell.size().x + 6.0;
        painter.galley(
            Pos2::new(x, line1 - bell.size().y / 2.0),
            bell,
            Color32::PLACEHOLDER,
        );
    }
    if conv.is_pinned() {
        let pin = painter.layout_no_wrap(
            icons::PUSH_PIN.to_owned(),
            FontId::proportional(size::ICON_SMALL),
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
