//! The block above the first row: loading, the start of a chat and a group's intro.

use super::metrics::EDGE;
use super::metrics::HEADER;
use super::metrics::INTRO_AVATAR;
use super::metrics::INTRO_CELLS;
use super::metrics::INTRO_FIRST_ROW;
use super::metrics::INTRO_HEIGHT;
use crate::avatar;
use crate::i18n::t;
use crate::theme;
use crate::tokens::text;
use egui::Align;
use egui::Align2;
use egui::Color32;
use egui::CornerRadius;
use egui::Galley;
use egui::Pos2;
use egui::Rect;
use egui::Stroke;
use egui::Ui;
use egui::text::LayoutJob;
use egui::vec2;
use std::sync::Arc;
use zalor_model::ConvId;
use zalor_model::MessageWindow;
use zalor_model::State;

/// Whether the top of the log is the group intro: a group whose history starts on screen.
pub(super) fn has_intro(window: &MessageWindow, group: bool) -> bool {
    group && !window.has_older() && !window.is_loading_older() && window.notice().is_none()
}

pub(super) fn header_height(window: &MessageWindow, group: bool) -> f32 {
    if has_intro(window, group) {
        INTRO_HEIGHT
    } else {
        HEADER
    }
}

pub(super) fn paint_header(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    window: &MessageWindow,
    rect: Rect,
) {
    let group = state
        .conversation(conv)
        .filter(|c| c.is_group())
        .map(|c| (c.name.clone(), c.kind.clone()));
    if let Some((name, kind)) = group
        && has_intro(window, true)
    {
        paint_intro(ui, state, conv, &name, &kind, rect);
        return;
    }
    let notice = window.notice().map(crate::system_line::message);
    let text = if let Some(notice) = &notice {
        notice
    } else if window.is_loading_older() {
        t("conv.loading_older")
    } else if window.has_older() {
        ""
    } else {
        t("conv.beginning")
    };
    if !text.is_empty() {
        let painter = ui.painter();
        let color = theme::palette(ui).text_secondary;
        // A notice is longer than a narrow pane is wide.
        let mut job = LayoutJob::simple(
            text.to_owned(),
            theme::regular(text::CAPTION),
            color,
            (rect.width() - 2.0 * EDGE).max(1.0),
        );
        job.halign = Align::Center;
        let galley = painter.layout_job(job);
        let at = Rect::from_center_size(rect.center(), galley.size());
        crate::chat_bg::backing(ui.ctx(), painter, at.expand2(vec2(8.0, 3.0)), 8);
        painter.galley(
            Pos2::new(at.center().x, at.min.y),
            galley,
            Color32::PLACEHOLDER,
        );
    }
}

/// The group's name and up to seven member avatars in two rows of four, the last cell being
/// "+N" when there are more members than cells.
pub(super) fn paint_intro(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    name: &str,
    kind: &zalor_model::ConversationKind,
    rect: Rect,
) {
    let p = theme::palette(ui);
    let total = match kind {
        zalor_model::ConversationKind::Group { member_count } => *member_count as usize,
        zalor_model::ConversationKind::Direct { .. } => 0,
    };
    crate::chat_bg::backing(ui.ctx(), ui.painter(), rect.shrink2(vec2(EDGE, 4.0)), 12);
    paint_intro_name(ui, name, rect);
    // Who to show: the loaded member list, else the first members the chat list carries.
    let people: Vec<(String, String, Option<String>)> =
        if let Some(members) = state.composer().members(conv) {
            members
                .members
                .iter()
                .take(INTRO_CELLS)
                .map(|u| {
                    (
                        state.display_name(u).to_owned(),
                        u.as_str().to_owned(),
                        state.profile(u).and_then(|p| p.avatar_url.clone()),
                    )
                })
                .collect()
        } else {
            state
                .conversation(conv)
                .map(|c| {
                    c.top_members
                        .iter()
                        .map(|m| {
                            (
                                m.name.clone(),
                                m.user_id.as_str().to_owned(),
                                m.avatar_url.clone(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
    let shown = if total > INTRO_CELLS || total == 0 {
        people.len().min(INTRO_CELLS - 1)
    } else {
        people.len().min(INTRO_CELLS)
    };
    let more = total.saturating_sub(shown);
    let cells = shown + usize::from(more > 0 && shown < INTRO_CELLS);
    let pitch = 70.0;
    for i in 0..cells {
        let (row, col) = (i / 4, i % 4);
        #[expect(clippy::cast_precision_loss, reason = "four columns")]
        let center = Pos2::new(
            rect.center().x + (col as f32 - 1.5) * pitch,
            rect.min.y + INTRO_FIRST_ROW + row as f32 * 71.0,
        );
        if let Some((name, id, url)) = people.get(i).filter(|_| i < shown) {
            avatar::Avatar::new(name, id).url(url.as_deref()).paint(
                ui,
                state,
                center,
                INTRO_AVATAR,
            );
        } else {
            ui.painter()
                .circle_filled(center, INTRO_AVATAR / 2.0, p.input_bg);
            ui.painter().circle_stroke(
                center,
                INTRO_AVATAR / 2.0 - 0.5,
                Stroke::new(1.0, p.divider),
            );
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                format!("+{more}"),
                theme::regular(text::DISPLAY),
                p.text_secondary,
            );
        }
    }
}

/// The intro's group name, centred above the avatars: one line, or two when the log is too
/// narrow for it, the second ending in "…" when even that is not enough. The block's height is
/// the same either way, so the rows under it never move.
fn paint_intro_name(ui: &Ui, name: &str, rect: Rect) {
    let p = theme::palette(ui);
    let mut job = crate::emoji_art::single_line(name, theme::semibold(text::LARGE), p.text);
    job.wrap.max_width = rect.width() - 2.0 * EDGE;
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = false;
    job.halign = egui::Align::Center;
    let galley = ui.painter().layout_job(job);
    // One line is centred 26 points down; two fill the room above the first avatars.
    let room = INTRO_FIRST_ROW - INTRO_AVATAR / 2.0;
    let top = (26.0 - galley.size().y / 2.0).min(room - galley.size().y);
    crate::emoji_art::paint_galley(
        ui.painter(),
        Pos2::new(rect.center().x, rect.min.y + top.max(0.0)),
        &galley,
        p.text,
    );
}

/// A pill `height` tall and at least `min_width` wide, centred on `center`.
pub(super) fn paint_pill(
    ui: &Ui,
    galley: &Arc<Galley>,
    center: Pos2,
    height: f32,
    min_width: f32,
    fill: Color32,
) -> Rect {
    let size = vec2((galley.size().x + 2.0 * 10.0).max(min_width), height);
    // The translucent fill, pre-blended over the page: a translucent shape would come out with
    // a darker line along its top and bottom edge. On whole pixels.
    let fill = theme::palette(ui).page_bg.blend(fill);
    let ppp = ui.pixels_per_point();
    let min = Rect::from_center_size(center, size).min;
    let pill = Rect::from_min_size(
        Pos2::new((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp),
        size,
    );
    ui.painter()
        .rect_filled(pill, CornerRadius::from(height / 2.0), fill);
    ui.painter().galley(
        pill.center() - galley.size() / 2.0,
        galley.clone(),
        Color32::PLACEHOLDER,
    );
    pill
}
