//! Whether the user is on a touchscreen right now, for the media viewers and the call screen:
//! touch gets bigger targets and gestures, a mouse keeps its sizes. The one place to swap for a
//! shared helper.

use egui::{Context, Event, Id};

/// The smallest side of a target for a finger, in points.
pub(crate) const TARGET: f32 = 44.0;

/// Whether the last input came from a finger. A mouse moving afterwards turns it off again, so
/// a laptop with a touchscreen follows whichever is in use.
pub(crate) fn active(ctx: &Context) -> bool {
    let id = Id::unique("zalor-touch-mode");
    let seen = ctx.input(|i| {
        let mut mouse = false;
        for event in &i.events {
            match event {
                // A finger also comes with pointer events: the touch wins.
                Event::Touch { .. } => return Some(true),
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::MouseWheel { .. } => {
                    mouse = true;
                }
                _ => {}
            }
        }
        mouse.then_some(false)
    });
    if let Some(touch) = seen {
        ctx.data_mut(|d| d.insert_temp(id, touch));
        return touch;
    }
    ctx.data(|d| d.get_temp(id)).unwrap_or_else(|| {
        cfg!(target_os = "android") || ctx.input(egui::InputState::has_touch_screen)
    })
}

/// The side of a target that is `mouse` points for a mouse.
pub(crate) fn target(ctx: &Context, mouse: f32) -> f32 {
    if active(ctx) {
        mouse.max(TARGET)
    } else {
        mouse
    }
}
