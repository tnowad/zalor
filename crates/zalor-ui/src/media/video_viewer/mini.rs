//! Picture in picture inside the window: the video in a corner, over the app, which stays
//! usable. It can be dragged out of the way, paused, opened again and closed.

use egui::{Area, Context, CornerRadius, Order, Rect, Sense, Vec2, vec2};

use super::{Session, fit};
use crate::i18n::t;
use crate::image_viewer::{BUTTON, button, id};
use crate::tokens::{overlay, radius, space};
use crate::{icons, input_mode};

/// Room left below for the composer.
const ABOVE: f32 = 96.0;

/// Room left above for the window's and the chat's bars.
const BELOW_BARS: f32 = 112.0;

/// Where the corner window goes for a video of `picture` size in `screen`, moved to `at` if it
/// was dragged, never leaving the screen. Until it is dragged it keeps off `taken`, the corner
/// window of a call, and off its controls.
pub(super) fn place(
    screen: Rect,
    picture: Vec2,
    at: Option<egui::Pos2>,
    button: f32,
    taken: Option<Rect>,
) -> Rect {
    let least = 3.0 * button + 4.0 * space::S;
    let width = (screen.width() * 0.4).clamp(least, least.max(320.0));
    let most = vec2(width, (screen.height() * 0.4).max(button * 2.0));
    let mut size = fit(picture, most);
    size.x = size.x.max(width);
    size.y = size.y.max(button + 2.0 * space::S);
    let mut corner = screen.max - vec2(size.x + space::L, size.y + ABOVE);
    if let Some(taken) = taken
        && Rect::from_min_size(corner, size).intersects(taken)
    {
        // Above the call; else beside it; else at the top left, under the bars.
        let above = taken.min.y - size.y - space::S;
        let beside = taken.min.x - size.x - space::S;
        corner = if above >= screen.min.y + BELOW_BARS {
            egui::pos2(corner.x, above)
        } else if beside >= screen.min.x {
            egui::pos2(beside, corner.y)
        } else {
            screen.min + vec2(space::S, BELOW_BARS)
        };
    }
    let min = at
        .unwrap_or(corner)
        .max(screen.min)
        .min((screen.max - size).max(screen.min));
    Rect::from_min_size(min, size)
}

/// Draws the corner window. Returns whether it was closed.
pub(super) fn show(ctx: &Context, s: &mut Session) -> bool {
    let screen = ctx.content_rect();
    let size = input_mode::target(ctx, BUTTON);
    let picture = s
        .texture
        .as_ref()
        .map_or(vec2(16.0, 9.0), egui::TextureHandle::size_vec2);
    let taken = crate::video_view::mini_on_screen(ctx);
    let rect = place(screen, picture, s.mini_at, size, taken);
    let mut closed = false;
    Area::new(id().with("video-mini-area"))
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let (rect, drag) = ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
            crate::components::named(&drag, || crate::i18n::t("a11y.full_player").to_owned());
            if drag.dragged() {
                s.mini_at = Some(rect.min + drag.drag_delta());
            }
            if drag.clicked() {
                s.mini = false;
            }
            let corner = CornerRadius::same(radius::CARD);
            ui.painter().rect_filled(rect, corner, overlay::STAGE);
            if let Some(texture) = &s.texture {
                let inner = Rect::from_center_size(rect.center(), fit(picture, rect.size()));
                egui::Image::new(texture).paint_at(ui, inner);
            }
            let row = |i: f32| {
                Rect::from_min_size(
                    rect.left_bottom() + vec2(space::S + i * (size + space::S), -(size + space::S)),
                    Vec2::splat(size),
                )
            };
            if let Some(p) = &mut s.player {
                p.set_volume(if s.muted { 0.0 } else { s.volume });
                let (icon, hint) = if p.is_playing() {
                    (icons::PAUSE, t("video.pause"))
                } else {
                    (icons::PLAY, t("video.play"))
                };
                if button(ui, row(0.0), icon, hint, "video-mini-play") {
                    p.toggle();
                }
            }
            let restore = t("video.restore");
            if button(
                ui,
                row(1.0),
                icons::ARROWS_OUT_SIMPLE,
                restore,
                "video-mini-restore",
            ) {
                s.mini = false;
            }
            if button(
                ui,
                row(2.0),
                icons::X,
                t("viewer.close"),
                "video-mini-close",
            ) {
                closed = true;
            }
        });
    closed
}

#[cfg(test)]
mod tests {
    use egui::{Pos2, pos2};

    use super::*;

    #[test]
    fn the_corner_window_keeps_off_the_minimized_call() {
        for (w, h) in [
            (320.0, 568.0),
            (360.0, 800.0),
            (800.0, 360.0),
            (1280.0, 800.0),
        ] {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
            // The call's tile: at least 140 wide, bottom right, upright or lying.
            let width: f32 = (w * 0.22_f32).clamp(140.0, 240.0);
            for tall in [width * 9.0 / 16.0, h * 0.4] {
                let call =
                    Rect::from_min_size(pos2(w - width - 16.0, h - tall - 56.0), vec2(width, tall));
                for picture in [vec2(16.0, 9.0), vec2(9.0, 16.0)] {
                    let r = place(screen, picture, None, 44.0, Some(call));
                    assert!(screen.contains_rect(r), "{w}x{h} {picture:?}: {r:?}");
                    assert!(
                        !r.intersects(call),
                        "{w}x{h} {picture:?}: {r:?} on {call:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_corner_window_stays_on_screen_and_holds_its_buttons() {
        for (w, h) in [(320.0, 568.0), (800.0, 360.0), (1280.0, 800.0)] {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
            for picture in [vec2(16.0, 9.0), vec2(9.0, 16.0)] {
                for at in [None, Some(pos2(-50.0, 5000.0))] {
                    let r = place(screen, picture, at, 44.0, None);
                    assert!(screen.contains_rect(r), "{w}x{h} {picture:?} {at:?}: {r:?}");
                    assert!(r.width() >= 3.0 * 44.0 && r.height() >= 44.0);
                }
            }
        }
    }
}
