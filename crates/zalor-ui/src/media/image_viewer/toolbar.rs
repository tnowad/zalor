//! The viewer's footer, menu and touch input.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;
use crate::tokens::overlay;
use crate::tokens::{radius, text};

/// One button of the footer.
pub(super) struct Tool {
    pub(super) icon: &'static str,
    pub(super) hint: &'static str,
    pub(super) salt: &'static str,
    /// Drawn lit (the photo list toggle while the list shows).
    on: bool,
}

pub(super) const fn tool(icon: &'static str, hint: &'static str, salt: &'static str) -> Tool {
    Tool {
        icon,
        hint,
        salt,
        on: false,
    }
}

/// The footer's groups, as the PC lays them out: forward and download; rotate; zoom; the photo
/// list toggle and "more".
pub(super) fn footer_groups(multi: bool, strip_on: bool, has_origin: bool) -> Vec<Vec<Tool>> {
    let mut groups = Vec::new();
    let mut share = Vec::new();
    if has_origin {
        share.push(tool(
            crate::log_extras::icons::ARROW_BEND_UP_RIGHT,
            t("viewer.forward"),
            "forward",
        ));
    }
    share.push(tool(
        icons::DOWNLOAD_SIMPLE,
        t("viewer.download"),
        "download",
    ));
    groups.push(share);
    groups.push(vec![
        tool(
            xicons::ARROW_COUNTER_CLOCKWISE,
            t("viewer.rotate_left"),
            "rotate-left",
        ),
        tool(
            icons::ARROW_CLOCKWISE,
            t("viewer.rotate_right"),
            "rotate-right",
        ),
    ]);
    groups.push(vec![
        tool(
            icons::MAGNIFYING_GLASS_MINUS,
            t("viewer.zoom_out"),
            "zoom-out",
        ),
        tool(icons::MAGNIFYING_GLASS_PLUS, t("viewer.zoom_in"), "zoom-in"),
        tool(
            icons::ARROWS_OUT_SIMPLE,
            t("viewer.original_size"),
            "original",
        ),
    ]);
    let mut other = Vec::new();
    if multi {
        other.push(Tool {
            icon: icons::SIDEBAR_SIMPLE,
            hint: if strip_on {
                t("viewer.hide_list")
            } else {
                t("viewer.show_list")
            },
            salt: "strip",
            on: strip_on,
        });
    }
    other.push(tool(icons::DOTS_THREE, t("viewer.more"), "more"));
    groups.push(other);
    groups
}

/// A round button on the dark backdrop that can be lit.
fn lit_button(ui: &Ui, rect: Rect, tool: &Tool) -> bool {
    let response = ui
        .interact(rect, id().with(tool.salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tool.hint);
    crate::components::named_choice(&response, tool.on, || tool.hint.to_owned());
    let fill = match (response.hovered(), tool.on) {
        (true, _) => overlay::FILL_HOVER,
        (false, true) => overlay::FILL_STRONG,
        (false, false) => overlay::FILL,
    };
    ui.painter()
        .circle_filled(rect.center(), rect.width() / 2.0, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        tool.icon,
        crate::theme::regular(text::LARGE),
        overlay::FG,
    );
    response.clicked()
}

/// How a footer is spaced: between the buttons of a group, and between groups.
const GAPS: [(f32, f32); 2] = [(8.0, 28.0), (4.0, 10.0)];

fn footer_width(groups: &[Vec<Tool>], size: f32, (gap, group_gap): (f32, f32)) -> f32 {
    let count: usize = groups.iter().map(Vec::len).sum();
    let inner_gaps: usize = groups.iter().map(|g| g.len().saturating_sub(1)).sum();
    small(count) * size
        + small(inner_gaps) * gap
        + small(groups.len().saturating_sub(1)) * group_gap
}

/// The buttons that leave the footer for the "more" menu, first to last, when the window is too
/// narrow. A finger pinches, so the zoom buttons go first.
const OVERFLOW: [&str; 7] = [
    "original",
    "zoom-out",
    "zoom-in",
    "rotate-left",
    "rotate-right",
    "strip",
    "forward",
];

/// Makes `groups` of buttons `size` wide fit in `width`: tighter spacing, then moving buttons
/// out. Returns the spacing and the buttons moved out.
pub(super) fn fit_footer(
    groups: &mut Vec<Vec<Tool>>,
    size: f32,
    width: f32,
) -> ((f32, f32), Vec<Tool>) {
    let room = width - 16.0;
    let mut moved = Vec::new();
    for gaps in GAPS {
        if footer_width(groups, size, gaps) <= room {
            return (gaps, moved);
        }
    }
    for salt in OVERFLOW {
        for group in groups.iter_mut() {
            if let Some(i) = group.iter().position(|t| t.salt == salt) {
                moved.push(group.remove(i));
            }
        }
        groups.retain(|group| !group.is_empty());
        if footer_width(groups, size, GAPS[1]) <= room {
            break;
        }
    }
    (GAPS[1], moved)
}

/// Draws the footer centred at the bottom of `screen`; returns the salt of the clicked button and
/// the rect of "more".
pub(super) fn footer(
    ui: &Ui,
    screen: Rect,
    groups: &[Vec<Tool>],
    size: f32,
    (gap, group_gap): (f32, f32),
) -> (Option<&'static str>, Option<Rect>) {
    let width = footer_width(groups, size, (gap, group_gap));
    let y = screen.max.y - FOOTER + (FOOTER - size) / 2.0;
    let mut x = screen.center().x - width / 2.0;
    let (mut clicked, mut more) = (None, None);
    for (g, group) in groups.iter().enumerate() {
        if g > 0 {
            let line_x = x - group_gap / 2.0;
            ui.painter().line_segment(
                [
                    Pos2::new(line_x, y + 8.0),
                    Pos2::new(line_x, y + size - 8.0),
                ],
                Stroke::new(1.0, overlay::FILL_STRONG),
            );
        }
        for tool in group {
            let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(size));
            if tool.salt == "more" {
                more = Some(rect);
            }
            if lit_button(ui, rect, tool) {
                clicked = Some(tool.salt);
            }
            x += size + gap;
        }
        x += group_gap - gap;
    }
    (clicked, more)
}

/// The "more" menu above the button `more`, scrolling when the window is too short for it.
/// Returns the clicked entry.
pub(super) fn menu_panel(
    ui: &mut Ui,
    screen: Rect,
    more: Rect,
    entries: &[(&'static str, &'static str, &'static str)],
    row_h: f32,
) -> Option<&'static str> {
    let room = (more.min.y - 8.0 - screen.min.y - 8.0).max(row_h + 12.0);
    let height = (small(entries.len()) * row_h + 12.0).min(room);
    let width = 230.0_f32.min(screen.width() - 16.0);
    let left = (more.max.x - width).clamp(screen.min.x + 8.0, screen.max.x - 8.0 - width);
    let panel = Rect::from_min_size(
        Pos2::new(left, more.min.y - 8.0 - height),
        vec2(width, height),
    );
    ui.painter().rect(
        panel,
        CornerRadius::same(radius::CARD),
        overlay::MENU,
        Stroke::new(1.0, overlay::FILL_STRONG),
        egui::StrokeKind::Inside,
    );
    // The panel itself takes its clicks, so that they do not reach the picture.
    ui.interact(panel, id().with("menu-panel"), Sense::CLICK | Sense::DRAG);
    let inner = panel.shrink(6.0);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child.shrink_clip_rect(inner);
    child.spacing_mut().item_spacing = Vec2::ZERO;
    let mut clicked = None;
    let scrolled = egui::ScrollArea::vertical()
        .id_salt("viewer-menu")
        .max_height(inner.height())
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            for (icon, label, salt) in entries {
                let (row, _) = ui.allocate_exact_size(vec2(inner.width(), row_h), Sense::hover());
                let r = ui
                    .interact(row, id().with(("menu", *salt)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                crate::components::named(&r, || label.to_string());
                if r.hovered() {
                    ui.painter().rect_filled(
                        row,
                        CornerRadius::same(radius::CONTROL),
                        overlay::FILL,
                    );
                }
                ui.painter().text(
                    row.left_center() + vec2(10.0, 0.0),
                    Align2::LEFT_CENTER,
                    format!("{icon}  {label}"),
                    theme::regular(text::BODY),
                    overlay::FG,
                );
                if r.clicked() {
                    clicked = Some(*salt);
                }
            }
        });
    finger_scroll(&child, &scrolled);
    clicked
}

/// The drag, pinch and taps of a finger on the backdrop, over a picture that shows `picture`
/// large in `area`. Returns whether a swipe down asked to close.
pub(super) fn touch_input(
    ctx: &Context,
    v: &mut Viewer,
    backdrop: &egui::Response,
    area: Rect,
    picture: Vec2,
) -> bool {
    let (multi, down, now, origin, at) = ctx.input(|i| {
        (
            i.multi_touch(),
            i.any_touches(),
            i.time,
            i.pointer.press_origin(),
            i.pointer.interact_pos(),
        )
    });
    // The first finger of a pinch may lift as a click: it is not a tap.
    let pinched = v.touch.pinched || multi.is_some();
    let mut close = false;
    let cancelled = swipe::cancelled(ctx);
    if cancelled {
        v.touch.swipe = None;
    }
    if let Some(m) = multi {
        v.touch.pinched = true;
        v.touch.swipe = None;
        v.touch.tap = None;
        v.zoom_about(m.zoom_delta, m.center_pos - area.center());
        v.pan += m.translation_delta;
    } else if !v.touch.pinched {
        if v.zoom > 1.0 {
            v.touch.swipe = None;
            if backdrop.dragged() {
                v.pan = clamp_pan(v.pan + backdrop.drag_delta(), picture, area.size());
            }
        } else {
            // Not `drag_started`: after a cancelled touch egui still counts the drag as running.
            if v.touch.swipe.is_none()
                && down
                && backdrop.dragged()
                && let Some(start) = origin.or(at)
            {
                v.touch.swipe = Some(Swipe::new(start, now));
                v.touch.tap = None;
            }
            if let Some(swipe) = &mut v.touch.swipe
                && let Some(pos) = at
            {
                swipe.update(pos);
            }
        }
    }
    if !down && (cancelled || !backdrop.is_pointer_button_down_on()) {
        // Lifted: the pinch settles, or the swipe is judged.
        if v.touch.pinched {
            v.touch.pinched = false;
            if v.zoom <= 1.0 {
                v.zoom = 1.0;
                v.pan = Vec2::ZERO;
            } else {
                v.pan = clamp_pan(v.pan, picture, area.size());
            }
        }
        if let Some(swipe) = v.touch.swipe.take() {
            let multi_picture = v.items.len() > 1;
            match swipe.release(now) {
                Some(Direction::Left) if multi_picture => v.step(1),
                Some(Direction::Right) if multi_picture => v.step(-1),
                Some(Direction::Down) => close = true,
                _ => {}
            }
        }
    }

    if pinched {
        v.touch.tap = None;
    } else if backdrop.double_clicked() {
        v.touch.tap = None;
        if v.zoom > 1.0 {
            v.zoom = 1.0;
            v.pan = Vec2::ZERO;
        } else if let Some(pos) = at {
            let before = v.zoom;
            v.zoom_about(TAP_ZOOM / before, pos - area.center());
            v.pan = clamp_pan(v.pan, picture * (v.zoom / before), area.size());
        }
    } else if backdrop.clicked() {
        if v.menu {
            v.menu = false;
        } else {
            v.touch.tap = Some(now);
        }
    } else if swipe::single_tap_due(ctx, &mut v.touch.tap) {
        v.touch.hidden = !v.touch.hidden;
    }
    close
}
