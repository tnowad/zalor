//! Painting one row: avatar, bubble frame, what hangs under it, and its gestures.

use super::LogAction;
use super::blocks::live_poll_id;
use super::bubble::paint_bubble_text;
use super::bubble::paint_live_poll;
use super::header::paint_pill;
use super::hover::ReactButton;
use super::hover::hover_actions;
use super::hover::react_rect;
use super::hover::react_target;
use super::layout::RowLayout;
use super::layout::Visual;
use super::metrics::AVATAR;
use super::metrics::AVATAR_COLUMN;
use super::metrics::CHIP_HEIGHT;
use super::metrics::EDGE;
use super::metrics::MEDIA_TIME;
use super::metrics::NAME_GAP;
use super::metrics::NAME_LINE;
use super::metrics::PILL_MIN_WIDTH;
use super::metrics::RADIUS;
use super::metrics::SEPARATOR_MARGIN;
use super::metrics::STATUS_HEIGHT;
use super::metrics::TIME_LINE;
use super::metrics::pill_height;
use super::metrics::separator;
use super::notice::MORE_BLOCK;
use super::notice::MORE_HEIGHT;
use super::notice::NOTICE_AVATAR_HEIGHT;
use super::notice::POLL_CARD_GAP;
use super::notice::POLL_CARD_RADIUS;
use super::notice::POLL_LINK_GAP;
use super::notice::POLL_PILL_LEAD;
use super::notice::expand_id;
use super::notice::gap_id;
use super::notice::notice_avatar;
use super::notice::notice_avatar_url;
use super::notice::paint_poll_icon;
use super::notice::status_id;
use super::rows::RowSpec;
use super::rows::react_room;
use super::rows::status_top;
use crate::avatar;
use crate::group_tools::cards;
use crate::group_tools::cards::PollAction;
use crate::i18n::{t_dyn, tf};
use crate::input_mode;
use crate::log_extras as extras;
use crate::message_parts::QUOTE_GAP;
use crate::message_parts::QUOTE_HEIGHT;
use crate::msg_select;
use crate::reactions;
use crate::theme;
use crate::tokens::radius;
use crate::tokens::size;
use egui::Color32;
use egui::CornerRadius;
use egui::Pos2;
use egui::Rect;
use egui::Sense;
use egui::Stroke;
use egui::Ui;
use egui::Vec2;
use egui::emath::TSTransform;
use egui::vec2;
use zalor_model::ConvId;
use zalor_model::DeliveryStatus;
use zalor_model::Message;
use zalor_model::MessageBody;
use zalor_model::ReceiptLabel;
use zalor_model::State;

/// A bubble's fill with the reference's shadow: a faint halo and a 1 px line under it (and the
/// dark theme's inset ring).
pub(super) fn paint_bubble_frame(ui: &Ui, rect: Rect, fill: Color32, corner: u8) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let radius = CornerRadius::same(corner);
    painter.rect_filled(
        rect.expand(1.0),
        CornerRadius::same(corner + 1),
        p.bubble_halo,
    );
    painter.rect_filled(rect.translate(vec2(0.0, 1.0)), radius, p.bubble_shadow);
    painter.rect_filled(rect, radius, fill);
    if let Some(inset) = p.bubble_inset {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, inset),
            egui::StrokeKind::Inside,
        );
    }
}

/// Paints the row of `group[0]`; `group` is the row's message and, for an album, the rows its
/// grid shows.
#[expect(clippy::too_many_lines, reason = "every kind of row")]
#[expect(clippy::too_many_arguments, reason = "one row's paint inputs")]
pub(super) fn paint_row(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    group: &[&Message],
    spec: RowSpec,
    layout: &RowLayout,
    rect: Rect,
    buttons: &mut Vec<ReactButton>,
) -> Vec<LogAction> {
    let m = group[0];
    let p = theme::palette(ui);
    let painter = ui.painter();
    let mut y = rect.min.y;
    if let Some(sep) = &layout.separator {
        paint_pill(
            ui,
            sep,
            Pos2::new(rect.center().x, y + SEPARATOR_MARGIN + pill_height() / 2.0),
            pill_height(),
            PILL_MIN_WIDTH,
            p.day_pill,
        );
        let at = Rect::from_min_size(Pos2::new(rect.min.x, y), vec2(rect.width(), separator()));
        crate::components::say(ui, ui.scope_id().with(("day", m.uid)), at, || {
            sep.text().to_owned()
        });
        y += separator();
    }
    if layout.divider {
        extras::paint_divider(
            ui,
            Rect::from_min_size(
                Pos2::new(rect.min.x, y),
                vec2(rect.width(), extras::DIVIDER_HEIGHT),
            ),
        );
        let at = Rect::from_min_size(
            Pos2::new(rect.min.x, y),
            vec2(rect.width(), extras::DIVIDER_HEIGHT),
        );
        crate::components::say(ui, ui.scope_id().with(("unread", m.uid)), at, || {
            crate::i18n::t("chat.new_messages").to_owned()
        });
        y += extras::DIVIDER_HEIGHT;
    }
    if let Some(more) = &layout.more {
        // Folded poll notices: a white pill that shows them.
        let pill = Rect::from_center_size(
            Pos2::new(rect.center().x, y + MORE_HEIGHT / 2.0),
            vec2(more.size().x + 28.0, MORE_HEIGHT),
        );
        crate::chat_bg::backing(ui.ctx(), painter, pill, 16);
        painter.rect_filled(pill, CornerRadius::from(MORE_HEIGHT / 2.0), p.notice_bg);
        painter.galley(
            pill.center() - more.size() / 2.0,
            more.clone(),
            Color32::PLACEHOLDER,
        );
        // One the server has nothing for only says so.
        let clicked = layout.hole != Some(true) && {
            let button = ui
                .interact(
                    pill.expand2(vec2(
                        0.0,
                        (input_mode::target(ui.ctx(), MORE_HEIGHT) - MORE_HEIGHT) / 2.0,
                    )),
                    ui.scope_id().with(("more", m.uid)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            crate::components::named(&button, || more.text().to_owned());
            button.clicked()
        };
        if clicked {
            let clicked = if layout.hole.is_some() {
                gap_id()
            } else {
                expand_id()
            };
            ui.data_mut(|d| {
                d.get_temp_mut_or_default::<Vec<u64>>(clicked).push(m.uid);
            });
            ui.ctx().request_repaint();
        }
        y += MORE_BLOCK;
    }
    match layout.visual {
        Visual::Hidden => return Vec::new(),
        Visual::Notice => {
            let mut actions = Vec::new();
            let pill = Rect::from_center_size(
                Pos2::new(rect.center().x, y + layout.bubble.y / 2.0),
                layout.bubble,
            );
            crate::chat_bg::backing(ui.ctx(), painter, pill, 16);
            painter.rect_filled(
                pill,
                CornerRadius::same(if pill.height() <= NOTICE_AVATAR_HEIGHT + 0.5 {
                    18
                } else {
                    radius::PILL
                }),
                p.notice_bg,
            );
            crate::components::say(ui, ui.scope_id().with(("notice", m.uid)), pill, || {
                layout.body.text().to_owned()
            });
            let mut center = pill.center();
            if notice_avatar(state, m) {
                // The actor's avatar, with the text to its right.
                let at = Pos2::new(pill.min.x + 8.0 + 12.0, pill.center().y);
                avatar::Avatar::new(state.display_name(&m.sender), m.sender.as_str())
                    .url(notice_avatar_url(state, m))
                    .paint(ui, state, at, 24.0);
                center.x = pill.min.x + 40.0 + layout.body.size().x / 2.0;
            }
            if layout.poll_pill {
                paint_poll_icon(painter, Pos2::new(pill.min.x + 10.0, pill.center().y));
                center.x = pill.min.x + POLL_PILL_LEAD + layout.body.size().x / 2.0;
            }
            if layout.vanish_line {
                crate::widgets::thin_glyph(
                    painter,
                    Pos2::new(pill.min.x + 16.0, pill.center().y),
                    crate::vanish_ui::STOPWATCH,
                    16.0,
                    p.text_secondary,
                );
                center.x = pill.min.x + POLL_PILL_LEAD + layout.body.size().x / 2.0;
            }
            // A centred galley's rect is not anchored at its origin: place its centre, not its
            // top-left, on the pill's centre.
            let notice_at = center - layout.body.rect.center().to_vec2();
            painter.galley(notice_at, layout.body.clone(), Color32::PLACEHOLDER);
            crate::emoji_art::paint(painter, &layout.body, notice_at, p.text_secondary);
            if let Some(link) = &layout.ttl_link {
                let at = Rect::from_min_size(
                    Pos2::new(
                        pill.min.x + POLL_PILL_LEAD + layout.body.size().x + POLL_LINK_GAP,
                        pill.center().y - link.size().y / 2.0,
                    ),
                    link.size(),
                );
                painter.galley(at.min, link.clone(), Color32::PLACEHOLDER);
                let click = ui
                    .interact(
                        link_target(ui.ctx(), at),
                        ui.scope_id().with(("ttl-change", m.uid)),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                crate::components::named(&click, || link.text().to_owned());
                if click.clicked() {
                    crate::vanish_ui::request(ui.ctx(), conv);
                }
            }
            if let Some((link, poll)) = &layout.poll_link {
                let at = Rect::from_min_size(
                    Pos2::new(
                        pill.min.x + POLL_PILL_LEAD + layout.body.size().x + POLL_LINK_GAP,
                        pill.center().y - link.size().y / 2.0,
                    ),
                    link.size(),
                );
                painter.galley(at.min, link.clone(), Color32::PLACEHOLDER);
                let click = ui
                    .interact(
                        link_target(ui.ctx(), at),
                        ui.scope_id().with(("poll-view", m.uid)),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                crate::components::named(&click, || link.text().to_owned());
                if click.clicked() {
                    actions.push(LogAction::Poll {
                        poll: *poll,
                        action: PollAction::Details,
                    });
                }
            }
            if let Some((id, size)) = layout.poll_card
                && let Some(poll) = state.group_tools().find_poll(id)
            {
                let outer =
                    Rect::from_center_size(Pos2::ZERO, size + Vec2::splat(2.0 * cards::CARD_PAD));
                let outer = outer.translate(
                    Pos2::new(rect.center().x, pill.max.y + POLL_CARD_GAP).to_vec2()
                        + vec2(0.0, outer.height() / 2.0),
                );
                paint_bubble_frame(ui, outer, p.bubble_other, POLL_CARD_RADIUS);
                actions.extend(paint_live_poll(
                    ui,
                    m,
                    poll,
                    outer.shrink(cards::CARD_PAD),
                    true,
                ));
            }
            return actions;
        }
        _ => {}
    }

    let x = if layout.live_poll.is_some() || live_poll_id(&m.body).is_some() {
        // The poll's card stands in the middle of the log.
        rect.center().x - layout.bubble.x / 2.0
    } else if m.outgoing {
        rect.max.x - EDGE - layout.bubble.x
    } else {
        rect.min.x + EDGE + AVATAR_COLUMN
    };
    let admin = admin_role(state, conv, m).filter(|_| live_poll_id(&m.body).is_none());
    if spec.avatar {
        let center = Pos2::new(rect.min.x + EDGE + AVATAR / 2.0, y + AVATAR / 2.0);
        avatar::Avatar::new(state.display_name(&m.sender), m.sender.as_str())
            .url(
                state
                    .profile(&m.sender)
                    .and_then(|p| p.avatar_url.as_deref()),
            )
            .badge(admin.and_then(crate::group_admin::badge_of))
            .paint(ui, state, center, AVATAR);
    }
    if layout.sender_above
        && let Some(sender) = &layout.sender
    {
        let pill = Rect::from_min_size(Pos2::new(x, y), vec2(sender.size().x + 16.0, NAME_LINE));
        crate::chat_bg::backing(ui.ctx(), painter, pill, 10);
        painter.rect_filled(pill, CornerRadius::from(NAME_LINE / 2.0), p.notice_bg);
        crate::emoji_art::paint_galley(
            painter,
            Pos2::new(x + 8.0, pill.center().y - sender.size().y / 2.0),
            sender,
            p.text_secondary,
        );
        y += NAME_LINE + NAME_GAP;
    }

    let bubble = Rect::from_min_size(Pos2::new(x, y), layout.bubble);
    if layout.framed {
        let fill = if m.outgoing {
            p.bubble_own
        } else {
            p.bubble_other
        };
        paint_bubble_frame(
            ui,
            bubble,
            fill,
            if live_poll_id(&m.body).is_some() {
                POLL_CARD_RADIUS
            } else {
                RADIUS
            },
        );
    }
    if admin.is_some() {
        // `.card.admin`: a 1 px `--border-highlight` outline around the bubble or the media.
        painter.rect_stroke(
            bubble,
            CornerRadius::same(RADIUS),
            Stroke::new(1.0, p.admin_border),
            egui::StrokeKind::Outside,
        );
    }
    // Text bubbles also take drags (selecting text); the rest only clicks. A finger's drag
    // scrolls, except in the bubble "Select text" is on.
    let drag_selects = !msg_select::touch_input(ui.ctx())
        || msg_select::text_mode(ui.ctx()).is_some_and(|(_, uid)| uid == m.uid);
    let sense = if matches!(layout.visual, Visual::Text) && drag_selects {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    // Under the bubble, so only the row's free space beside it is left to this.
    // Under the pill above the row, which has its own click.
    let below_pill = if layout.more.is_some() {
        rect.with_min_y((rect.min.y + layout.above()).min(rect.max.y))
    } else {
        rect
    };
    // For the pointer only: the keyboard has the bubble.
    let beside = ui.interact(
        below_pill,
        ui.scope_id().with(("beside", m.uid)),
        Sense::CLICK,
    );
    if beside.clicked() {
        set_tapped(ui.ctx(), None);
    }
    let response = ui.interact(bubble, ui.scope_id().with(("bubble", m.uid)), sense);
    response.widget_info(|| {
        let words = crate::describe::message(state, conv, m, group.len());
        egui::WidgetInfo::labeled(egui::Role::ListItem, true, words)
    });
    if crate::focus_keys::arrived(ui.ctx(), response.id) {
        super::scroll::ask_reveal(ui, response.rect);
    }
    let mut actions = paint_bubble_text(ui, state, conv, group, layout, bubble, &response);
    actions.extend(paint_below(ui, state, m, spec, layout, bubble));
    crate::reaction_burst::note_row(ui, group.iter().map(|m| m.uid), bubble, react_rect(bubble));
    if msg_select::multi_active(ui.ctx()) {
        // Selection mode: the whole row toggles; no hover buttons or menu.
        msg_select::row_overlay(ui, m.uid, rect, bubble);
        return actions;
    }
    if response.clicked() && msg_select::touch_input(ui.ctx()) {
        set_tapped(ui.ctx(), Some(m.uid));
    }
    actions.extend(hover_actions(
        ui, state, conv, m, bubble, &response, buttons,
    ));
    // "Double click near a message to reply": beside the bubble, or in a text bubble off its
    // text (a double click on the text selects a word).
    let off_text = matches!(layout.visual, Visual::Text)
        && response.double_clicked()
        && response
            .interact_pointer_pos()
            .is_some_and(|p| !text_area(layout, bubble).contains(p));
    if (beside.double_clicked() || off_text)
        && m.server_id.is_some()
        && !matches!(m.body, MessageBody::Recalled)
        && crate::msg_menu::double_click_reply(ui.ctx())
    {
        actions.push(LogAction::Reply(m.uid));
    }
    actions
}

/// What takes the clicks of a notice's "View" or "Change" link.
fn link_target(ctx: &egui::Context, link: Rect) -> Rect {
    if input_mode::is_touch(ctx) {
        let side = Vec2::splat(size::TOUCH_TARGET);
        Rect::from_center_size(link.center(), link.size().max(side))
    } else {
        link.expand(4.0)
    }
}

pub(super) fn tapped_id() -> egui::Id {
    egui::Id::unique("zalor-tapped-bubble")
}

/// The bubble a finger last tapped, which shows its react button as a hovered one does.
pub(super) fn tapped(ctx: &egui::Context) -> Option<u64> {
    ctx.data(|d| d.get_temp::<Option<u64>>(tapped_id()))
        .flatten()
}

pub(super) fn set_tapped(ctx: &egui::Context, uid: Option<u64>) {
    ctx.data_mut(|d| d.insert_temp(tapped_id(), uid));
}

/// Where a text bubble's words are painted: under the sender name and the quote.
pub(super) fn text_area(layout: &RowLayout, bubble: Rect) -> Rect {
    let mut y = bubble.min.y + layout.pad.y;
    if !layout.sender_above
        && let Some(sender) = &layout.sender
    {
        y += sender.size().y + NAME_GAP;
    }
    if layout.quote {
        y += QUOTE_HEIGHT + QUOTE_GAP;
    }
    Rect::from_min_size(
        Pos2::new(bubble.min.x + layout.pad.x, y),
        layout.body.size(),
    )
}

/// The role of `m`'s sender when `conv` highlights the owner's and admins' messages
/// (`signAdminMsg`) and the sender is one of them; `None` otherwise. The official log then
/// outlines the bubble and puts the role's key on the avatar (`groupKey creator` / `admin`).
pub(super) fn admin_role(
    state: &State,
    conv: &ConvId,
    m: &Message,
) -> Option<zalor_model::group_admin::Role> {
    if !state.group_settings(conv).sign_admin_msg {
        return None;
    }
    let role = state.role_of(conv, &m.sender);
    role.is_admin().then_some(role)
}

/// The countdown circle of a disappearing message, in the room its time keeps before it
/// ([`TTL_MARK_PAD`]); hovering it says how long is left.
pub(super) fn paint_ttl_mark(
    ui: &Ui,
    layout: &RowLayout,
    m: &Message,
    meta_pos: Pos2,
    meta_height: f32,
) {
    let Some((room, ttl)) = layout.ttl_mark else {
        return;
    };
    let size = (room - 3.0).clamp(6.0, TIME_LINE - 6.0);
    let rect = Rect::from_min_size(
        Pos2::new(meta_pos.x + 1.0, meta_pos.y + (meta_height - size) / 2.0),
        Vec2::splat(size),
    );
    crate::vanish_ui::countdown_mark(
        ui,
        ui.scope_id().with(("ttl-mark", m.uid)),
        rect,
        ttl,
        m.ts,
        theme::palette(ui).time_text,
    );
}

/// The click target of a failed message's "Failed" pill at `rect`: a click sends it again.
pub(super) fn retry_target(ui: &Ui, m: &Message, rect: Rect) -> Option<LogAction> {
    let (DeliveryStatus::Failed { reason }, Some(local_id)) = (&m.status, m.local_id) else {
        return None;
    };
    let retry = ui
        .interact(rect, ui.scope_id().with(("retry", m.uid)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tf("msg.not_sent_tip", &[("reason", t_dyn(reason))]));
    crate::components::named(&retry, || {
        tf("msg.not_sent_tip", &[("reason", t_dyn(reason))])
    });
    retry.clicked().then_some(LogAction::Retry(local_id))
}

/// The reaction chip under `bubble`; whether it was clicked.
fn paint_reactions(ui: &Ui, state: &State, m: &Message, spec: RowSpec, bubble: Rect) -> bool {
    let right = if spec.touch {
        react_target(ui.ctx(), bubble, true).min.x - 2.0
    } else {
        react_rect(bubble).min.x - 4.0
    };
    let start = ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx());
    let chip = reactions::paint_chip(
        ui,
        state,
        ui.scope_id().with(("reactions", m.uid)),
        &m.reactions,
        right,
        bubble.max.y,
        CHIP_HEIGHT,
    );
    let scale = crate::reaction_burst::chip_scale(ui.ctx(), m.uid);
    if (scale - 1.0).abs() > f32::EPSILON {
        // About its right end, towards the react button.
        let pivot = Pos2::new(right, bubble.max.y).to_vec2();
        let about = TSTransform::new(pivot * (1.0 - scale), scale);
        ui.ctx().graphics_mut(|g| {
            let list = g.entry(ui.layer_id());
            let end = list.next_idx();
            list.transform_range(start, end, about);
        });
    }
    chip.is_some_and(|chip| chip.clicked())
}

/// Under the bubble: the reaction chip left of the react button's place on the bottom edge, the
/// send time row of media, and the delivery-status pill.
pub(super) fn paint_below(
    ui: &Ui,
    state: &State,
    m: &Message,
    spec: RowSpec,
    layout: &RowLayout,
    bubble: Rect,
) -> Vec<LogAction> {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let mut actions = Vec::new();
    if layout.reactions.is_some() && paint_reactions(ui, state, m, spec, bubble) {
        actions.push(LogAction::ShowReactions(m.uid));
    }
    let media_meta = layout.meta.as_ref().filter(|_| !layout.framed);
    if let Some(label) = layout.receipt {
        // The right edge of the bubble: the pill (6 px left and 8 px right of the label), or
        // for a read message the readers' avatars alone.
        let row = Rect::from_min_size(
            Pos2::new(bubble.min.x, bubble.max.y + status_top(m, spec)),
            vec2(bubble.width(), STATUS_HEIGHT),
        );
        let hit = if let Some(status) = &layout.status {
            let size = vec2(status.size().x + 14.0, STATUS_HEIGHT);
            let pill = Rect::from_min_size(Pos2::new(row.max.x - size.x, row.min.y), size);
            let fill = if label == ReceiptLabel::Failed {
                p.error
            } else {
                p.day_pill
            };
            crate::chat_bg::backing(ui.ctx(), painter, pill, 11);
            painter.rect_filled(pill, CornerRadius::from(STATUS_HEIGHT / 2.0), fill);
            painter.galley(
                Pos2::new(pill.min.x + 6.0, pill.center().y - status.size().y / 2.0),
                status.clone(),
                Color32::PLACEHOLDER,
            );
            pill
        } else {
            crate::presence::paint_seen_avatars(ui, state, m, row)
        };
        if hit.width() > 0.0 {
            ui.data_mut(|d| d.insert_temp(status_id(), hit));
        }
        // For a finger, 44 pt from the pill down (the newest row has the room under it).
        let hit = if spec.touch && hit.width() > 0.0 {
            Rect::from_min_max(
                Pos2::new(hit.min.x.min(hit.max.x - size::TOUCH_TARGET), hit.min.y),
                Pos2::new(hit.max.x, hit.min.y + size::TOUCH_TARGET),
            )
        } else {
            hit
        };
        if label == ReceiptLabel::Failed {
            actions.extend(retry_target(ui, m, hit));
        } else if hit.width() > 0.0 {
            let click = ui
                .interact(
                    hit,
                    ui.scope_id().with(("seen-pill", m.uid)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            crate::components::named(&click, || {
                let status = layout.status.as_ref().map(|s| s.text().to_owned());
                status.unwrap_or_else(|| crate::i18n::t("receipt.seen_by").to_owned())
            });
            if click.clicked() {
                actions.push(LogAction::ShowSeen(m.uid));
            }
        }
        if let Some(meta) = media_meta {
            let pos = Pos2::new(bubble.min.x, row.center().y - meta.size().y / 2.0);
            paint_media_time(ui, pos, meta);
            paint_ttl_mark(ui, layout, m, pos, meta.size().y);
        }
        return actions;
    }
    if let Some(meta) = media_meta {
        let top = bubble.max.y + react_room(m, spec, true);
        let x = if m.outgoing {
            bubble.max.x - meta.size().x
        } else {
            bubble.min.x
        };
        let pos = Pos2::new(x, top + (MEDIA_TIME - meta.size().y) / 2.0);
        paint_media_time(ui, pos, meta);
        paint_ttl_mark(ui, layout, m, pos, meta.size().y);
    }
    actions
}

/// The send time under a picture, which is written straight on the chat background.
fn paint_media_time(ui: &Ui, pos: Pos2, meta: &std::sync::Arc<egui::Galley>) {
    let under = Rect::from_min_size(pos, meta.size()).expand2(vec2(4.0, 1.0));
    crate::chat_bg::backing(ui.ctx(), ui.painter(), under, 6);
    ui.painter().galley(pos, meta.clone(), Color32::PLACEHOLDER);
}
