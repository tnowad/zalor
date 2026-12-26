//! The pinned-messages banner under the conversation header, after Zalo PC's pin board: a white
//! card (radius 6) floating on the page background.
//!
//! - Collapsed: a chat icon, "Message" with the sender and one line of the newest pin, and on
//!   the right a "+N" toggle when more are pinned and a menu with Unpin.
//! - A pinned photo, GIF or video shows a small picture before its line, as on PC.
//! - A pinned poll or note shows its question or text, and who created it.
//! - Expanded: every pin as a row (sender, one line, Unpin); a "Collapse" link closes it.
//! - Clicking a pin asks to jump to the message ([`PinAction::Open`]); the log scrolls to it, or
//!   shows the pin's own copy when the message is not loaded. A tap on the picture of a pinned
//!   photo in that copy opens it in the picture viewer.

use crate::i18n::{t, tf};
use crate::tokens::{pad, text};
use egui::{Align, Align2, Color32, CornerRadius, Layout, Rect, Sense, Ui, vec2};
use zalor_model::{ConvId, MsgId, PinPicture, PinnedMessage, State, topic_pin};

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::image_viewer::{self, ViewerItem};
use crate::message_parts::{file_name_of, paint_cover};
use crate::tokens::{size, space};
use crate::{icons, input_mode, theme};

/// What the user asked for in the banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinAction {
    /// Go to this pinned message.
    Open(MsgId),
    Unpin(MsgId),
    /// Move this pin above the others (groups).
    ToTop(MsgId),
}

/// The side of a pin row's picture (PC: 18 px).
const ROW_PICTURE: f32 = 18.0;
/// The tallest a picture is in the pin's copy.
const COPY_PICTURE: f32 = 240.0;
/// The height of one pin row.
pub const ROW_HEIGHT: f32 = 50.0;
/// The card's corner radius.
const CARD_RADIUS: u8 = crate::tokens::radius::CONTROL;
/// Room for the "+N" toggle.
const TOGGLE_ROOM: f32 = 52.0;
/// The expanded list's height before it scrolls (five rows).
const MAX_LIST_HEIGHT: f32 = ROW_HEIGHT * 5.0;

/// The banner's state: whether the list is expanded.
#[derive(Default)]
pub struct PinBanner {
    expanded: Option<ConvId>,
}

impl PinBanner {
    /// Whether `conv` has a banner to show.
    pub fn has_pins(state: &State, conv: &ConvId) -> bool {
        state.pins(conv).is_some_and(|b| !b.items().is_empty())
    }

    /// Shows the banner for `conv` (nothing when it has no pins).
    pub fn show(&mut self, ui: &mut Ui, state: &State, conv: &ConvId) -> Vec<PinAction> {
        let Some(board) = state.pins(conv) else {
            return Vec::new();
        };
        let pins = board.items();
        if pins.is_empty() {
            if self.expanded.as_ref() == Some(conv) {
                self.expanded = None;
            }
            return Vec::new();
        }
        let expanded = self.expanded.as_ref() == Some(conv) && pins.len() > 1;
        let p = theme::palette(ui);
        let card = egui::Frame::new()
            .fill(p.surface)
            .corner_radius(CornerRadius::same(CARD_RADIUS))
            .show(ui, |ui| self.card(ui, state, conv, expanded));
        // The card's soft lower edge, in the gap under it.
        let rect = card.response.rect;
        ui.painter().hline(
            rect.x_range(),
            rect.max.y + 0.5,
            (1.0, crate::tokens::overlay::HAIRLINE),
        );
        card.inner
    }

    /// The card's rows: the newest pin, or (expanded) the list of every pin.
    fn card(
        &mut self,
        ui: &mut Ui,
        state: &State,
        conv: &ConvId,
        expanded: bool,
    ) -> Vec<PinAction> {
        let Some(board) = state.pins(conv) else {
            return Vec::new();
        };
        let pins = board.items();
        let p = theme::palette(ui);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut rows = Vec::new();
        if expanded {
            ui.horizontal(|ui| {
                ui.set_height(input_mode::target(ui.ctx(), size::CONTROL));
                ui.add_space(space::L);
                ui.label(
                    egui::RichText::new(tf("pin.pinned_n", &[("n", &pins.len().to_string())]))
                        .font(theme::semibold(text::BODY))
                        .color(p.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(space::L);
                    if Button::text(t("pin.collapse")).show(ui).clicked() {
                        self.expanded = None;
                    }
                });
            });
            // In a short window the list leaves the log most of the room.
            let height = ui.ctx().content_rect().height();
            let scrolled = egui::ScrollArea::vertical()
                .id_salt(("zalor-pins", conv.as_str()))
                .max_height(MAX_LIST_HEIGHT.min((height / 3.0).max(ROW_HEIGHT * 1.5)))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for pin in pins {
                        rows.extend(pin_row(ui, state, conv, pin, None));
                    }
                });
            crate::components::scroll::finger_scroll(ui, &scrolled);
        } else {
            rows = pin_row(ui, state, conv, &pins[0], Some(pins.len() - 1));
        }
        let mut actions = Vec::new();
        for row in rows {
            match row {
                RowAction::Pin(a) => actions.push(a),
                RowAction::Expand => self.expanded = Some(conv.clone()),
            }
        }
        actions
    }
}

enum RowAction {
    Pin(PinAction),
    Expand,
}

/// [`ROW_HEIGHT`], more where the two lines of enlarged text need it.
fn row_height(ui: &Ui) -> f32 {
    let line = ui.fonts_mut(|f| f.row_height(&theme::regular(text::BODY)));
    ROW_HEIGHT.max((2.0 * line + space::M).ceil())
}

/// One pin: the tile, "Message", the sender and preview line, then (collapsed) the "+N"
/// toggle, and the unpin menu. `more` is `Some(n)` for the collapsed banner.
fn pin_row(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    pin: &PinnedMessage,
    more: Option<usize>,
) -> Vec<RowAction> {
    let p = theme::palette(ui);
    let mut actions = Vec::new();
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, row_height(ui)), Sense::click());
    crate::components::named(&response, || t("pin.go_to").to_owned());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("pin.go_to"));
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(CARD_RADIUS), p.row_hover);
    }
    if more.is_none() {
        // Between the rows of the expanded list.
        painter.hline(
            rect.x_range().shrink(12.0),
            rect.max.y - 0.5,
            (1.0, p.divider),
        );
    }

    let side = input_mode::target(ui.ctx(), size::CONTROL);
    let buttons = side
        + space::L
        + if more.is_some_and(|n| n > 0) {
            TOGGLE_ROOM
        } else {
            0.0
        };
    if topic_pin(&pin.msg).is_some() {
        paint_topic_text(ui, &painter, state, conv, pin, rect, buttons);
    } else {
        paint_pin_text(ui, &painter, state, pin, rect, buttons);
    }

    // The buttons on the right, right to left: the menu, then the "+N" toggle.
    let busy = state.pins(conv).is_some_and(|b| b.is_busy(&pin.msg));
    let area = Rect::from_min_max(
        egui::pos2(rect.max.x - buttons, rect.min.y),
        egui::pos2(rect.max.x - 8.0, rect.max.y),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let mut over_buttons = false;
    if busy {
        child.add(egui::Spinner::new().size(16.0));
    } else {
        let menu = IconButton::new(icons::DOTS_THREE, t("common.more")).show(&mut child);
        over_buttons |= menu.hovered();
        egui::Popup::menu(&menu)
            .align(egui::RectAlign::BOTTOM_END)
            .show(|ui| {
                crate::components::menu_body(ui, |ui| {
                    to_top_item(ui, state, conv, pin, &mut actions);
                    // A group may reserve pinning to its owner and admins (`setTopicOnly`).
                    let may = state.may(conv, zalor_model::group_admin::Action::PinMessage);
                    let why = t("gadmin.err_permission");
                    let unpin = t("info.unpin");
                    if crate::components::menu::entry_if(ui, may, icons::PUSH_PIN, unpin, why)
                        .clicked()
                    {
                        actions.push(RowAction::Pin(PinAction::Unpin(pin.msg.clone())));
                        ui.close();
                    }
                });
            });
    }
    if let Some(n) = more.filter(|n| *n > 0) {
        let toggle = Button::text(&format!("+{n} {}", icons::CARET_DOWN))
            .show(&mut child)
            .on_hover_text(t("pin.show_all"));
        over_buttons |= toggle.hovered();
        if toggle.clicked() {
            actions.push(RowAction::Expand);
        }
    }
    if response.clicked() && !over_buttons {
        actions.push(RowAction::Pin(PinAction::Open(pin.msg.clone())));
    }
    actions
}

/// "Pin to top", for a group's pin that is not the first.
fn to_top_item(
    ui: &mut Ui,
    state: &State,
    conv: &ConvId,
    pin: &PinnedMessage,
    actions: &mut Vec<RowAction>,
) {
    let movable = state
        .conversation(conv)
        .is_some_and(zalor_model::Conversation::is_group)
        && state
            .pins(conv)
            .and_then(|b| b.items().first())
            .is_some_and(|first| first.msg != pin.msg);
    let may = state.may(conv, zalor_model::group_admin::Action::PinMessage);
    if movable
        && crate::components::menu::entry_if(
            ui,
            may,
            icons::CARET_DOUBLE_UP,
            t("pin.to_top"),
            t("gadmin.err_permission"),
        )
        .clicked()
    {
        actions.push(RowAction::Pin(PinAction::ToTop(pin.msg.clone())));
        ui.close();
    }
}

/// The chat icon, "Message" and the sender, picture and preview line of a pin row at `rect`,
/// leaving `buttons` points on the right.
fn paint_pin_text(
    ui: &Ui,
    painter: &egui::Painter,
    state: &State,
    pin: &PinnedMessage,
    rect: Rect,
    buttons: f32,
) {
    let p = theme::palette(ui);
    let picture = pin
        .picture
        .as_ref()
        .filter(|_| ui.is_rect_visible(rect))
        .and_then(|pic| crate::media::thumb_texture(ui, state, &pic.thumb));
    let tile = Rect::from_center_size(
        egui::pos2(rect.min.x + 25.5, rect.center().y),
        vec2(24.0, 24.0),
    );
    painter.text(
        tile.center(),
        Align2::CENTER_CENTER,
        icons::CHAT_CIRCLE_TEXT,
        theme::regular(size::ICON),
        p.primary,
    );
    let text_left = rect.min.x + 44.0;
    let text_width = (rect.max.x - buttons - text_left).max(40.0);
    let heading = painter.layout_no_wrap(
        t("pin.message").to_owned(),
        theme::semibold(text::BODY),
        p.text,
    );
    let sender = sender_name(state, pin);
    let text = egui::TextFormat {
        font_id: theme::regular(text::BODY),
        color: p.text,
        valign: egui::Align::Center,
        ..egui::TextFormat::default()
    };
    let mut job = egui::text::LayoutJob::default();
    if !sender.is_empty() {
        let sender = format!("{}: ", crate::emoji_art::line_of(sender));
        crate::emoji_art::append_text(&mut job, &sender, 0.0, &text);
    }
    // With a picture the line is in two parts: the sender, then the picture and the rest.
    let before = picture.as_ref().map(|_| {
        let mut before = std::mem::take(&mut job);
        before.wrap = egui::text::TextWrapping::truncate_at_width(text_width / 2.0);
        painter.layout_job(before)
    });
    let shift = before
        .as_ref()
        .map_or(0.0, |g| g.size().x + ROW_PICTURE + space::XS);
    // A link shows its icon and "Link · address", other types the icon the chat list uses.
    let (icon, body) = crate::chat_list::preview_parts(&pin.preview);
    if let Some(icon) = icon {
        job.append(
            icon,
            0.0,
            egui::TextFormat {
                font_id: crate::theme::regular(text::BODY),
                ..text.clone()
            },
        );
        job.append(" ", 0.0, text.clone());
    }
    let body = if icon == Some(icons::LINK) {
        format!("{} · {body}", t("pin.link"))
    } else {
        body
    };
    crate::emoji_art::append_text(&mut job, crate::emoji_art::line_of(&body), 0.0, &text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((text_width - shift).max(1.0));
    let line = painter.layout_job(job);
    let top = rect.center().y - (heading.size().y + line.size().y + 2.0) / 2.0;
    let below = top + heading.size().y + 2.0;
    painter.galley(egui::pos2(text_left, top), heading, Color32::PLACEHOLDER);
    if let (Some(texture), Some(before)) = (picture, before) {
        crate::emoji_art::paint_galley(painter, egui::pos2(text_left, below), &before, p.text);
        let at = egui::pos2(
            text_left + before.size().x,
            below + (line.size().y - ROW_PICTURE) / 2.0,
        );
        let square = Rect::from_min_size(at, vec2(ROW_PICTURE, ROW_PICTURE));
        paint_cover(ui, &texture, square, 2.0);
    }
    crate::emoji_art::paint_galley(painter, egui::pos2(text_left + shift, below), &line, p.text);
}

/// The icon, question or text, and creator of a pinned poll or note.
fn paint_topic_text(
    ui: &Ui,
    painter: &egui::Painter,
    state: &State,
    conv: &ConvId,
    pin: &PinnedMessage,
    rect: Rect,
    buttons: f32,
) {
    let p = theme::palette(ui);
    let poll = topic_pin(&pin.msg).and_then(|(_, poll)| poll);
    let kind = t(if poll.is_some() {
        "parts.poll"
    } else {
        "pin.note"
    });
    let icon = if poll.is_some() {
        icons::CHART_BAR
    } else {
        icons::CHAT_CIRCLE_TEXT
    };
    painter.text(
        egui::pos2(rect.min.x + 25.5, rect.center().y),
        Align2::CENTER_CENTER,
        icon,
        theme::regular(size::ICON),
        p.primary,
    );
    let text_left = rect.min.x + 44.0;
    let text_width = (rect.max.x - buttons - text_left).max(40.0);
    let line = |text: &str, font: egui::FontId| {
        let format = egui::TextFormat {
            font_id: font,
            color: p.text,
            ..egui::TextFormat::default()
        };
        let mut job = egui::text::LayoutJob::default();
        crate::emoji_art::append_text(&mut job, crate::emoji_art::line_of(text), 0.0, &format);
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        painter.layout_job(job)
    };
    let title = topic_title(state, conv, pin, poll).unwrap_or(kind);
    let creator = sender_name(state, pin);
    let by = if creator.is_empty() || creator == pin.sender.as_str() {
        kind.to_owned()
    } else {
        tf("pin.created_by", &[("name", creator)])
    };
    let heading = line(title, theme::semibold(text::BODY));
    let by = line(&by, theme::regular(text::BODY));
    let top = rect.center().y - (heading.size().y + by.size().y + 2.0) / 2.0;
    let below = top + heading.size().y + 2.0;
    crate::emoji_art::paint_galley(painter, egui::pos2(text_left, top), &heading, p.text);
    crate::emoji_art::paint_galley(painter, egui::pos2(text_left, below), &by, p.text);
}

/// The poll's question as the group's tools know it, else what the pin says.
fn topic_title<'a>(
    state: &'a State,
    conv: &ConvId,
    pin: &'a PinnedMessage,
    poll: Option<i64>,
) -> Option<&'a str> {
    poll.and_then(|id| state.group_tools().board(conv).and_then(|b| b.poll(id)))
        .map(|p| p.question.as_str())
        .or(Some(pin.preview.as_str()))
        .filter(|title| !title.is_empty())
}

/// The pin's sender as the model knows them, else as the pin names them.
fn sender_name<'a>(state: &'a State, pin: &'a PinnedMessage) -> &'a str {
    if pin.sender.as_str().is_empty() {
        return &pin.sender_name;
    }
    let known = state.display_name(&pin.sender);
    if known == pin.sender.as_str() && !pin.sender_name.is_empty() {
        &pin.sender_name
    } else {
        known
    }
}

/// The pinned message as the pin describes it, for a message that is not loaded (older than the
/// loaded history). Returns `true` when closed, which opening its picture also does.
pub fn show_preview(ctx: &egui::Context, state: &State, pin: &PinnedMessage) -> bool {
    let (opened, closed) = crate::modal::show(
        ctx,
        "zalor-pin-preview",
        t("pin.pinned_message"),
        400.0,
        true,
        |ui| {
            let p = theme::palette(ui);
            let mut opened = false;
            egui::Frame::new()
                .inner_margin(egui::Margin::same(pad::XL))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::S;
                    let sender = sender_name(state, pin);
                    if !sender.is_empty() {
                        crate::emoji_art::label(ui, sender, theme::semibold(text::BODY), p.text);
                    }
                    if let Some(picture) = &pin.picture {
                        opened = copy_picture(ui, state, picture);
                    }
                    crate::emoji_art::label(
                        ui,
                        &pin.preview,
                        theme::regular(text::SUBTITLE),
                        p.text,
                    );
                    let mut when = Vec::new();
                    if pin.ts.millis() > 0 {
                        when.push(tf("pin.sent", &[("time", &crate::time_fmt::clock(pin.ts))]));
                    }
                    if pin.pinned_at.millis() > 0 {
                        when.push(tf(
                            "pin.pinned_at",
                            &[("time", &crate::time_fmt::clock(pin.pinned_at))],
                        ));
                    }
                    if !when.is_empty() {
                        ui.label(
                            egui::RichText::new(when.join(" · "))
                                .font(theme::regular(text::CAPTION))
                                .color(p.text_secondary),
                        );
                    }
                    // A note is not a message of the chat.
                    if topic_pin(&pin.msg).is_none() {
                        ui.label(
                            egui::RichText::new(t("pin.not_loaded"))
                                .font(theme::regular(text::CAPTION))
                                .color(p.text_secondary),
                        );
                    }
                });
            opened
        },
    );
    closed || opened
}

/// The picture in the pin's copy. A tap opens it in the viewer; returns whether it did.
fn copy_picture(ui: &mut Ui, state: &State, picture: &PinPicture) -> bool {
    let sense = if picture.full.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), COPY_PICTURE), sense);
    // A picture from another site waits for a press first.
    let texture = crate::media::texture(ui, state, &picture.thumb);
    if crate::media::held_tile(ui, &picture.thumb, rect, CARD_RADIUS) {
        return false;
    }
    match texture {
        Some(texture) => {
            let size = texture.size_vec2();
            let scale = (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
            let fitted = Rect::from_center_size(rect.center(), size * scale);
            paint_cover(ui, &texture, fitted, f32::from(CARD_RADIUS));
        }
        None => crate::message_parts::placeholder(ui, rect, icons::IMAGE, CARD_RADIUS),
    }
    let Some(item) = viewer_item(picture) else {
        return false;
    };
    crate::components::named(&response, || t("common.photo").to_owned());
    let clicked = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked();
    if clicked {
        image_viewer::open(ui.ctx(), vec![item], 0);
    }
    clicked
}

/// What the viewer shows for a pin's picture; `None` when there is nothing larger to open.
fn viewer_item(picture: &PinPicture) -> Option<ViewerItem> {
    let url = picture.full.clone()?;
    Some(ViewerItem {
        name: file_name_of(&url, "jpg"),
        thumb_url: picture.thumb.clone(),
        origin: None,
        url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, Conversation, ConversationKind, Timestamp, UserId};

    fn pin(id: &str, text: &str) -> PinnedMessage {
        PinnedMessage {
            msg: MsgId::new(id),
            sender: UserId::new("an"),
            sender_name: "An".into(),
            preview: text.into(),
            ts: Timestamp(1_700_000_000_000),
            pinned_at: Timestamp(1_700_000_100_000),
            pinned_by: None,
            picture: None,
        }
    }

    fn state(pins: Vec<PinnedMessage>) -> (State, ConvId) {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let conv = ConvId::new("g:1");
        s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "G",
        )]));
        s.apply(ClientEvent::PinsLoaded {
            conv: conv.clone(),
            pins,
        });
        (s, conv)
    }

    #[test]
    fn banner_draws_collapsed_and_expanded_headless() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let (s, conv) = state(vec![pin("2", "newest"), pin("1", "older")]);
        let (empty, other) = state(Vec::new());
        assert!(PinBanner::has_pins(&s, &conv));
        assert!(!PinBanner::has_pins(&empty, &other));
        let mut banner = PinBanner::default();
        for t in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(t);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(banner.show(ui, &s, &conv).is_empty());
                assert!(banner.show(ui, &empty, &other).is_empty());
                banner.expanded = Some(conv.clone());
                assert!(banner.show(ui, &s, &conv).is_empty());
                banner.expanded = None;
                assert!(!show_preview(ui.ctx(), &s, &pin("1", "older")));
            });
            out.textures_delta.clear();
        }
        // The model does not know "an": the pin's own name is shown.
        assert_eq!(sender_name(&s, &pin("1", "x")), "An");
    }

    #[test]
    fn a_pinned_photo_asks_for_its_picture() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let picture = PinPicture {
            thumb: "https://photo.zdn.vn/t.jpg".into(),
            full: Some("https://photo.zdn.vn/o.jpg".into()),
        };
        let mut photo = pin("1", "[Photo]");
        photo.picture = Some(picture.clone());
        let (mut s, conv) = state(vec![photo.clone()]);
        let mut banner = PinBanner::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            banner.show(ui, &s, &conv);
            assert!(!show_preview(ui.ctx(), &s, &photo));
        });
        out.textures_delta.clear();
        assert!(!crate::media::after_frame(&ctx, &mut s).is_empty());
        let item = viewer_item(&picture).unwrap();
        assert_eq!(item.url, "https://photo.zdn.vn/o.jpg");
        assert_eq!(item.thumb_url, "https://photo.zdn.vn/t.jpg");
        let video = PinPicture {
            full: None,
            ..picture
        };
        assert!(viewer_item(&video).is_none());
    }

    #[test]
    fn a_pinned_poll_has_a_banner() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut poll = pin("x", "Lunch?");
        poll.msg = zalor_model::topic_pin_id(3, "9", Some(42));
        let (s, conv) = state(vec![poll.clone()]);
        assert_eq!(topic_title(&s, &conv, &poll, Some(42)), Some("Lunch?"));
        let mut banner = PinBanner::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(banner.show(ui, &s, &conv).is_empty());
        });
        out.textures_delta.clear();
        assert!(PinBanner::has_pins(&s, &conv));
    }

    #[test]
    fn clicking_the_banner_opens_the_newest_pin() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let (s, conv) = state(vec![pin("2", "newest"), pin("1", "older")]);
        let mut banner = PinBanner::default();
        let mut run = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| actions = banner.show(ui, &s, &conv));
            out.textures_delta.clear();
            actions
        };
        let at = egui::pos2(120.0, ROW_HEIGHT / 2.0);
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![egui::Event::PointerMoved(at)]);
        run(vec![press(true)]);
        assert_eq!(
            run(vec![press(false)]),
            vec![PinAction::Open(MsgId::new("2"))]
        );
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_pinned_message_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let pin = PinnedMessage {
            msg: zalor_model::MsgId::new("m1"),
            sender: zalor_model::UserId::new("2"),
            sender_name: crate::test_support::LONG.into(),
            preview: "Một tin nhắn được ghim, đủ dài để phải xuống dòng".into(),
            ts: zalor_model::Timestamp(1_700_000_000_000),
            pinned_at: zalor_model::Timestamp(0),
            pinned_by: None,
            picture: Some(zalor_model::PinPicture {
                thumb: "https://photo.zdn.vn/t.jpg".into(),
                full: None,
            }),
        };
        fits_a_finger("zalor-pin-preview", |ui| {
            show_preview(ui.ctx(), core.state(), &pin);
        });
    }
}
