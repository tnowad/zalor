//! The filters, tabs and rows the chat list paints.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;
use crate::tokens::{pad, size, text};
use zalor_model::organizer::arrange::ChatKind;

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

/// The look-back choices of "Mentions me", in days; the first one is the default.
const MENTION_DAYS: [i64; 3] = [7, 1, 30];

/// What the label filter dropdown or the "…" menu picked.
#[derive(Clone, Copy)]
pub(super) enum FilterPick {
    All,
    Unread,
    /// "Mentions me" over this many days, or off.
    Mentions(Option<i64>),
    Label(i64),
    ManageLabels,
    MarkAllRead,
    Groups,
    People,
    Unanswered,
    Waiting,
    /// Open one of the lines' lists (the archive, the snoozed chats).
    Open(Folder),
    ManageFolders,
}

/// The right end of the tab row: the filter dropdown and the "…" menu, as plain text and icons
/// (no button fill). Returns the pick and where the dropdown begins.
pub(super) fn label_filter(
    ui: &mut Ui,
    state: &State,
    filters: Filters,
    tab_row: Rect,
    open: bool,
    tabs_end: f32,
) -> (Option<FilterPick>, f32) {
    let p = theme::palette(ui);
    let mut picked = None;
    let mut on = filters.chips();
    let title = match (on.next(), on.count()) {
        (None, _) => t("list.filter_title").to_owned(),
        (Some(chip), 0) => filters.name(state, chip),
        (Some(_), more) => tf("list.filters_n", &[("n", &(more + 1).to_string())]),
    };
    let centre_y = tab_row.center().y - 1.0;
    let response = more_button(ui, tab_row.max.x - HEADER_INSET, centre_y);
    egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(170.0);
        menu_body(ui, |ui| {
            more_menu(ui, state, &mut picked);
        });
    });

    // The title with its caret, left of the dots; a long label name is cut short of the tabs.
    let right = response.rect.min.x - 10.0;
    let caret = ui.painter().layout_no_wrap(
        icons::CARET_DOWN.to_owned(),
        FontId::proportional(size::ICON),
        p.text,
    );
    let room = right - tab_row.min.x - space::M - caret.size().x;
    let mut job = LayoutJob::default();
    let color = if filters.is_empty() {
        p.text
    } else {
        p.primary
    };
    job.append(&title, 0.0, format(theme::regular(text::BODY), color));
    let mut galley = elided(ui, job, room.max(20.0));
    // Where the tabs would be cut off, "Labels" is left to the caret; a chosen filter is
    // shortened instead.
    let beside_tabs = right - tabs_end - space::M - space::M - caret.size().x;
    let mut gap = space::M;
    if tabs_end > 0.0 && galley.size().x > beside_tabs {
        let mut job = LayoutJob::default();
        if filters.is_empty() {
            gap = 0.0;
        } else {
            job.append(&title, 0.0, format(theme::regular(text::BODY), color));
        }
        galley = elided(ui, job, beside_tabs.max(20.0));
    }
    let height = input_mode::target(ui.ctx(), 24.0);
    // Still wide enough for a finger with the caret alone.
    let width = (galley.size().x + gap + caret.size().x).max(height);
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
        Pos2::new(
            right - galley.size().x - gap - caret.size().x,
            centre_y - galley.size().y / 2.0,
        ),
        galley.clone(),
        Color32::PLACEHOLDER,
    );
    ui.painter().galley(
        Pos2::new(
            right - caret.size().x,
            centre_y - caret.size().y / 2.0 + 1.0,
        ),
        caret,
        Color32::PLACEHOLDER,
    );
    let popup = egui::Popup::menu(&response);
    if open {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
    }
    popup.show(|ui| {
        ui.set_min_width(190.0);
        // egui's menus pad their words by 2 pt, which under a finger's tall rows reads as none.
        if input_mode::is_touch(ui.ctx()) {
            ui.spacing_mut().button_padding.x = space::M;
        }
        menu_body(ui, |ui| {
            filter_menu(ui, state, filters, &mut picked);
        });
    });
    (picked, area.min.x)
}

/// The "…" menu: what is done to the list as a whole, and the lists kept out of it.
fn more_menu(ui: &mut Ui, state: &State, picked: &mut Option<FilterPick>) {
    let mut item = |ui: &mut Ui, label: &str, pick: FilterPick| {
        let icon = match &pick {
            FilterPick::MarkAllRead => crate::icons::CHECKS,
            FilterPick::ManageFolders => crate::icons::PENCIL_SIMPLE,
            _ => crate::icons::FOLDER,
        };
        if crate::components::menu::entry(ui, icon, label).clicked() {
            *picked = Some(pick);
            ui.close();
        }
    };
    item(ui, t("list.mark_all_read"), FilterPick::MarkAllRead);
    item(ui, t("folders.manage"), FilterPick::ManageFolders);
    for folder in [Folder::Archive, Folder::Snoozed] {
        if folder.members(state, ChatTab::Focused).next().is_some() {
            item(ui, t(folder.title_key()), FilterPick::Open(folder));
        }
    }
}

/// The "…" button, its right edge at `right`.
pub(super) fn more_button(ui: &mut Ui, right: f32, centre_y: f32) -> Response {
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

/// The entries of the filter dropdown: all, the filters, each label, manage.
fn filter_menu(ui: &mut Ui, state: &State, filters: Filters, picked: &mut Option<FilterPick>) {
    let mut line = |ui: &mut Ui, on: bool, label: &str, pick: FilterPick| {
        if ui.selectable_label(on, label).clicked() {
            *picked = Some(pick);
            ui.close();
        }
    };
    line(
        ui,
        filters.is_empty(),
        t("list.filter_all"),
        FilterPick::All,
    );
    line(
        ui,
        filters.unread,
        t("list.filter_unread"),
        FilterPick::Unread,
    );
    let mentions = filters.mentions;
    line(
        ui,
        mentions.is_some(),
        t("list.filter_mentions"),
        FilterPick::Mentions(mentions.is_none().then_some(MENTION_DAYS[0])),
    );
    if let Some(current) = mentions {
        ui.horizontal(|ui| {
            for days in MENTION_DAYS {
                let label = tf("list.mention_days", &[("n", &days.to_string())]);
                line(
                    ui,
                    current == days,
                    &label,
                    FilterPick::Mentions(Some(days)),
                );
            }
        });
    }
    line(
        ui,
        filters.kind == ChatKind::Groups,
        t("list.filter_groups"),
        FilterPick::Groups,
    );
    line(
        ui,
        filters.kind == ChatKind::People,
        t("list.filter_people"),
        FilterPick::People,
    );
    line(
        ui,
        filters.unanswered,
        t("list.filter_theirs"),
        FilterPick::Unanswered,
    );
    line(
        ui,
        filters.waiting,
        t("list.filter_waiting"),
        FilterPick::Waiting,
    );
    // Without labels there is nothing to set apart from "manage".
    if !state.labels().is_empty() {
        ui.separator();
    }
    for l in state.labels() {
        if chat_list_menu::label_entry(ui, l, filters.label == Some(l.id), false).clicked() {
            *picked = Some(FilterPick::Label(l.id));
            ui.close();
        }
    }
    ui.separator();
    if crate::components::menu::entry(ui, crate::icons::PENCIL_SIMPLE, t("list.manage_labels"))
        .clicked()
    {
        *picked = Some(FilterPick::ManageLabels);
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

/// One line of text cut with an ellipsis to `max_width`.
pub(super) fn elided(ui: &Ui, job: LayoutJob, max_width: f32) -> Arc<Galley> {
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
    clippy::too_many_arguments,
    reason = "one row: its fill, text lines and badges"
)]
pub(super) fn row(
    ui: &mut Ui,
    state: &State,
    conv: &Conversation,
    selected: bool,
    now: Timestamp,
    favorite: bool,
    note: Option<&str>,
    menu: &mut MenuOutput,
) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(ui.available_width(), chat_row_height(ui)),
        Sense::click(),
    );
    let muted = crate::mute::is_muted(ui.ctx(), conv.id.as_str(), now.millis());
    response.widget_info(|| {
        let name = row_sentence(state, conv, now, muted);
        let mut info = WidgetInfo::labeled(Role::Button, true, name);
        info.selected = selected.then_some(true);
        info
    });
    // Reached with the arrows or Tab at the edge of the list: scrolled to, so the next one shows.
    if crate::focus_keys::arrived(ui.ctx(), response.id) {
        crate::components::reveal(ui, &response);
    }
    if !ui.is_rect_visible(rect) {
        return false;
    }
    crate::components::row_swipe::opens_menu(ui, &mut response);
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
    // Something dragged in from another app would be meant for this chat: the row says so.
    #[cfg(not(target_arch = "wasm32"))]
    let dropping =
        !state.is_hidden(&conv.id) && crate::platform::drop_target::row(ui, rect, &conv.id);
    #[cfg(target_arch = "wasm32")]
    let dropping = false;
    if selected || dropping {
        painter.rect_filled(fill_rect, CornerRadius::same(radius::CARD), p.row_selected);
    } else if response.hovered() {
        painter.rect_filled(fill_rect, CornerRadius::same(radius::CARD), p.row_hover);
    }

    crate::special_chat::avatar(ui, state, conv, center, AVATAR);

    crate::presence::dot_for(ui, state, conv, center, AVATAR);
    let unread = conv.has_unread();

    // Line 1, right: [pin] time. With enlarged text the name comes first: the time, which
    // the chat shows too, makes room for it (a screen reader is still told it).
    let name_font = if unread {
        theme::semibold(text::TITLE)
    } else {
        theme::regular(text::TITLE)
    };
    let room_for_time = theme::text_scale() <= 1.3 || {
        let name = painter.layout_no_wrap(conv.name.clone(), name_font.clone(), p.text);
        right - text_left - name.size().x >= 4.0 * name_font.size
    };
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
        room_for_time,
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
    let name = crate::emoji_art::line_of(&conv.name);
    crate::emoji_art::append_text(&mut job, name, 0.0, &format(name_font, p.text));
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
            crate::theme::regular(text::BODY),
            color,
        );
        text_left += 20.0;
    }
    if state.woken(&conv.id).is_some() {
        painter.text(
            Pos2::new(text_left + 7.0, line2),
            Align2::CENTER_CENTER,
            icons::ALARM,
            crate::theme::regular(text::BODY),
            p.primary,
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
    if let Some(note) = note {
        let mut job = LayoutJob::default();
        job.append(note, 0.0, format(theme::regular(text::BODY), p.primary));
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        painter.galley(
            Pos2::new(text_left, line2 - galley.size().y / 2.0),
            galley,
            Color32::PLACEHOLDER,
        );
    } else if let Some(typing) = crate::presence::list_typing(state, conv, now) {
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
            crate::emoji_art::line_of(&text),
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
            crate::emoji_art::line_of(&prefix),
            0.0,
            &format(theme::regular(text::BODY), color),
        );
        if let Some(icon) = icon {
            job.append(icon, 0.0, format(crate::theme::regular(text::BODY), color));
            job.append(" ", 0.0, format(theme::regular(text::BODY), color));
        }
        crate::emoji_art::append_text(
            &mut job,
            crate::emoji_art::line_of(&text),
            0.0,
            &format(theme::regular(text::BODY), color),
        );
        let galley = elided(ui, job, (preview_right - text_left).max(20.0));
        let at = Pos2::new(text_left, line2 - galley.size().y / 2.0);
        crate::emoji_art::paint_galley(painter, at, &galley, color);
    }
    response.clicked()
}

/// What a chat's row says, as one sentence: what [`row`] shows, in words.
fn row_sentence(state: &State, conv: &Conversation, now: Timestamp, muted: bool) -> String {
    let mut parts = vec![crate::describe::name(&conv.name)];
    if conv.is_group() {
        parts.push(t("a11y.group").to_owned());
    }
    if conv.unread > 0 {
        parts.push(tf("a11y.unread", &[("n", &conv.unread.to_string())]));
    } else if conv.marked_unread {
        parts.push(t("a11y.marked_unread").to_owned());
    }
    if state.has_mention(&conv.id) {
        parts.push(t("a11y.mentioned").to_owned());
    }
    match state.send_state(&conv.id) {
        Some(SendState::Sending) => parts.push(t("receipt.sending").to_owned()),
        Some(SendState::Failed) => parts.push(t("receipt.failed").to_owned()),
        None => {}
    }
    let draft = state.draft_preview(&conv.id);
    if let Some(typing) = crate::presence::list_typing(state, conv, now) {
        parts.push(typing);
    } else if let Some(draft) = draft {
        let text = if draft.is_empty() {
            t("chats.draft_photo")
        } else {
            draft
        };
        parts.push(tf("a11y.draft", &[("text", &crate::describe::name(text))]));
    } else if let Some(line) = state.reaction_line(&conv.id) {
        let name = crate::describe::name(state.display_name(&line.user));
        parts.push(tf("list.reacted", &[("name", &name), ("icon", &line.icon)]));
    } else if let Some(preview) = &conv.last_message {
        let (_, text) = preview_parts(&preview.text);
        if state.account().is_some_and(|a| a.user_id == preview.sender) {
            parts.push(format!("{}: {text}", t("chats.you")));
        } else if conv.is_group() {
            let name = crate::describe::name(state.display_name(&preview.sender));
            parts.push(format!("{name}: {text}"));
        } else {
            parts.push(text);
        }
    }
    let ts = conv
        .last_message
        .as_ref()
        .map_or(conv.last_activity, |m| m.ts);
    if ts.millis() > 0 {
        parts.push(time_fmt::list_time_relative(ts, now));
    }
    if conv.is_pinned() {
        parts.push(t("a11y.pinned").to_owned());
    }
    if muted {
        parts.push(t("a11y.muted").to_owned());
    }
    if let Some(label) = state.label_of(&conv.id) {
        let label = crate::describe::name(&label.display_name());
        parts.push(tf("a11y.label", &[("name", &label)]));
    }
    crate::describe::plain(&parts.join(", ")).into_owned()
}

/// Paints the time (and a pin for pinned conversations) right-aligned at `right` on the line
/// centred at `line1`. Returns the left edge of what it painted.
#[expect(
    clippy::too_many_arguments,
    reason = "the row's time, pin and mute state"
)]
#[expect(clippy::fn_params_excessive_bools, reason = "what the row's chat is")]
pub(super) fn paint_time_and_pin(
    painter: &egui::Painter,
    p: &Palette,
    conv: &Conversation,
    unread: bool,
    muted: bool,
    now: Timestamp,
    right: f32,
    line1: f32,
    draft: bool,
    with_time: bool,
) -> f32 {
    let ts = conv
        .last_message
        .as_ref()
        .map_or(conv.last_activity, |m| m.ts);
    // An unsent draft takes the place of the time, in the warning colour (`STR_DRAFT`).
    let time = if draft {
        t("chats.draft").to_owned()
    } else if ts.millis() > 0 && with_time {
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
