//! The rows in view, the gestures that select and zoom, and the date scrubber.

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Datelike;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Key, Pos2, Rect, Response, Role,
    ScrollArea, Sense, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use zalor_model::State;
use zalor_model::gallery::{GalleryItem, GalleryKind};

use super::view::{self, HEADING, ItemKey, Layout, RowKind, ZOOMS};
use super::{Action, Cx, Gallery, GalleryPrefs, chat_name, date_text, kind_key, sender_name};
use crate::components::empty_state::EmptyState;
use crate::components::scroll::finger_scroll;
use crate::components::{focus_ring, menu_body};
use crate::i18n::{t, tf};
use crate::image_viewer::{Origin, ViewerItem};
use crate::tokens::{overlay, radius, size, space, text};
use crate::{icons, input_mode, media, theme, time_fmt};

/// The strip at the right that scrubs through the dates.
const SCRUBBER: f32 = 24.0;
/// The most pictures asked for that have not arrived: the rest wait their turn.
const WANTED: usize = 24;
const MEMORIES_HEIGHT: f32 = 148.0;
const MEMORY: f32 = 96.0;
const GAP: f32 = 2.0;
const LONG_PRESS: f64 = 0.5;
/// How far a press moves before it is a drag.
const SLOP: f32 = 8.0;
/// The pictures the viewer gets on each side of the one opened.
const AROUND: usize = 100;

#[derive(Clone, Copy)]
struct Press {
    pos: Pos2,
    time: f64,
    index: usize,
    touch: bool,
}

struct Drag {
    anchor: usize,
    base: BTreeSet<ItemKey>,
}

#[derive(Default)]
pub(super) struct Grid {
    layout: Layout,
    /// What [`Self::layout`] was made for.
    made: Option<(u32, usize, bool, bool)>,
    press: Option<Press>,
    drag: Option<Drag>,
    /// The press that dragged does not click as well.
    swallow: bool,
    /// Where a shift-click selects from.
    anchor: Option<usize>,
    offset: f32,
    jump: Option<f32>,
    scrubbing: bool,
    pinch: f32,
}

impl Grid {
    pub fn changed(&mut self) {
        self.made = None;
        self.press = None;
        self.drag = None;
        self.anchor = None;
    }

    pub fn scroll_to_top(&mut self) {
        self.jump = Some(0.0);
    }

    pub fn reset_gestures(&mut self) {
        self.press = None;
        self.drag = None;
        self.anchor = None;
    }
}

pub(super) fn show(
    page: &mut Gallery,
    ui: &mut Ui,
    state: &State,
    prefs: &mut GalleryPrefs,
    cx: Cx,
    out: &mut Vec<Action>,
) {
    let memories = !page.view.memories.is_empty() && !page.selecting;
    if page.view.items.is_empty() && !memories {
        if state.gallery().loading() {
            crate::components::loading::show(ui, Some(t("gal.loading")));
        } else {
            EmptyState::new(t("gal.empty"))
                .detail(t("gal.empty_detail"))
                .icon(icons::IMAGE)
                .show(ui);
        }
        return;
    }
    let area = ui.available_rect_before_wrap();
    let width = (area.width() - SCRUBBER).max(64.0);
    zoom(page, ui, prefs, area);
    let list = page.filter.is_list();
    let zoom_step = usize::from(prefs.zoom).min(ZOOMS.len() - 1);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a width in points"
    )]
    let made = (width as u32, zoom_step, list, memories);
    if page.grid.made != Some(made) {
        // The item at the top stays there across a zoom or a turned phone.
        let held = page
            .grid
            .layout
            .rows
            .get(page.grid.layout.row_at(page.grid.offset));
        let held = held.and_then(|r| match &r.kind {
            RowKind::Items(i) if page.grid.offset > 0.5 => Some(i.start),
            _ => None,
        });
        page.grid.layout = view::layout(
            &page.view.months,
            width,
            zoom_step,
            list,
            if memories { MEMORIES_HEIGHT } else { 0.0 },
        );
        if let Some(item) = held
            && page.grid.jump.is_none()
        {
            page.grid.jump = page
                .grid
                .layout
                .rows
                .iter()
                .find(|r| matches!(&r.kind, RowKind::Items(i) if i.contains(&item)))
                .map(|r| r.top);
        }
        page.grid.made = Some(made);
    }
    let layout = std::mem::take(&mut page.grid.layout);
    let body = Rect::from_min_size(area.min, vec2(width, area.height()));
    let mut scroll = ScrollArea::vertical()
        .id_salt("gallery-scroll")
        .auto_shrink(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    if let Some(offset) = page.grid.jump.take() {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    if page.grid.drag.is_some() {
        scroll = scroll.scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        });
    }
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    let scrolled = scroll.show_viewport(&mut child, |ui, seen| {
        ui.set_width(width);
        ui.set_height(layout.height);
        let origin = ui.min_rect().min;
        gestures(page, ui, &layout, origin);
        rows(page, ui, state, cx, &layout, seen, out);
    });
    finger_scroll(&child, &scrolled);
    page.grid.offset = scrolled.state.clamped_offset().y;
    let strip = Rect::from_min_max(pos2(body.max.x, area.min.y), area.max);
    scrubber(page, ui, &layout, strip, scrolled.inner_rect.height());
    page.grid.layout = layout;
    ui.advance_cursor_after_rect(area);
}

/// Draws the rows in view.
fn rows(
    page: &mut Gallery,
    ui: &mut Ui,
    state: &State,
    cx: Cx,
    layout: &view::Layout,
    seen: Rect,
    out: &mut Vec<Action>,
) {
    let list = page.filter.is_list();
    let (origin, width) = (ui.min_rect().min, ui.max_rect().width());
    let mut wanted = 0;
    for row in layout.rows.iter().skip(layout.row_at(seen.min.y)) {
        if row.top >= seen.max.y {
            break;
        }
        let rect = Rect::from_min_size(origin + vec2(0.0, row.top), vec2(width, row.height));
        match &row.kind {
            RowKind::Memories => memory_strip(page, ui, state, rect, out),
            RowKind::Heading(m) => heading(ui, &page.view.months[*m], rect),
            RowKind::Items(items) => {
                for (col, at) in items.clone().enumerate() {
                    #[expect(clippy::cast_precision_loss, reason = "a few columns")]
                    let cell = if list {
                        rect
                    } else {
                        Rect::from_min_size(
                            rect.min + vec2(col as f32 * layout.cell, 0.0),
                            Vec2::splat(layout.cell),
                        )
                    };
                    tile(page, ui, state, cx, at, cell, list, &mut wanted, out);
                }
            }
        }
    }
}

/// Pinch, or Ctrl and the wheel.
fn zoom(page: &mut Gallery, ui: &mut Ui, prefs: &mut GalleryPrefs, area: Rect) {
    let (delta, at) = ui.input(|i| (i.zoom_delta(), i.pointer.latest_pos()));
    if (delta - 1.0).abs() < f32::EPSILON || at.is_some_and(|p| !area.contains(p)) {
        return;
    }
    page.grid.pinch = if page.grid.pinch > 0.0 {
        page.grid.pinch * delta
    } else {
        delta
    };
    // A second finger ends a selecting drag.
    page.grid.press = None;
    page.grid.drag = None;
    let step = usize::from(prefs.zoom).min(ZOOMS.len() - 1);
    let next = if page.grid.pinch > 1.2 {
        (step + 1).min(ZOOMS.len() - 1)
    } else if page.grid.pinch < 0.83 {
        step.saturating_sub(1)
    } else {
        return;
    };
    page.grid.pinch = 0.0;
    prefs.zoom = u8::try_from(next).unwrap_or(0);
    ui.ctx().request_repaint();
}

/// A mouse drag across tiles, or a long press and drag, selects the range.
fn gestures(page: &mut Gallery, ui: &mut Ui, layout: &Layout, origin: Pos2) {
    let clip = ui.clip_rect();
    let (pressed, down, pos, time, modified) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.latest_pos(),
            i.time,
            i.modifiers.any(),
        )
    });
    if pressed {
        page.grid.swallow = false;
        page.grid.drag = None;
        page.grid.press = pos
            .filter(|p| clip.contains(*p) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id()))
            .and_then(|p| {
                let at = p - origin;
                layout.item_at(at.x, at.y).map(|index| Press {
                    pos: p,
                    time,
                    index,
                    touch: input_mode::is_touch(ui.ctx()),
                })
            });
    }
    if !down {
        page.grid.press = None;
        page.grid.drag = None;
        return;
    }
    let (Some(press), Some(pos)) = (page.grid.press, pos) else {
        return;
    };
    if page.grid.drag.is_none() {
        let moved = press.pos.distance(pos) > SLOP;
        let start = if press.touch {
            if moved {
                // A scroll, not a selection.
                page.grid.press = None;
                return;
            }
            let held = time - press.time;
            if held < LONG_PRESS {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(LONG_PRESS - held));
            }
            held >= LONG_PRESS
        } else {
            moved && !modified
        };
        if !start {
            return;
        }
        page.selecting = true;
        page.grid.drag = Some(Drag {
            anchor: press.index,
            base: page.selection.clone(),
        });
        page.grid.anchor = Some(press.index);
        page.grid.swallow = true;
    }
    let at = pos - origin;
    if let (Some(drag), Some(to)) = (&page.grid.drag, layout.item_near(at.x, at.y)) {
        let (from, to) = (drag.anchor.min(to), drag.anchor.max(to));
        let mut selection = drag.base.clone();
        selection.extend(
            page.view
                .items
                .iter()
                .skip(from)
                .take(to + 1 - from)
                .map(|i| view::key(i)),
        );
        page.selection = selection;
    }
    // At an edge the list moves under the pointer.
    let edge = 40.0;
    let push = if pos.y < clip.min.y + edge {
        10.0
    } else if pos.y > clip.max.y - edge {
        -10.0
    } else {
        0.0
    };
    if push != 0.0 {
        ui.scroll_with_delta(vec2(0.0, push));
        ui.ctx().request_repaint();
    }
}

fn month_name(month: &view::Month) -> String {
    const KEYS: [&str; 12] = [
        "gal.m1", "gal.m2", "gal.m3", "gal.m4", "gal.m5", "gal.m6", "gal.m7", "gal.m8", "gal.m9",
        "gal.m10", "gal.m11", "gal.m12",
    ];
    let key = KEYS
        .get(month.number.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("gal.m1");
    tf(
        "gal.month_label",
        &[("month", t(key)), ("year", &month.year.to_string())],
    )
}

fn heading(ui: &mut Ui, month: &view::Month, rect: Rect) {
    let p = theme::palette(ui);
    let words = month_name(month);
    ui.painter().text(
        rect.left_center() + vec2(space::L, 0.0),
        Align2::LEFT_CENTER,
        &words,
        theme::semibold(text::BODY),
        p.text,
    );
    crate::components::say(
        ui,
        Id::unique(("gallery-month", month.year, month.number)),
        rect,
        || words.clone(),
    );
    debug_assert!(rect.height() <= HEADING);
}

/// The picture of `item`, cropped to `rect`; `false` while there is none to show.
fn picture(ui: &Ui, state: &State, item: &GalleryItem, rect: Rect, wanted: &mut usize) -> bool {
    let url = match item.kind {
        GalleryKind::Photo => Some(item.thumb.as_deref().unwrap_or(&item.url)),
        GalleryKind::Video | GalleryKind::Link => item.thumb.as_deref(),
        GalleryKind::File | GalleryKind::Voice => None,
    };
    // Nothing is loaded from other sites here.
    let Some(url) = url.filter(|u| zalor_model::links::is_zalo_media(u)) else {
        return false;
    };
    if *wanted >= WANTED || media::failed(ui.ctx(), state, url) {
        return false;
    }
    let Some(texture) = media::thumb_texture(ui, state, url) else {
        *wanted += 1;
        return false;
    };
    let tex = texture.size_vec2();
    let scale = (rect.width() / tex.x).max(rect.height() / tex.y);
    let shown = vec2(rect.width() / scale / tex.x, rect.height() / scale / tex.y);
    let uv = Rect::from_center_size(pos2(0.5, 0.5), shown);
    ui.painter()
        .image(texture.id(), rect, uv, overlay::UNTINTED);
    true
}

fn glyph(kind: GalleryKind) -> &'static str {
    match kind {
        GalleryKind::Photo => icons::IMAGE,
        GalleryKind::Video => icons::VIDEO_CAMERA,
        GalleryKind::File => icons::FILE,
        GalleryKind::Link => icons::LINK,
        GalleryKind::Voice => icons::MICROPHONE,
    }
}

fn label(state: &State, item: &GalleryItem) -> String {
    let mut words = format!(
        "{}, {}, {}, {}",
        t(kind_key(item.kind)),
        sender_name(state, &item.sender),
        chat_name(state, &item.conv),
        date_text(item.ts)
    );
    if !item.name.trim().is_empty() && item.kind != GalleryKind::Photo {
        words = format!("{}, {words}", item.name.trim());
    }
    words
}

/// Words cut to `rows` lines of `width`.
fn lines(
    ui: &Ui,
    words: &str,
    size: f32,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(
        words.chars().take(200).collect(),
        FontId::proportional(size),
        color,
        width,
    );
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = true;
    ui.painter().layout_job(job)
}

/// A file, link or voice message as a line.
fn list_row(
    ui: &mut Ui,
    state: &State,
    item: &GalleryItem,
    rect: Rect,
    lit: bool,
    on: bool,
    wanted: &mut usize,
) {
    let p = theme::palette(ui);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if lit {
        let fill = if on { p.row_selected } else { p.row_hover };
        painter.rect_filled(rect, radius::CONTROL, fill);
    }
    let icon = Rect::from_min_size(rect.min + vec2(space::L, 7.0), Vec2::splat(40.0));
    painter.rect_filled(icon, radius::CONTROL, p.input_bg);
    if !picture(ui, state, item, icon, wanted) {
        painter.text(
            icon.center(),
            Align2::CENTER_CENTER,
            glyph(item.kind),
            FontId::proportional(size::ICON_LARGE),
            p.text_secondary,
        );
    }
    let left = icon.max.x + space::M;
    let width = (rect.max.x - left - 40.0).max(20.0);
    let title = if item.name.trim().is_empty() {
        t(kind_key(item.kind))
    } else {
        item.name.trim()
    };
    let title = lines(ui, title, text::BODY, p.text, width, 1);
    painter.galley(pos2(left, rect.min.y + 8.0), title, p.text);
    let detail = format!(
        "{} · {} · {}",
        sender_name(state, &item.sender),
        chat_name(state, &item.conv),
        date_text(item.ts)
    );
    let detail = lines(ui, &detail, text::CAPTION, p.text_secondary, width, 1);
    painter.galley(pos2(left, rect.min.y + 30.0), detail, p.text_secondary);
}

/// A tile of the picture grid.
fn square(ui: &mut Ui, state: &State, item: &GalleryItem, rect: Rect, wanted: &mut usize) {
    let p = theme::palette(ui);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, radius::SMALL, p.input_bg);
    let shown = picture(ui, state, item, rect, wanted);
    if !shown {
        painter.text(
            rect.center() - vec2(0.0, 8.0),
            Align2::CENTER_CENTER,
            glyph(item.kind),
            FontId::proportional(size::ICON_LARGE),
            p.text_secondary,
        );
        if !item.name.trim().is_empty() {
            let words = lines(
                ui,
                item.name.trim(),
                text::CAPTION,
                p.text_secondary,
                rect.width() - space::M,
                2,
            );
            let at = pos2(rect.min.x + space::S, rect.center().y + 8.0);
            painter.galley(at, words, p.text_secondary);
        }
    }
    if item.kind == GalleryKind::Video && shown {
        painter.circle_filled(rect.center(), 16.0, overlay::SHADE);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            icons::PLAY,
            FontId::proportional(size::ICON),
            overlay::FG,
        );
    }
}

/// The tick circle of a tile while selecting.
fn mark(ui: &Ui, rect: Rect, list: bool, on: bool) {
    let p = theme::palette(ui);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let center = if list {
        pos2(rect.max.x - 20.0, rect.center().y)
    } else {
        pos2(rect.max.x - 14.0, rect.min.y + 14.0)
    };
    let fill = if on {
        p.primary_fill
    } else {
        overlay::CONTROL_BG
    };
    painter.circle_filled(center, 10.0, fill);
    painter.circle_stroke(center, 10.0, (1.5, overlay::FG));
    if on {
        painter.text(
            center,
            Align2::CENTER_CENTER,
            icons::CHECK,
            FontId::proportional(size::ICON_SMALL),
            p.on_primary,
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(radius::SMALL),
            egui::Stroke::new(2.0, p.primary),
            egui::StrokeKind::Inside,
        );
    }
}

#[expect(clippy::too_many_arguments, reason = "one tile of the grid")]
fn tile(
    page: &mut Gallery,
    ui: &mut Ui,
    state: &State,
    cx: Cx,
    at: usize,
    cell: Rect,
    list: bool,
    wanted: &mut usize,
    out: &mut Vec<Action>,
) {
    let Some(item) = page.view.items.get(at).cloned() else {
        return;
    };
    let p = theme::palette(ui);
    let key = view::key(&item);
    let on = page.selection.contains(&key);
    let rect = cell.shrink(GAP / 2.0);
    let response = ui.interact(rect, Id::unique(("gallery-item", &key)), Sense::click());
    let name = label(state, &item);
    response.widget_info(|| {
        if page.selecting {
            WidgetInfo::selected(Role::CheckBox, true, on, &name)
        } else {
            WidgetInfo::labeled(Role::Button, true, &name)
        }
    });
    if list {
        list_row(ui, state, &item, rect, on || response.hovered(), on, wanted);
    } else {
        square(ui, state, &item, rect, wanted);
    }
    if page.selecting {
        mark(ui, rect, list, on);
    }
    focus_ring(ui, &response, rect, radius::SMALL, p.primary);
    if response.gained_focus() {
        crate::components::reveal(ui, &response);
    }
    menu(page, state, cx, &item, &response, out);
    if response.clicked() && !std::mem::take(&mut page.grid.swallow) {
        clicked(page, ui, state, at, &item, out);
    }
}

fn clicked(
    page: &mut Gallery,
    ui: &Ui,
    state: &State,
    at: usize,
    item: &Arc<GalleryItem>,
    out: &mut Vec<Action>,
) {
    let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
    let key = view::key(item);
    if shift && let Some(anchor) = page.grid.anchor {
        page.selecting = true;
        let (from, to) = (anchor.min(at), anchor.max(at));
        let range = page.view.items.iter().skip(from).take(to + 1 - from);
        page.selection.extend(range.map(|i| view::key(i)));
    } else if page.selecting || command || shift {
        page.selecting = true;
        if !page.selection.remove(&key) {
            page.selection.insert(key);
        }
        page.grid.anchor = Some(at);
    } else {
        open(page, state, at, item, out);
    }
}

/// Where a picture is from, when its message is loaded.
fn origin(state: &State, item: &GalleryItem) -> Option<Origin> {
    let message = state
        .messages(&item.conv)?
        .iter()
        .find(|m| m.server_id.as_ref() == Some(&item.msg))?;
    Some(Origin {
        conv: item.conv.clone(),
        uid: message.uid,
        msg: Some(item.msg.clone()),
        sender: sender_name(state, &item.sender),
        time: time_fmt::local_naive(item.ts)
            .map_or_else(String::new, |t| t.format("%H:%M %d/%m/%Y").to_string()),
    })
}

fn open(page: &Gallery, state: &State, at: usize, item: &GalleryItem, out: &mut Vec<Action>) {
    // The players learn a chat's "no saving" from the message: without it, show it there.
    let blocked = state.sharing_blocked(&item.conv);
    match item.kind {
        GalleryKind::Photo if !blocked || origin(state, item).is_some() => {
            let from = at.saturating_sub(AROUND);
            let mut shown = 0;
            let items: Vec<ViewerItem> = page
                .view
                .items
                .iter()
                .enumerate()
                .skip(from)
                .take(2 * AROUND + 1)
                .filter(|(_, i)| {
                    i.kind == GalleryKind::Photo && zalor_model::links::is_zalo_media(&i.url)
                })
                .filter_map(|(n, i)| {
                    let origin = origin(state, i);
                    if origin.is_none() && state.sharing_blocked(&i.conv) {
                        return None;
                    }
                    if n < at {
                        shown += 1;
                    }
                    let url = i.full.clone().unwrap_or_else(|| i.url.clone());
                    Some(ViewerItem {
                        name: super::file_name(i),
                        thumb_url: i.thumb.clone().unwrap_or_else(|| url.clone()),
                        url,
                        origin,
                    })
                })
                .collect();
            if zalor_model::links::is_zalo_media(&item.url) && !items.is_empty() {
                out.push(Action::View(items, shown));
            } else {
                out.push(Action::Jump(item.conv.clone(), item.msg.clone()));
            }
        }
        GalleryKind::Video if !blocked => {
            out.push(Action::Video(item.url.clone(), super::file_name(item)));
        }
        _ => out.push(Action::Jump(item.conv.clone(), item.msg.clone())),
    }
}

fn menu(
    page: &mut Gallery,
    state: &State,
    cx: Cx,
    item: &Arc<GalleryItem>,
    response: &Response,
    out: &mut Vec<Action>,
) {
    // A long press is the selecting gesture under a finger.
    if page.grid.drag.is_some() || input_mode::is_touch(&response.ctx) {
        return;
    }
    response.context_menu(|ui| {
        menu_body(ui, |ui| {
            if ui.button(t("gal.select")).clicked() {
                page.selecting = true;
                page.selection.insert(view::key(item));
                ui.close();
            }
            if ui.button(t("gal.show_in_chat")).clicked() {
                out.push(Action::Jump(item.conv.clone(), item.msg.clone()));
                ui.close();
            }
            if super::may_save(state, item) && ui.button(t("gal.save")).clicked() {
                out.push(Action::Save(super::saves(state, &[item])));
                ui.close();
            }
            if !state.sharing_blocked(&item.conv) && ui.button(t("chat.forward")).clicked() {
                let picks = vec![(item.conv.clone(), item.msg.clone())];
                page.dialog = Some(super::dialogs::Dialog::forward(picks));
                ui.close();
            }
            if cx.copies
                && item.kind != GalleryKind::Link
                && ui.button(t("gal.remove_copies")).clicked()
            {
                let urls = super::copies_of(&[item]);
                page.dialog = Some(super::dialogs::Dialog::RemoveCopies(urls));
                ui.close();
            }
            if ui.button(t("common.delete")).clicked() {
                let picks = vec![(item.conv.clone(), item.msg.clone())];
                page.dialog = Some(super::dialogs::Dialog::Delete(picks));
                ui.close();
            }
        });
    });
}

fn memory_strip(page: &mut Gallery, ui: &mut Ui, state: &State, rect: Rect, out: &mut Vec<Action>) {
    let p = theme::palette(ui);
    ui.painter().text(
        rect.min + vec2(space::L, 16.0),
        Align2::LEFT_CENTER,
        t("gal.memories"),
        theme::semibold(text::BODY),
        p.text,
    );
    let room = Rect::from_min_size(
        rect.min + vec2(space::L, 32.0),
        vec2(rect.width() - 2.0 * space::L, MEMORY + 8.0),
    );
    let memories = page.view.memories.clone();
    let mut child = ui.new_child(UiBuilder::new().max_rect(room));
    let scrolled = ScrollArea::horizontal()
        .id_salt("gallery-memories")
        .show(&mut child, |ui| {
            ui.horizontal(|ui| {
                let mut wanted = 0;
                for item in &memories {
                    let (tile, response) =
                        ui.allocate_exact_size(Vec2::splat(MEMORY), Sense::click());
                    let year = time_fmt::local_date(item.ts).map_or(0, |d| d.year());
                    let name = label(state, item);
                    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                    ui.painter().rect_filled(tile, radius::CARD, p.input_bg);
                    picture(ui, state, item, tile, &mut wanted);
                    let tag = Rect::from_min_max(pos2(tile.min.x, tile.max.y - 20.0), tile.max);
                    ui.painter().rect_filled(tag, 0.0, overlay::SHADE);
                    ui.painter().text(
                        tag.center(),
                        Align2::CENTER_CENTER,
                        year.to_string(),
                        FontId::proportional(text::CAPTION),
                        overlay::FG,
                    );
                    focus_ring(ui, &response, tile, radius::CARD, p.primary);
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        match origin(state, item) {
                            None if state.sharing_blocked(&item.conv) => {
                                out.push(Action::Jump(item.conv.clone(), item.msg.clone()));
                            }
                            origin => {
                                let url = item.full.clone().unwrap_or_else(|| item.url.clone());
                                if zalor_model::links::is_zalo_media(&url) {
                                    let shown = ViewerItem {
                                        name: super::file_name(item),
                                        thumb_url: item
                                            .thumb
                                            .clone()
                                            .unwrap_or_else(|| url.clone()),
                                        url,
                                        origin,
                                    };
                                    out.push(Action::View(vec![shown], 0));
                                }
                            }
                        }
                    }
                }
            });
        });
    finger_scroll(&child, &scrolled);
}

/// The date scrubber: drag it, or give it the keyboard and press up or down for the months.
fn scrubber(page: &mut Gallery, ui: &mut Ui, layout: &Layout, strip: Rect, view_height: f32) {
    let most = (layout.height - view_height).max(0.0);
    if most <= 0.0 || page.view.months.is_empty() {
        page.grid.scrubbing = false;
        return;
    }
    let p = theme::palette(ui);
    let id = Id::unique("gallery-scrubber");
    // Wider for a finger than it looks.
    let reach = input_mode::target(ui.ctx(), SCRUBBER);
    let hit = Rect::from_min_max(pos2(strip.max.x - reach, strip.min.y), strip.max);
    let response = ui.interact(hit, id, Sense::click_and_drag());
    let offset = page.grid.offset.min(most);
    let month = layout.month_at(&page.view.months, offset);
    let words = month.map_or_else(String::new, |m| month_name(&page.view.months[m]));
    response.widget_info(|| {
        WidgetInfo::slider(
            true,
            f64::from(offset / most * 100.0),
            format!("{}: {words}", t("gal.scrubber")),
        )
    });
    let thumb = 44.0_f32.min(strip.height());
    let track = (strip.height() - thumb).max(1.0);
    let mut to = None;
    if (response.dragged() || response.clicked())
        && let Some(at) = response.interact_pointer_pos()
    {
        to = Some(((at.y - strip.min.y - thumb / 2.0) / track).clamp(0.0, 1.0) * most);
    }
    if response.has_focus()
        && let Some(month) = month
    {
        ui.memory_mut(|m| {
            let filter = egui::EventFilter {
                vertical_arrows: true,
                ..Default::default()
            };
            m.set_focus_lock_filter(id, filter);
        });
        let (up, down) = ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
        if up {
            to = Some(layout.top_of_month(month.saturating_sub(1)));
        }
        if down {
            to = Some(layout.top_of_month((month + 1).min(page.view.months.len() - 1)));
        }
    }
    if let Some(to) = to {
        page.grid.jump = Some(to.min(most));
        ui.ctx().request_repaint();
    }
    page.grid.scrubbing = response.dragged();
    let top = strip.min.y + track * (offset / most);
    let bar = Rect::from_min_size(pos2(strip.center().x - 3.0, top), vec2(6.0, thumb));
    ui.painter().vline(
        strip.center().x,
        strip.y_range(),
        egui::Stroke::new(1.0, p.divider),
    );
    ui.painter().rect_filled(bar, radius::SMALL, p.primary_fill);
    focus_ring(ui, &response, bar.expand(3.0), radius::SMALL, p.primary);
    if (response.dragged() || response.has_focus() || response.hovered()) && !words.is_empty() {
        let galley = ui
            .painter()
            .layout_no_wrap(words, theme::semibold(text::SMALL), p.text);
        let size = galley.size() + vec2(space::L, space::M);
        let at = pos2(
            strip.min.x - size.x - space::S,
            (bar.center().y - size.y / 2.0).clamp(strip.min.y, strip.max.y - size.y),
        );
        let bubble = Rect::from_min_size(at, size);
        ui.painter().rect(
            bubble,
            radius::CARD,
            p.surface,
            egui::Stroke::new(1.0, p.divider),
            egui::StrokeKind::Inside,
        );
        ui.painter()
            .galley(bubble.center() - galley.size() / 2.0, galley, p.text);
    }
}
