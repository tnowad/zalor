//! What is inside a bubble, by kind of body.

use super::LogAction;
use super::file_card::paint_file_card;
use super::layout::RowLayout;
use super::layout::Visual;
use super::metrics::CAPTION_PAD_X;
use super::metrics::CAPTION_TOP;
use super::metrics::FILE_CARD_HEIGHT;
use super::metrics::NAME_GAP;
use super::metrics::PICTURE_RADIUS;
use super::metrics::RADIUS;
use super::metrics::TIME_GAP;
use super::paint::paint_ttl_mark;
use super::picture::paint_picture;
use super::text::open_links;
use super::text::paint_highlight;
use crate::group_tools::cards;
use crate::message_parts as parts;
use crate::message_parts::QUOTE_GAP;
use crate::message_parts::QUOTE_HEIGHT;
use crate::msg_select;
use crate::theme;
use crate::time_fmt;
use egui::Color32;
use egui::CornerRadius;
use egui::Pos2;
use egui::Rect;
use egui::Ui;
use egui::vec2;
use zalor_model::ConvId;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::SpecialChat;
use zalor_model::State;

/// A poll bubble's live widget in `rect`, in a child ui of its own.
pub(super) fn paint_live_poll(
    ui: &Ui,
    m: &Message,
    poll: &zalor_model::group_tools::Poll,
    rect: Rect,
    card: bool,
) -> Option<LogAction> {
    let mut child = Ui::new(
        ui.ctx().clone(),
        ui.scope_id().with(("poll", m.uid)),
        egui::UiBuilder::new()
            .layer_id(ui.layer_id())
            .max_rect(rect),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let id = poll.id;
    let action = if card {
        cards::poll_card(&mut child, poll, time_fmt::now())
    } else {
        cards::poll_widget(&mut child, poll, time_fmt::now())
    };
    action.map(|action| LogAction::Poll { poll: id, action })
}

/// "Show more" or "Show less" at `pos`; a click asks the log to (un)fold the message. Returns
/// the height taken.
fn paint_fold(ui: &Ui, uid: u64, layout: &RowLayout, pos: Pos2) -> f32 {
    let Some(fold) = &layout.fold else {
        return 0.0;
    };
    ui.painter().galley(pos, fold.clone(), Color32::PLACEHOLDER);
    let rect = Rect::from_min_size(pos, fold.size());
    // A finger's target grows downward only: above are the text's last line and its links. What
    // is below the bubble is registered later and takes its own taps.
    let height = crate::input_mode::target(ui.ctx(), rect.height());
    let click = ui
        .interact(
            Rect::from_min_size(pos, vec2(rect.width(), height)),
            ui.scope_id().with(("fold", uid)),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    click.widget_info(|| {
        egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, fold.text())
    });
    let color = theme::palette(ui).primary;
    crate::components::focus_ring(ui, &click, rect, egui::CornerRadius::ZERO, color);
    if click.clicked() {
        ui.data_mut(|d| d.insert_temp(fold_id(), uid));
        ui.ctx().request_repaint();
    }
    fold.size().y
}

/// Where a click on "Show more" leaves the message's row id for the log.
pub(super) fn fold_id() -> egui::Id {
    egui::Id::NULL.with("zalor-log-fold")
}

/// The sender name, quote, body (text with clickable links, a picture, a file or a card),
/// caption and time or retry line inside `bubble`.
#[expect(clippy::too_many_lines, reason = "one arm per kind of body")]
pub(super) fn paint_bubble_text(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    group: &[&Message],
    layout: &RowLayout,
    bubble: Rect,
    response: &egui::Response,
) -> Vec<LogAction> {
    let m = group[0];
    let painter = ui.painter();
    let pad = layout.pad;
    let mut actions = Vec::new();
    let mut y = bubble.min.y + pad.y;
    if !layout.sender_above
        && let Some(sender) = &layout.sender
    {
        crate::emoji_art::paint_galley(
            painter,
            Pos2::new(bubble.min.x + pad.x, y),
            sender,
            theme::palette(ui).text_secondary,
        );
        y += sender.size().y + NAME_GAP;
    }
    if let Some(u) = m.body.urgency()
        && (layout.visual == Visual::Text || layout.caption)
    {
        crate::urgency_ui::paint(ui, Pos2::new(bubble.min.x + pad.x.max(CAPTION_PAD_X), y), u);
        y += crate::urgency_ui::HEIGHT + crate::urgency_ui::GAP;
    }
    if layout.quote
        && let Some(quote) = parts::quote_of(&m.body)
    {
        let rect = Rect::from_min_size(
            Pos2::new(bubble.min.x + pad.x, y),
            vec2(bubble.width() - 2.0 * pad.x, QUOTE_HEIGHT),
        );
        parts::paint_quote(ui, state, quote, rect, m.outgoing);
        y += QUOTE_HEIGHT + QUOTE_GAP;
    }
    let body_pos = Pos2::new(bubble.min.x + pad.x, y);
    match layout.visual {
        Visual::Text => {
            msg_select::text_gestures(ui, m.uid, &layout.body, body_pos, response, &layout.links);
            paint_highlight(ui, &layout.body, body_pos, m.uid);
            painter.galley(body_pos, layout.body.clone(), Color32::PLACEHOLDER);
            crate::emoji_art::paint(painter, &layout.body, body_pos, theme::palette(ui).text);
            y += layout.body.size().y;
            open_links(ui, layout, body_pos, response);
            y += paint_fold(ui, m.uid, layout, Pos2::new(body_pos.x, y));
        }
        Visual::Picture { size, .. } => {
            let radius = if layout.caption {
                CornerRadius {
                    nw: RADIUS,
                    ne: RADIUS,
                    sw: 0,
                    se: 0,
                }
            } else {
                CornerRadius::same(PICTURE_RADIUS)
            };
            let rect = Rect::from_min_size(body_pos, size);
            actions.extend(paint_picture(ui, state, m, rect, radius, response));
            y += size.y;
        }
        Visual::Album { size } => {
            parts::paint_album(ui, state, group, Rect::from_min_size(body_pos, size), m.uid);
            y += size.y;
        }
        Visual::Video { size } => {
            let rect = Rect::from_min_size(body_pos, size);
            actions.extend(parts::paint_video(ui, state, m, rect, response));
            y += size.y;
        }
        Visual::File { size } => {
            let card = Rect::from_min_size(body_pos, vec2(size.x, FILE_CARD_HEIGHT));
            actions.extend(crate::voice_text_ui::paint(
                ui, state, conv, m, card, size.y,
            ));
            actions.extend(paint_file_card(
                ui,
                state,
                conv,
                m,
                card,
                response,
                state
                    .conversation(conv)
                    .is_some_and(|c| c.special == SpecialChat::MyCloud),
            ));
            y += size.y;
        }
        Visual::Card { size } => {
            let mut at = body_pos;
            if !layout.body.is_empty() {
                // The words sent with a link.
                paint_highlight(ui, &layout.body, at, m.uid);
                painter.galley(at, layout.body.clone(), Color32::PLACEHOLDER);
                crate::emoji_art::paint(painter, &layout.body, at, theme::palette(ui).text);
                open_links(ui, layout, at, response);
                at.y += layout.body.size().y;
                at.y += paint_fold(ui, m.uid, layout, at) + TIME_GAP;
                y = at.y;
            }
            let rect = Rect::from_min_size(at, size);
            if let Some(id) = layout.live_poll
                && let Some(poll) = state.group_tools().find_poll(id)
            {
                actions.extend(paint_live_poll(ui, m, poll, rect, false));
            } else if let Some(card) = &layout.card {
                parts::paint_card(ui, state, card, rect, response);
                if matches!(m.body, MessageBody::Location(_)) && response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        crate::place_ui::request(ui.ctx(), m.uid);
                    }
                }
                if let MessageBody::Link(l) = &m.body
                    && let Some(pack) = l.sticker_pack
                    && response.hovered()
                {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        actions.push(LogAction::ShowStickerPack(pack));
                    }
                }
            }
            y += size.y;
        }
        Visual::Notice | Visual::Hidden => {}
    }
    let mut meta_x = bubble.min.x + pad.x;
    if layout.caption {
        let pos = Pos2::new(bubble.min.x + CAPTION_PAD_X, y + CAPTION_TOP);
        paint_highlight(ui, &layout.body, pos, m.uid);
        painter.galley(pos, layout.body.clone(), Color32::PLACEHOLDER);
        crate::emoji_art::paint(painter, &layout.body, pos, theme::palette(ui).text);
        open_links(ui, layout, pos, response);
        y = pos.y + layout.body.size().y;
        meta_x = bubble.min.x + CAPTION_PAD_X;
    }
    if layout.framed
        && let Some(meta) = &layout.meta
    {
        let meta_pos = Pos2::new(meta_x, y + TIME_GAP);
        painter.galley(meta_pos, meta.clone(), Color32::PLACEHOLDER);
        paint_ttl_mark(ui, layout, m, meta_pos, meta.size().y);
    }
    actions
}
