//! The in-app image viewer: a full-window overlay with the picture at full size, zoom (wheel,
//! buttons, `+`/`-`/`0`), drag to pan, previous/next through the conversation's pictures
//! (arrows, buttons), save and open in the browser. Escape or the × closes it.
//!
//! The viewer keeps its state in the egui context, so any widget can [`open`] it; the app calls
//! [`show`] once per frame and turns [`ViewerAction`]s into commands.

use crate::i18n::t;
use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Id, Key, Order, Pos2, Rect, Sense, Ui, Vec2,
    vec2,
};
use zalor_model::State;

use crate::{icons, media, theme};

/// A picture the viewer can show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerItem {
    /// The full-size picture.
    pub url: String,
    /// A file name for saving.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerAction {
    /// Save the picture into the downloads folder.
    Save { url: String, name: String },
}

#[derive(Clone, Debug, PartialEq)]
struct Viewer {
    items: Vec<ViewerItem>,
    index: usize,
    /// 1 = fit to the window.
    zoom: f32,
    pan: Vec2,
}

const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 8.0;
pub(crate) const BUTTON: f32 = 40.0;

pub(crate) fn id() -> Id {
    Id::unique("zalor-image-viewer")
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
                items,
                index,
                zoom: 1.0,
                pan: Vec2::ZERO,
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

fn viewer(ctx: &Context) -> Option<Viewer> {
    ctx.data(|d| d.get_temp::<Option<Viewer>>(id()).flatten())
}

impl Viewer {
    fn step(&mut self, by: isize) {
        let n = self.items.len().cast_signed();
        self.index = (self.index.cast_signed() + by)
            .rem_euclid(n)
            .cast_unsigned();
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

/// Draws the viewer if it is open. Returns what the user asked for.
#[expect(
    clippy::too_many_lines,
    reason = "the overlay: input, picture, toolbar and arrows"
)]
pub fn show(ctx: &Context, state: &State) -> Option<ViewerAction> {
    let mut v = viewer(ctx)?;
    let mut action = None;
    let mut closed = false;
    let screen = ctx.content_rect();
    egui::Area::new(id().with("area"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let backdrop = ui.interact(screen, id().with("backdrop"), Sense::click_and_drag());
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(235));
            let item = v.items[v.index].clone();
            let area = screen.shrink2(vec2(72.0, 64.0));

            // Input: keys, wheel zoom, drag to pan.
            ui.input(|i| {
                if i.key_pressed(Key::Escape) {
                    closed = true;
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
                if backdrop.hovered() && i.smooth_scroll_delta.y != 0.0 {
                    v.zoom_by((i.smooth_scroll_delta.y * 0.003).exp());
                }
            });
            if backdrop.dragged() {
                v.pan += backdrop.drag_delta();
            }
            if backdrop.double_clicked() {
                if (v.zoom - 1.0).abs() < f32::EPSILON {
                    v.zoom_by(2.0);
                } else {
                    v.zoom = 1.0;
                    v.pan = Vec2::ZERO;
                }
            }

            // The picture: full size when decoded, the inline one meanwhile.
            let texture = media::full_texture(ctx, state, &item.url);
            match texture {
                Some(texture) => {
                    let size = fitted(texture.size_vec2(), area.size(), v.zoom);
                    let rect = Rect::from_center_size(area.center() + v.pan, size);
                    egui::Image::new(&texture).paint_at(ui, rect);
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
                    let spinner = Rect::from_center_size(area.center(), Vec2::splat(32.0));
                    egui::Spinner::new()
                        .color(Color32::WHITE)
                        .paint_at(ui, spinner);
                }
            }

            // Top bar: position and name on the left, actions on the right.
            let label = if v.items.len() > 1 {
                format!("{} / {}  {}", v.index + 1, v.items.len(), item.name)
            } else {
                item.name.clone()
            };
            ui.painter().text(
                screen.min + vec2(20.0, 28.0),
                Align2::LEFT_CENTER,
                label,
                theme::regular(14.0),
                Color32::WHITE,
            );
            let mut x = screen.max.x - 16.0 - BUTTON;
            let mut next_button = |icon: &str, hint: &str, salt: &str| {
                let rect =
                    Rect::from_min_size(Pos2::new(x, screen.min.y + 8.0), Vec2::splat(BUTTON));
                x -= BUTTON + 8.0;
                button(ui, rect, icon, hint, salt)
            };
            if next_button(icons::X, t("viewer.close"), "close") {
                closed = true;
            }
            if next_button(icons::FLOPPY_DISK, t("common.save_downloads"), "save") {
                action = Some(ViewerAction::Save {
                    url: item.url.clone(),
                    name: item.name.clone(),
                });
            }
            if next_button(icons::ARROW_SQUARE_OUT, t("common.open_browser"), "browser") {
                ctx.open_url(egui::OpenUrl::new_tab(&item.url));
            }
            if next_button(icons::MAGNIFYING_GLASS_PLUS, t("viewer.zoom_in"), "zoom-in") {
                v.zoom_by(1.25);
            }
            if next_button(
                icons::MAGNIFYING_GLASS_MINUS,
                t("viewer.zoom_out"),
                "zoom-out",
            ) {
                v.zoom_by(0.8);
            }

            if v.items.len() > 1 {
                let mid = screen.center().y;
                let prev = Rect::from_center_size(
                    Pos2::new(screen.min.x + 36.0, mid),
                    Vec2::splat(BUTTON),
                );
                let next = Rect::from_center_size(
                    Pos2::new(screen.max.x - 36.0, mid),
                    Vec2::splat(BUTTON),
                );
                if button(ui, prev, icons::CARET_LEFT, t("viewer.prev"), "prev") {
                    v.step(-1);
                }
                if button(ui, next, icons::CARET_RIGHT, t("viewer.next"), "next") {
                    v.step(1);
                }
            }
        });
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
            })
            .collect()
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
        let mut v = Viewer {
            items: items(3),
            index: 0,
            zoom: 3.0,
            pan: vec2(5.0, 5.0),
        };
        v.step(-1);
        assert_eq!((v.index, v.zoom, v.pan), (2, 1.0, Vec2::ZERO));
        v.step(1);
        assert_eq!(v.index, 0);
        v.zoom_by(100.0);
        assert!((v.zoom - MAX_ZOOM).abs() < f32::EPSILON);
    }

    /// Opens, draws headless (spinner while loading; keys move and close), and closes.
    #[test]
    fn draws_headless_and_follows_keys() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let state = State::new();
        open(&ctx, items(3), 1);
        let key = |k: Key| egui::RawInput {
            events: vec![egui::Event::Key {
                key: k,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(show(ui.ctx(), &state), None);
        });
        out.textures_delta.clear();
        assert_eq!(current(&ctx).map(|i| i.name).as_deref(), Some("1.jpg"));
        ctx.run_ui(key(Key::ArrowRight), |ui| {
            show(ui.ctx(), &state);
        })
        .textures_delta
        .clear();
        assert_eq!(current(&ctx).map(|i| i.name).as_deref(), Some("2.jpg"));
        ctx.run_ui(key(Key::Escape), |ui| {
            show(ui.ctx(), &state);
        })
        .textures_delta
        .clear();
        assert_eq!(current(&ctx), None);
    }
}
