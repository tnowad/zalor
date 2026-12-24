//! The in-app image viewer: a full-window overlay with the picture at full size.
//!
//! What it offers follows Zalo PC's media viewer (`docs/re/media-viewer-downloads.md`): zoom
//! (wheel, buttons, `+`/`-`, `0` for 1:1), drag to pan, previous/next through the conversation's
//! pictures (arrows, buttons), rotate left and right, a strip of every photo's thumbnail that can
//! be hidden (`STR_HIDE_PV_SLIDER`), forward, download, and a "more" menu (copy the photo, view in
//! folder, jump to the message, open in the browser). The sender and the time show on the left of
//! the top bar. Escape or the × closes it.
//!
//! On a touchscreen the picture fills the window: pinch zooms about the fingers, a drag pans a
//! zoomed picture, a horizontal swipe steps through the pictures and a swipe down closes, a
//! double tap zooms about the tap and a single tap shows or hides the controls. A narrow window
//! gets the full width, and footer buttons that do not fit move into the "more" menu.
//!
//! The viewer keeps its state in the egui context, so any widget can [`open`] it; the app calls
//! [`show`] once per frame and turns [`ViewerAction`]s into commands.

#[cfg(not(target_arch = "wasm32"))]
use crate::components::button::Button;
use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Id, Key, Order, Pos2, Rect, Sense, Stroke, Ui,
    Vec2, vec2,
};
use zalor_model::{ConvId, MsgId, State};

use crate::swipe::{self, Direction, Swipe};
use crate::transfer_ui::icons as xicons;
use crate::{icons, input_mode, media, theme};

/// Where a picture came from: the message, for forwarding, jumping to it and the sender line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub conv: ConvId,
    /// The message's row id.
    pub uid: u64,
    /// The message's server id once known.
    pub msg: Option<MsgId>,
    pub sender: String,
    /// "14:05 17/12/2026".
    pub time: String,
}

/// A picture the viewer can show.
#[derive(Clone, PartialEq, Eq)]
pub struct ViewerItem {
    /// The full-size picture.
    pub url: String,
    /// A file name for saving.
    pub name: String,
    /// The small picture of the strip.
    pub thumb_url: String,
    pub origin: Option<Origin>,
}

zalo_redact::redacted_debug!(
    struct ViewerItem {}
);

#[derive(Clone, PartialEq, Eq)]
pub enum ViewerAction {
    /// Save the picture into the downloads folder.
    Save { url: String, name: String },
    /// Open the forward dialog for the message of the picture.
    Forward { conv: ConvId, uid: u64 },
    /// Close the viewer and scroll the chat to the message of the picture.
    Jump { conv: ConvId, msg: MsgId },
    /// Put the picture on the clipboard (desktop).
    Copy { url: String, name: String },
    /// Show the downloaded picture in the file manager (desktop).
    ShowInFolder { url: String, name: String },
    /// Read the QR codes in the picture (desktop).
    ScanQr { url: String, name: String },
    /// Open the picture in the photo editor, to send it to `conv` (desktop).
    Edit {
        url: String,
        name: String,
        conv: ConvId,
    },
}

zalo_redact::redacted_debug!(
    enum ViewerAction {
        Edit,
        Save,
        Forward,
        Jump,
        Copy,
        ShowInFolder,
        ScanQr,
    }
);

#[derive(Clone, Debug, PartialEq)]
struct Viewer {
    items: Vec<ViewerItem>,
    index: usize,
    /// 1 = fit to the window.
    zoom: f32,
    pan: Vec2,
    /// Clockwise quarter turns (0 to 3) of each item; kept while the viewer is open.
    turns: Vec<u8>,
    /// The "more" menu is open.
    menu: bool,
    /// Touch: what the finger's gesture is doing.
    touch: Gesture,
}

/// The state of the touch gestures; all idle with a mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Gesture {
    /// The controls are hidden (a tap brings them back).
    hidden: bool,
    /// A tap waiting to see that it is not the first half of a double tap.
    tap: Option<f64>,
    swipe: Option<Swipe>,
    /// Two fingers touched: the rest of this touch neither pans nor swipes.
    pinched: bool,
}

const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 8.0;
pub(crate) const BUTTON: f32 = 40.0;
/// The side of a strip thumbnail, and the gap between two.
const THUMB: f32 = 56.0;
const THUMB_GAP: f32 = 6.0;
const FOOTER: f32 = 64.0;
const TOP: f32 = 56.0;
/// The space kept on each side of the picture for the arrows in a wide window.
const SIDE: f32 = 72.0;
/// The zoom of a double tap.
const TAP_ZOOM: f32 = 2.5;
/// A menu row's height with a mouse.
const MENU_ROW: f32 = 34.0;

pub(crate) fn id() -> Id {
    Id::unique("zalor-image-viewer")
}

/// Whether the photo list is shown (kept for the session, like the PC's `toggleSlider`).
fn strip_shown(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(id().with("strip")))
        .unwrap_or(true)
}

fn set_strip(ctx: &Context, shown: bool) {
    ctx.data_mut(|d| d.insert_temp(id().with("strip"), shown));
}

/// Opens the viewer on `items[index]`.
pub fn open(ctx: &Context, items: Vec<ViewerItem>, index: usize) {
    if items.is_empty() {
        return;
    }
    let index = index.min(items.len() - 1);
    ctx.data_mut(|d| {
        d.insert_temp(
            id(),
            Some(Viewer {
                turns: vec![0; items.len()],
                items,
                index,
                zoom: 1.0,
                pan: Vec2::ZERO,
                menu: false,
                touch: Gesture::default(),
            }),
        );
    });
}

pub fn close(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp::<Option<Viewer>>(id(), None));
}

/// The picture shown, if the viewer is open.
#[cfg(test)]
pub fn current(ctx: &Context) -> Option<ViewerItem> {
    viewer(ctx).map(|v| v.items[v.index].clone())
}

/// Quarter turns of the shown picture, if the viewer is open.
#[cfg(test)]
pub fn turns(ctx: &Context) -> Option<u8> {
    viewer(ctx).map(|v| v.turns[v.index])
}

/// Whether the photo list is shown.
#[cfg(test)]
pub fn strip_visible(ctx: &Context) -> bool {
    strip_shown(ctx)
}

/// The shown picture's index, zoom and pan, and whether the controls are hidden.
#[cfg(test)]
pub(crate) fn view(ctx: &Context) -> Option<(usize, f32, Vec2, bool)> {
    viewer(ctx).map(|v| (v.index, v.zoom, v.pan, v.touch.hidden))
}

/// Whether the viewer covers the screen.
#[cfg(any(target_os = "android", target_arch = "wasm32", test))]
pub(crate) fn is_open(ctx: &Context) -> bool {
    viewer(ctx).is_some()
}

fn viewer(ctx: &Context) -> Option<Viewer> {
    ctx.data(|d| d.get_temp::<Option<Viewer>>(id()).flatten())
}

/// `turns` quarter turns clockwise, one more (`clockwise`) or one less.
pub(crate) fn turn(turns: u8, clockwise: bool) -> u8 {
    if clockwise {
        (turns + 1) % 4
    } else {
        (turns + 3) % 4
    }
}

/// The size of a picture of `size` after `turns` quarter turns: width and height swap on an odd
/// count.
pub(crate) fn turned(size: Vec2, turns: u8) -> Vec2 {
    if turns % 2 == 1 {
        vec2(size.y, size.x)
    } else {
        size
    }
}

/// A small count (buttons, thumbnails, menu rows) as a length factor.
fn small(n: usize) -> f32 {
    f32::from(u16::try_from(n).unwrap_or(u16::MAX))
}

/// How many thumbnails fit across a window `width` wide, leaving room for the arrows.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a whole number of thumbnails that fit, at least one"
)]
fn strip_capacity(width: f32) -> usize {
    (((width - 160.0) / (THUMB + THUMB_GAP)).floor().max(1.0)) as usize
}

/// The photos of the strip to draw: at most `capacity` entries of `0..len`, around `index`.
pub(crate) fn strip_range(len: usize, index: usize, capacity: usize) -> std::ops::Range<usize> {
    let capacity = capacity.max(1);
    if len <= capacity {
        return 0..len;
    }
    let start = index.saturating_sub(capacity / 2).min(len - capacity);
    start..start + capacity
}

/// The zoom at which the picture shows at its own pixel size (`STR_RESET_ZOOM_TIP`), when it is
/// shrunk to fit; 1.0 when it already shows whole.
pub(crate) fn original_zoom(tex: Vec2, area: Vec2) -> f32 {
    let fit = fitted(tex, area, 1.0);
    if fit.x <= 0.0 {
        1.0
    } else {
        (tex.x / fit.x).clamp(1.0, MAX_ZOOM)
    }
}

/// A window too small to spare room beside the picture: a phone, either way up.
fn compact(screen: Vec2) -> bool {
    screen.x < 600.0 || screen.y < 500.0
}

/// Where the picture is fitted. With a finger the controls lie over it and it gets the whole
/// window; otherwise it sits between them, the full width in a small window.
fn picture_area(screen: Rect, strip_h: f32, touch: bool) -> Rect {
    if touch {
        return screen;
    }
    let side = if compact(screen.size()) { 0.0 } else { SIDE };
    Rect::from_min_max(
        screen.min + vec2(side, TOP),
        screen.max - vec2(side, FOOTER + strip_h),
    )
}

/// `pan` kept so that a zoomed picture of `picture` cannot be dragged out of `area`.
fn clamp_pan(pan: Vec2, picture: Vec2, area: Vec2) -> Vec2 {
    let slack = ((picture - area) / 2.0).max(Vec2::ZERO);
    pan.clamp(-slack, slack)
}

impl Viewer {
    /// Zooms by `factor` keeping what is under `at` (from the centre of the area) under it.
    fn zoom_about(&mut self, factor: f32, at: Vec2) {
        let before = self.zoom;
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pan = at - (at - self.pan) * (self.zoom / before);
    }

    fn step(&mut self, by: isize) {
        let n = self.items.len().cast_signed();
        self.index = (self.index.cast_signed() + by)
            .rem_euclid(n)
            .cast_unsigned();
        self.reset_view();
    }

    fn select(&mut self, index: usize) {
        if index < self.items.len() && index != self.index {
            self.index = index;
            self.reset_view();
        }
    }

    fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.menu = false;
        self.touch.swipe = None;
    }

    fn rotate(&mut self, clockwise: bool) {
        let t = &mut self.turns[self.index];
        *t = turn(*t, clockwise);
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    fn zoom_by(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if self.zoom <= 1.0 {
            self.pan = Vec2::ZERO;
        }
    }
}

/// A round button on the dark backdrop.
pub(crate) fn button(ui: &Ui, rect: Rect, icon: &str, hint: &str, salt: &str) -> bool {
    let response = ui
        .interact(rect, id().with(salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hint));
    crate::components::focus_ring(
        ui,
        &response,
        rect,
        CornerRadius::same(u8::MAX),
        Color32::WHITE,
    );
    let fill = if response.hovered() {
        Color32::from_white_alpha(60)
    } else {
        Color32::from_white_alpha(28)
    };
    ui.painter()
        .circle_filled(rect.center(), rect.width() / 2.0, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(20.0),
        Color32::WHITE,
    );
    response.clicked()
}

/// The size of `texture` (`tex`) fitted into `area`, never enlarged past its own size, times
/// `zoom`.
pub(crate) fn fitted(tex: Vec2, area: Vec2, zoom: f32) -> Vec2 {
    if tex.x <= 0.0 || tex.y <= 0.0 {
        return Vec2::ZERO;
    }
    let fit = (area.x / tex.x).min(area.y / tex.y).min(1.0);
    tex * fit * zoom
}

/// One button of the footer.
struct Tool {
    icon: &'static str,
    hint: &'static str,
    salt: &'static str,
    /// Drawn lit (the photo list toggle while the list shows).
    on: bool,
}

const fn tool(icon: &'static str, hint: &'static str, salt: &'static str) -> Tool {
    Tool {
        icon,
        hint,
        salt,
        on: false,
    }
}

/// The footer's groups, as the PC lays them out: forward and download; rotate; zoom; the photo
/// list toggle and "more".
fn footer_groups(multi: bool, strip_on: bool, has_origin: bool) -> Vec<Vec<Tool>> {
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
    let fill = match (response.hovered(), tool.on) {
        (true, _) => Color32::from_white_alpha(60),
        (false, true) => Color32::from_white_alpha(44),
        (false, false) => Color32::from_white_alpha(28),
    };
    ui.painter()
        .circle_filled(rect.center(), rect.width() / 2.0, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        tool.icon,
        FontId::proportional(20.0),
        Color32::WHITE,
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
fn fit_footer(groups: &mut Vec<Vec<Tool>>, size: f32, width: f32) -> ((f32, f32), Vec<Tool>) {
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
fn footer(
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
                Stroke::new(1.0, Color32::from_white_alpha(40)),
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
fn menu_panel(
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
        CornerRadius::same(8),
        Color32::from_rgb(38, 40, 44),
        Stroke::new(1.0, Color32::from_white_alpha(40)),
        egui::StrokeKind::Inside,
    );
    // The panel itself takes its clicks, so that they do not reach the picture.
    ui.interact(panel, id().with("menu-panel"), Sense::click_and_drag());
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
                if r.hovered() {
                    ui.painter().rect_filled(
                        row,
                        CornerRadius::same(6),
                        Color32::from_white_alpha(28),
                    );
                }
                ui.painter().text(
                    row.left_center() + vec2(10.0, 0.0),
                    Align2::LEFT_CENTER,
                    format!("{icon}  {label}"),
                    theme::regular(14.0),
                    Color32::WHITE,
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
fn touch_input(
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

/// The "more" menu's entries: copy the photo, view in folder (desktop), edit and send it (when
/// its chat is known), jump to the message (when the message is known) and open in the browser.
#[cfg_attr(target_arch = "wasm32", expect(unused_variables))]
fn menu_entries(has_msg: bool, has_conv: bool) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut entries = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    {
        entries.push((xicons::COPY, t("viewer.copy"), "copy"));
        // A phone has no folder to show: the same action offers the file to other apps.
        entries.push(if crate::platform::get().is_some() {
            (
                crate::log_extras::icons::ARROW_BEND_UP_RIGHT,
                t("platform.share"),
                "folder",
            )
        } else {
            (xicons::FOLDER_OPEN, t("viewer.show_in_folder"), "folder")
        });
        entries.push((icons::MAGNIFYING_GLASS, t("qr.scan"), "scan-qr"));
        if has_conv {
            entries.push((icons::PENCIL_SIMPLE, t("viewer.edit"), "edit"));
        }
    }
    if has_msg {
        entries.push((icons::CHAT_CIRCLE_TEXT, t("viewer.jump"), "jump"));
    }
    entries.push((icons::ARROW_SQUARE_OUT, t("common.open_browser"), "browser"));
    entries
}

/// The viewer's actions that take the picture out of its chat (block sharing hides them).
fn shares(salt: &str) -> bool {
    matches!(salt, "forward" | "download" | "copy" | "folder" | "browser")
}

/// Draws the viewer if it is open. Returns what the user asked for.
#[expect(
    clippy::too_many_lines,
    reason = "the overlay: input, picture, strip, footer and arrows"
)]
pub fn show(ctx: &Context, state: &State) -> Option<ViewerAction> {
    // Before anything else: it remembers what the last input was.
    let touch = input_mode::is_touch(ctx);
    let mut v = viewer(ctx)?;
    let mut action = None;
    let mut closed = false;
    let screen = ctx.content_rect();
    let strip_on = strip_shown(ctx);
    let mut strip_next = strip_on;
    egui::Area::new(id().with("area"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let backdrop = ui.interact(screen, id().with("backdrop"), Sense::click_and_drag());
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(235));
            let item = v.items[v.index].clone();
            let blocked = item
                .origin
                .as_ref()
                .is_some_and(|o| state.sharing_blocked(&o.conv));
            let multi = v.items.len() > 1;
            let strip_h = if multi && strip_on { THUMB + 20.0 } else { 0.0 };
            let area = picture_area(screen, strip_h, touch);
            let size = input_mode::target(ctx, BUTTON);
            let mut want = None::<&'static str>;

            // Input: keys, wheel zoom, drag to pan.
            ui.input(|i| {
                if i.key_pressed(Key::Escape) {
                    if v.menu {
                        v.menu = false;
                    } else {
                        closed = true;
                    }
                }
                if i.key_pressed(Key::ArrowRight) {
                    v.step(1);
                }
                if i.key_pressed(Key::ArrowLeft) {
                    v.step(-1);
                }
                if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) {
                    v.zoom_by(1.25);
                }
                if i.key_pressed(Key::Minus) {
                    v.zoom_by(0.8);
                }
                if i.key_pressed(Key::Num0) {
                    v.zoom = 1.0;
                    v.pan = Vec2::ZERO;
                }
                if i.key_pressed(Key::Num1) {
                    want = Some("original");
                }
                if !i.modifiers.command {
                    if i.key_pressed(Key::L) {
                        v.rotate(false);
                    }
                    if i.key_pressed(Key::R) {
                        v.rotate(true);
                    }
                } else if i.key_pressed(Key::C) {
                    want = Some("copy");
                } else if i.key_pressed(Key::S) {
                    want = Some("download");
                }
                if backdrop.hovered() && i.smooth_scroll_delta.y != 0.0 {
                    v.zoom_by((i.smooth_scroll_delta.y * 0.003).exp());
                }
            });
            if touch {
                let picture =
                    media::full_texture(ctx, state, &item.url).map_or(Vec2::ZERO, |tex| {
                        let turned = turned(tex.size_vec2(), v.turns[v.index]);
                        fitted(turned, area.size(), v.zoom)
                    });
                closed |= touch_input(ctx, &mut v, &backdrop, area, picture);
            } else {
                v.touch = Gesture::default();
                if backdrop.dragged() {
                    v.pan += backdrop.drag_delta();
                }
                if backdrop.clicked() {
                    v.menu = false;
                }
                if backdrop.double_clicked() {
                    if (v.zoom - 1.0).abs() < f32::EPSILON {
                        v.zoom_by(2.0);
                    } else {
                        v.zoom = 1.0;
                        v.pan = Vec2::ZERO;
                    }
                }
            }
            let chrome = !v.touch.hidden;
            if !chrome {
                v.menu = false;
            }
            // The picture follows a swipe.
            let drag = v.touch.swipe.map_or(Vec2::ZERO, |s| s.offset());

            // The picture: full size when decoded, the percent of the download meanwhile.
            let turns = v.turns[v.index];
            let texture = media::full_texture(ctx, state, &item.url);
            match texture {
                Some(texture) => {
                    if want == Some("original") {
                        v.zoom = original_zoom(turned(texture.size_vec2(), turns), area.size());
                        v.pan = Vec2::ZERO;
                        want = None;
                    }
                    let bbox = fitted(turned(texture.size_vec2(), turns), area.size(), v.zoom);
                    let rect =
                        Rect::from_center_size(area.center() + v.pan + drag, turned(bbox, turns));
                    let mut image = egui::Image::new(&texture);
                    if turns != 0 {
                        image = image.rotate(
                            f32::from(turns) * std::f32::consts::FRAC_PI_2,
                            Vec2::splat(0.5),
                        );
                    }
                    image.paint_at(ui, rect);
                }
                None if media::failed(ctx, state, &item.url) => {
                    ui.painter().text(
                        area.center(),
                        Align2::CENTER_CENTER,
                        format!("{} {}", icons::WARNING_CIRCLE, t("viewer.load_failed")),
                        theme::regular(15.0),
                        Color32::WHITE,
                    );
                }
                None => {
                    let transfer = state.transfer(&item.url);
                    crate::transfer_ui::ring(ui, area.center(), 18.0, transfer, Color32::WHITE);
                    if let Some(pct) = transfer.and_then(|t| t.percent()) {
                        ui.painter().text(
                            area.center() + vec2(0.0, 36.0),
                            Align2::CENTER_CENTER,
                            tf("viewer.loading_pct", &[("pct", &pct.to_string())]),
                            theme::regular(13.0),
                            Color32::WHITE,
                        );
                    }
                }
            }

            let close = Rect::from_min_size(
                Pos2::new(screen.max.x - 16.0 - size, screen.min.y + 8.0),
                Vec2::splat(size),
            );
            // With a finger the controls lie over the picture: shade behind them.
            if touch && chrome {
                for band in [
                    Rect::from_min_size(screen.min, vec2(screen.width(), TOP)),
                    Rect::from_min_max(
                        Pos2::new(screen.min.x, screen.max.y - FOOTER - strip_h),
                        screen.max,
                    ),
                ] {
                    ui.painter().rect_filled(
                        band,
                        CornerRadius::ZERO,
                        Color32::from_black_alpha(140),
                    );
                }
            }
            // Top bar: who sent it and when, the position and the name; close on the right.
            let title = ui.painter().with_clip_rect(Rect::from_min_max(
                screen.min,
                Pos2::new(close.min.x - 8.0, screen.min.y + TOP),
            ));
            if chrome && let Some(origin) = &item.origin {
                title.text(
                    screen.min + vec2(20.0, 20.0),
                    Align2::LEFT_CENTER,
                    tf(
                        "viewer.sent_by",
                        &[("name", &origin.sender), ("time", &origin.time)],
                    ),
                    theme::semibold(14.0),
                    Color32::WHITE,
                );
            }
            let label = if multi {
                format!("{} / {}  {}", v.index + 1, v.items.len(), item.name)
            } else {
                item.name.clone()
            };
            if chrome {
                title.text(
                    screen.min + vec2(20.0, if item.origin.is_some() { 40.0 } else { 28.0 }),
                    Align2::LEFT_CENTER,
                    label,
                    theme::regular(12.0),
                    Color32::from_white_alpha(180),
                );
                if button(ui, close, icons::X, t("viewer.close"), "close") {
                    closed = true;
                }
            }

            // The photo list: the thumbnails around the shown one; a click selects.
            if chrome && multi && strip_on {
                let capacity = if compact(screen.size()) {
                    // No arrows beside the list to make room for.
                    strip_capacity(screen.width() + 144.0)
                } else {
                    strip_capacity(screen.width())
                };
                let range = strip_range(v.items.len(), v.index, capacity);
                let width = small(range.len()) * (THUMB + THUMB_GAP) - THUMB_GAP;
                let y = screen.max.y - FOOTER - strip_h + 10.0;
                let mut x = screen.center().x - width / 2.0;
                for i in range {
                    let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(THUMB));
                    x += THUMB + THUMB_GAP;
                    let thumb = ui
                        .interact(rect, id().with(("thumb", i)), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    match media::texture(ui, state, &v.items[i].thumb_url) {
                        Some(tex) => crate::message_parts::paint_cover(ui, &tex, rect, 4.0),
                        None => {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(4),
                                Color32::from_white_alpha(24),
                            );
                        }
                    }
                    if i == v.index {
                        ui.painter().rect_stroke(
                            rect.expand(1.0),
                            CornerRadius::same(5),
                            Stroke::new(2.0, Color32::WHITE),
                            egui::StrokeKind::Outside,
                        );
                    } else if !thumb.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(4),
                            Color32::from_black_alpha(90),
                        );
                    }
                    if thumb.clicked() {
                        v.select(i);
                    }
                }
            }

            // The footer, and the "more" menu over it.
            let mut groups = footer_groups(multi, strip_on, item.origin.is_some());
            if blocked {
                for group in &mut groups {
                    group.retain(|tool| !shares(tool.salt));
                }
                groups.retain(|group| !group.is_empty());
            }
            let (gaps, overflow) = fit_footer(&mut groups, size, screen.width());
            let (clicked, more) = if chrome {
                footer(ui, screen, &groups, size, gaps)
            } else {
                (None, None)
            };
            want = want.or(clicked);
            if let (true, Some(more)) = (v.menu, more) {
                let mut entries: Vec<_> =
                    overflow.iter().map(|t| (t.icon, t.hint, t.salt)).collect();
                entries.extend(menu_entries(
                    item.origin.as_ref().is_some_and(|o| o.msg.is_some()),
                    item.origin.is_some(),
                ));
                entries.retain(|(_, _, salt)| !(blocked && shares(salt)));
                let row_h = input_mode::target(ctx, MENU_ROW);
                want = menu_panel(ui, screen, more, &entries, row_h).or(want);
            }

            // Previous and next: older and newer photos.
            if chrome && multi && !(v.menu && compact(screen.size())) {
                let mid = area.center().y;
                let prev =
                    Rect::from_center_size(Pos2::new(screen.min.x + 36.0, mid), Vec2::splat(size));
                let next =
                    Rect::from_center_size(Pos2::new(screen.max.x - 36.0, mid), Vec2::splat(size));
                if button(ui, prev, icons::CARET_LEFT, t("viewer.older"), "prev") {
                    v.step(-1);
                }
                if button(ui, next, icons::CARET_RIGHT, t("viewer.newer"), "next") {
                    v.step(1);
                }
            }

            // A code read in this photo: one click shows what it says.
            #[cfg(not(target_arch = "wasm32"))]
            if crate::chat_prefs::get(ctx).detect_qr {
                let codes = crate::qr_scan::found(ctx, &item.url);
                if !codes.is_empty() {
                    let above_footer = screen.max.y - FOOTER - strip_h;
                    let height = input_mode::target(ctx, 34.0);
                    let at = Rect::from_center_size(
                        Pos2::new(area.center().x, area.max.y.min(above_footer) - 24.0),
                        vec2(220.0, height),
                    );
                    let label = t("viewer.qr_found");
                    let mut under = ui.new_child(egui::UiBuilder::new().max_rect(at));
                    let found = under
                        .vertical_centered(|ui| Button::secondary(label).show(ui))
                        .inner;
                    if found.clicked() {
                        crate::qr_scan::report(ctx, crate::qr_scan::ScanResult::Codes(codes));
                        // The result dialog is drawn under the viewer.
                        closed = true;
                    }
                }
            }
            // Block sharing also stops the keys (Ctrl+C, Ctrl+S).
            if blocked && want.is_some_and(shares) {
                want = None;
            }

            // What was asked for.
            let origin = item.origin.clone();
            match want {
                Some("forward") => {
                    if let Some(o) = origin {
                        action = Some(ViewerAction::Forward {
                            conv: o.conv,
                            uid: o.uid,
                        });
                        closed = true;
                    }
                }
                Some("download") => {
                    action = Some(ViewerAction::Save {
                        url: item.url.clone(),
                        name: item.name.clone(),
                    });
                    v.menu = false;
                }
                Some("rotate-left") => v.rotate(false),
                Some("rotate-right") => v.rotate(true),
                Some("zoom-in") => v.zoom_by(1.25),
                Some("zoom-out") => v.zoom_by(0.8),
                Some("strip") => strip_next = !strip_on,
                Some("more") => v.menu = !v.menu,
                Some("copy") => {
                    action = Some(ViewerAction::Copy {
                        url: item.url.clone(),
                        name: item.name.clone(),
                    });
                    v.menu = false;
                }
                Some("folder") => {
                    action = Some(ViewerAction::ShowInFolder {
                        url: item.url.clone(),
                        name: item.name.clone(),
                    });
                    v.menu = false;
                }
                Some("scan-qr") => {
                    action = Some(ViewerAction::ScanQr {
                        url: item.url.clone(),
                        name: item.name.clone(),
                    });
                    // The result dialog is drawn under the viewer.
                    closed = true;
                }
                Some("edit") => {
                    if let Some(conv) = origin.clone().map(|o| o.conv) {
                        action = Some(ViewerAction::Edit {
                            url: item.url.clone(),
                            name: item.name.clone(),
                            conv,
                        });
                        // The editor is drawn under the viewer.
                        closed = true;
                    }
                }
                Some("jump") => {
                    if let Some((conv, msg)) = origin.and_then(|o| Some((o.conv, o.msg?))) {
                        action = Some(ViewerAction::Jump { conv, msg });
                        closed = true;
                    }
                }
                Some("browser") => {
                    ctx.open_url(egui::OpenUrl::new_tab(&item.url));
                    v.menu = false;
                }
                _ => {}
            }
        });
    if strip_next != strip_on {
        set_strip(ctx, strip_next);
    }
    if closed {
        close(ctx);
    } else {
        ctx.data_mut(|d| d.insert_temp(id(), Some(v)));
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(n: usize) -> Vec<ViewerItem> {
        (0..n)
            .map(|i| ViewerItem {
                url: format!("https://p.test/{i}.jpg"),
                name: format!("{i}.jpg"),
                thumb_url: format!("https://p.test/{i}-t.jpg"),
                origin: Some(Origin {
                    conv: ConvId::new("a"),
                    uid: i as u64 + 10,
                    msg: Some(MsgId::new(format!("m{i}"))),
                    sender: "Alice".into(),
                    time: "14:05 17/12/2026".into(),
                }),
            })
            .collect()
    }

    fn viewer_of(n: usize) -> Viewer {
        Viewer {
            turns: vec![0; n],
            items: items(n),
            index: 0,
            zoom: 1.0,
            pan: Vec2::ZERO,
            menu: false,
            touch: Gesture::default(),
        }
    }

    #[test]
    fn fit_keeps_the_ratio_and_does_not_enlarge() {
        assert_eq!(
            fitted(vec2(2000.0, 1000.0), vec2(1000.0, 1000.0), 1.0),
            vec2(1000.0, 500.0)
        );
        assert_eq!(
            fitted(vec2(200.0, 100.0), vec2(1000.0, 1000.0), 1.0),
            vec2(200.0, 100.0)
        );
        assert_eq!(
            fitted(vec2(200.0, 100.0), vec2(1000.0, 1000.0), 2.0),
            vec2(400.0, 200.0)
        );
        assert_eq!(fitted(Vec2::ZERO, vec2(10.0, 10.0), 1.0), Vec2::ZERO);
    }

    #[test]
    fn steps_wrap_and_reset_the_zoom() {
        let mut v = viewer_of(3);
        v.zoom = 3.0;
        v.pan = vec2(5.0, 5.0);
        v.step(-1);
        assert_eq!((v.index, v.zoom, v.pan), (2, 1.0, Vec2::ZERO));
        v.step(1);
        assert_eq!(v.index, 0);
        v.zoom_by(100.0);
        assert!((v.zoom - MAX_ZOOM).abs() < f32::EPSILON);
    }

    #[test]
    fn quarter_turns_cycle_and_swap_the_sides() {
        assert_eq!(turn(0, true), 1);
        assert_eq!(turn(3, true), 0);
        assert_eq!(turn(0, false), 3);
        assert_eq!(turn(1, false), 0);
        // Four turns one way come back; left undoes right.
        assert_eq!((0..4).fold(0, |t, _| turn(t, true)), 0);
        assert_eq!(turn(turn(2, true), false), 2);
        let size = vec2(300.0, 100.0);
        assert_eq!(turned(size, 0), size);
        assert_eq!(turned(size, 1), vec2(100.0, 300.0));
        assert_eq!(turned(size, 2), size);
        assert_eq!(turned(size, 3), vec2(100.0, 300.0));
    }

    #[test]
    fn rotating_keeps_each_pictures_turns_and_resets_the_view() {
        let mut v = viewer_of(3);
        v.zoom = 2.0;
        v.rotate(true);
        assert_eq!((v.turns.clone(), v.zoom), (vec![1, 0, 0], 1.0));
        v.step(1);
        v.rotate(false);
        assert_eq!(v.turns, vec![1, 3, 0]);
        // Going back finds the first picture as it was left.
        v.step(-1);
        assert_eq!(v.turns[v.index], 1);
    }

    #[test]
    fn a_rotated_picture_fits_by_its_turned_size() {
        // A wide picture turned a quarter fits the tall window by its height.
        let tex = vec2(400.0, 100.0);
        let area = vec2(200.0, 1000.0);
        let bbox = fitted(turned(tex, 1), area, 1.0);
        assert_eq!(bbox, vec2(100.0, 400.0));
        // The unrotated rect that egui rotates is the box turned back.
        assert_eq!(turned(bbox, 1), vec2(400.0, 100.0));
    }

    #[test]
    fn the_strip_shows_a_window_around_the_picture() {
        assert_eq!(strip_range(5, 2, 10), 0..5);
        assert_eq!(strip_range(20, 0, 7), 0..7);
        assert_eq!(strip_range(20, 10, 7), 7..14);
        assert_eq!(strip_range(20, 19, 7), 13..20);
        assert_eq!(strip_range(0, 0, 7), 0..0);
        assert_eq!(
            strip_range(3, 1, 0),
            1..2,
            "room for at least the shown one"
        );
        // The shown picture is always inside.
        for index in 0..20 {
            assert!(strip_range(20, index, 6).contains(&index));
        }
    }

    #[test]
    fn the_strip_capacity_follows_the_window_width() {
        assert_eq!(strip_capacity(1000.0), 13);
        assert_eq!(strip_capacity(100.0), 1, "always at least one");
    }

    #[test]
    fn selecting_a_thumbnail_moves_to_it_once() {
        let mut v = viewer_of(4);
        v.zoom = 2.0;
        v.select(2);
        assert_eq!((v.index, v.zoom), (2, 1.0));
        v.zoom = 2.0;
        v.select(2);
        assert_eq!(v.zoom, 2.0, "the same picture keeps its view");
        v.select(9);
        assert_eq!(v.index, 2, "out of range is ignored");
    }

    #[test]
    fn the_original_size_zoom_undoes_the_fit() {
        // 2000x1000 fits 1000x1000 at half size: 2x brings it back.
        let z = original_zoom(vec2(2000.0, 1000.0), vec2(1000.0, 1000.0));
        assert!((z - 2.0).abs() < 1e-4);
        // Already whole: nothing to undo.
        assert!((original_zoom(vec2(200.0, 100.0), vec2(1000.0, 1000.0)) - 1.0).abs() < 1e-4);
        assert!((original_zoom(Vec2::ZERO, vec2(10.0, 10.0)) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn the_footer_groups_follow_the_pc_and_the_list_toggle_needs_company() {
        let salts = |multi, strip, origin| -> Vec<Vec<&str>> {
            footer_groups(multi, strip, origin)
                .iter()
                .map(|g| g.iter().map(|t| t.salt).collect())
                .collect()
        };
        assert_eq!(
            salts(true, true, true),
            vec![
                vec!["forward", "download"],
                vec!["rotate-left", "rotate-right"],
                vec!["zoom-out", "zoom-in", "original"],
                vec!["strip", "more"],
            ]
        );
        // A lone picture has no list to hide, a picture without a message cannot be forwarded.
        let alone = salts(false, true, false);
        assert_eq!(alone[0], vec!["download"]);
        assert_eq!(alone[3], vec!["more"]);
        // The toggle says what it will do.
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            let hint = |strip| footer_groups(true, strip, true)[3][0].hint;
            assert_eq!(hint(true), "Hide photo list");
            assert_eq!(hint(false), "Show photo list");
        });
    }

    #[test]
    fn the_menu_offers_jump_only_for_a_known_message() {
        let has = |entries: &[(&str, &str, &str)], salt: &str| entries.iter().any(|e| e.2 == salt);
        let known = menu_entries(true, true);
        let unknown = menu_entries(false, false);
        assert!(has(&known, "jump") && !has(&unknown, "jump"));
        assert!(has(&known, "browser") && has(&unknown, "browser"));
    }

    fn key(k: Key) -> egui::RawInput {
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: k,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        }
    }

    fn frame(ctx: &Context, state: &State, input: egui::RawInput) -> Option<ViewerAction> {
        let mut action = None;
        ctx.run_ui(input, |ui| {
            action = show(ui.ctx(), state);
        })
        .textures_delta
        .clear();
        action
    }

    /// Opens, draws headless (spinner while loading; keys move, rotate and close), and closes.
    #[test]
    fn draws_headless_and_follows_keys() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let state = State::new();
        open(&ctx, items(3), 1);
        assert_eq!(frame(&ctx, &state, egui::RawInput::default()), None);
        assert_eq!(current(&ctx).map(|i| i.name).as_deref(), Some("1.jpg"));
        frame(&ctx, &state, key(Key::ArrowRight));
        assert_eq!(current(&ctx).map(|i| i.name).as_deref(), Some("2.jpg"));
        frame(&ctx, &state, key(Key::R));
        assert_eq!(viewer(&ctx).unwrap().turns, vec![0, 0, 1]);
        frame(&ctx, &state, key(Key::L));
        frame(&ctx, &state, key(Key::L));
        assert_eq!(viewer(&ctx).unwrap().turns, vec![0, 0, 3]);
        frame(&ctx, &state, key(Key::Escape));
        assert_eq!(current(&ctx), None);
    }

    /// The list toggle is remembered across opens, like the PC's.
    #[test]
    fn the_list_toggle_is_kept_for_the_session() {
        let ctx = Context::default();
        assert!(strip_shown(&ctx));
        set_strip(&ctx, false);
        open(&ctx, items(2), 0);
        assert!(!strip_shown(&ctx));
    }

    /// A drawn frame with the list on and a menu open does not panic and keeps the viewer open.
    #[test]
    fn draws_the_list_and_the_menu() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let state = State::new();
        open(&ctx, items(12), 5);
        let mut v = viewer(&ctx).unwrap();
        v.menu = true;
        ctx.data_mut(|d| d.insert_temp(id(), Some(v)));
        assert_eq!(frame(&ctx, &state, egui::RawInput::default()), None);
        assert!(current(&ctx).is_some());
    }
}
