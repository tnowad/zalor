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
use crate::tokens::{overlay, radius, size, text};
use egui::{
    Align2, Context, CornerRadius, Id, Key, Order, Pos2, Rect, Sense, Stroke, Ui, Vec2, vec2,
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
    /// Drag the picture to another app.
    DragOut { url: String, name: String },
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
        DragOut,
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
    crate::ocr::viewer::stop(ctx);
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
        overlay::FG,
    );
    let fill = if response.hovered() {
        overlay::FILL_HOVER
    } else {
        overlay::FILL
    };
    ui.painter()
        .circle_filled(rect.center(), rect.width() / 2.0, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        crate::theme::regular(text::LARGE),
        overlay::FG,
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
    matches!(
        salt,
        "forward" | "download" | "copy" | "folder" | "browser" | "ocr"
    )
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
            crate::focus_keys::covers(ui);
            let backdrop = ui.interact(screen, id().with("backdrop"), Sense::CLICK | Sense::DRAG);
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, overlay::BACKDROP);
            let item = v.items[v.index].clone();
            let blocked = item
                .origin
                .as_ref()
                .is_some_and(|o| state.sharing_blocked(&o.conv));
            let multi = v.items.len() > 1;
            crate::ocr::viewer::sync(ctx, state, &item.url, v.turns[v.index], blocked);
            let reading = crate::ocr::viewer::is_on(ctx);
            // The photo list makes room for the text bar.
            let strip_h = if multi && strip_on && !reading {
                THUMB + 20.0
            } else {
                0.0
            };
            let area = picture_area(screen, strip_h, touch);
            let size = input_mode::target(ctx, BUTTON);
            let mut want = None::<&'static str>;

            // Input: keys, wheel zoom, drag to pan.
            // Under a dialog the keys are not the picture's; over one they are.
            let keys_ours = ctx.memory(|m| m.allows_interaction(ui.layer_id()));
            let escape_taken = keys_ours && crate::ocr::viewer::keys(ctx);
            ui.input(|i| {
                if keys_ours && i.key_pressed(Key::Escape) && !escape_taken {
                    if v.menu {
                        v.menu = false;
                    } else {
                        closed = true;
                    }
                }
                if keys_ours {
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
                    } else if i.key_pressed(Key::C) && !reading {
                        want = Some("copy");
                    } else if i.key_pressed(Key::S) {
                        want = Some("download");
                    }
                }
                // Over the words the backdrop is covered, and the wheel still zooms.
                if (backdrop.hovered() || reading && backdrop.contains_pointer())
                    && i.smooth_scroll_delta.y != 0.0
                {
                    v.zoom_by((i.smooth_scroll_delta.y * 0.003).exp());
                }
            });
            if touch {
                let picture =
                    media::full_texture(ctx, state, &item.url).map_or(Vec2::ZERO, |tex| {
                        let turned = turned(tex.size_vec2(), v.turns[v.index]);
                        fitted(turned, area.size(), v.zoom)
                    });
                // A finger that rested takes the picture out; any other gesture is the
                // viewer's.
                if v.zoom <= 1.0
                    && !blocked
                    && crate::platform::get().is_some_and(|p| p.drags_out())
                    && crate::platform::outward::held_drag(ui, area)
                {
                    action = Some(ViewerAction::DragOut {
                        url: item.url.clone(),
                        name: item.name.clone(),
                    });
                    v.touch = Gesture::default();
                } else {
                    closed |= touch_input(ctx, &mut v, &backdrop, area, picture);
                }
            } else {
                v.touch = Gesture::default();
                // A whole picture has nowhere to pan: a mouse drags it out.
                if v.zoom <= 1.0
                    && !blocked
                    && crate::platform::get().is_some_and(|p| p.drags_out())
                    && crate::platform::outward::drag_started(ui, area)
                {
                    action = Some(ViewerAction::DragOut {
                        url: item.url.clone(),
                        name: item.name.clone(),
                    });
                }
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
            // Opening the viewer on a picture is asking to see it.
            // The small one too, or its tile stays blank after the picture was seen.
            for url in [&item.url, &item.thumb_url] {
                if media::held(ctx, url) {
                    media::allow(ctx, url);
                }
            }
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
                    let shown = Rect::from_center_size(rect.center(), bbox);
                    v.pan += crate::ocr::viewer::overlay(ui, shown, area);
                }
                // Too large to decode: the small version, its size, and saving it is left.
                None if let Some((w, h)) = media::oversized(ctx, &item.url) => {
                    if let Some(thumb) = media::texture(ui, state, &item.thumb_url) {
                        let bbox = fitted(thumb.size_vec2(), area.size() / 2.0, 1.0);
                        egui::Image::new(&thumb)
                            .paint_at(ui, Rect::from_center_size(area.center(), bbox));
                    }
                    let note = tf("viewer.too_large", &[("size", &format!("{w} \u{d7} {h}"))]);
                    let galley = ui.painter().layout(
                        note,
                        theme::regular(text::SMALL),
                        overlay::FG,
                        (area.width() - 32.0).max(40.0),
                    );
                    let at = Pos2::new(
                        area.center().x - galley.size().x / 2.0,
                        area.max.y - galley.size().y - 64.0,
                    );
                    ui.painter().galley(at, galley, overlay::FG);
                }
                None if media::failed(ctx, state, &item.url) => {
                    ui.painter().text(
                        area.center(),
                        Align2::CENTER_CENTER,
                        format!("{} {}", icons::WARNING_CIRCLE, t("viewer.load_failed")),
                        theme::regular(size::ICON_SMALL),
                        overlay::FG,
                    );
                }
                None => {
                    let transfer = state.transfer(&item.url);
                    crate::transfer_ui::ring(ui, area.center(), 18.0, transfer, overlay::FG);
                    if let Some(pct) = transfer.and_then(|t| t.percent()) {
                        ui.painter().text(
                            area.center() + vec2(0.0, 36.0),
                            Align2::CENTER_CENTER,
                            tf("viewer.loading_pct", &[("pct", &pct.to_string())]),
                            theme::regular(text::SMALL),
                            overlay::FG,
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
                    ui.painter()
                        .rect_filled(band, CornerRadius::ZERO, overlay::SHADE);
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
                    theme::semibold(text::BODY),
                    overlay::FG,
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
                    theme::regular(text::CAPTION),
                    overlay::FG_DIM,
                );
                if button(ui, close, icons::X, t("viewer.close"), "close") {
                    closed = true;
                }
            }

            // The photo list: the thumbnails around the shown one; a click selects.
            if chrome && multi && strip_on && !reading {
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
                    crate::components::named_choice(&thumb, i == v.index, || {
                        let name = &v.items[i].name;
                        format!("{} {}, {name}", t("common.photo"), i + 1)
                    });
                    match media::texture(ui, state, &v.items[i].thumb_url) {
                        Some(tex) => crate::message_parts::paint_cover(ui, &tex, rect, 4.0),
                        None => {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(radius::SMALL),
                                overlay::FILL,
                            );
                        }
                    }
                    if i == v.index {
                        ui.painter().rect_stroke(
                            rect.expand(1.0),
                            CornerRadius::same(radius::SMALL),
                            Stroke::new(2.0, overlay::FG),
                            egui::StrokeKind::Outside,
                        );
                    } else if !thumb.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(radius::SMALL),
                            overlay::CONTROL_BG,
                        );
                    }
                    if thumb.clicked() {
                        v.select(i);
                    }
                }
            }

            // The footer, and the "more" menu over it.
            let mut groups = footer_groups(multi, strip_on, item.origin.is_some());
            if crate::ocr::engine(ctx).is_some() {
                groups[0].push(toolbar::tool(icons::TEXT_AA, t("ocr.copy_text"), "ocr"));
            }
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

            if crate::ocr::viewer::panel(ui, screen, screen.max.y - FOOTER) {
                // What it opens is drawn under the viewer.
                closed = true;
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
                Some("ocr") => {
                    crate::ocr::viewer::toggle(ctx, &item.url, v.turns[v.index]);
                    v.menu = false;
                }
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
        crate::ocr::viewer::stop(ctx);
        close(ctx);
    } else {
        ctx.data_mut(|d| d.insert_temp(id(), Some(v)));
    }
    action
}

mod toolbar;
use toolbar::{fit_footer, footer, footer_groups, menu_panel, touch_input};
#[cfg(test)]
mod tests;
