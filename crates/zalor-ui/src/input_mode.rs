//! Mouse or touch: an axis of its own, separate from the window's width ([`crate::layout`]).
//! A desktop window can be narrow and a tablet wide.
//!
//! The mode starts as touch on Android and mouse elsewhere. A touch switches to touch; pointer
//! or wheel input with no finger down switches back. A switch takes effect once nothing is
//! pressed, so targets never grow or shrink under a finger in the middle of a tap.

use std::sync::Arc;

use egui::{Context, Event, Id};

use crate::tokens::size::TOUCH_TARGET;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputMode {
    Mouse,
    Touch,
}

#[derive(Clone, Copy)]
struct Tracked {
    mode: InputMode,
    pending: InputMode,
}

impl Default for Tracked {
    fn default() -> Self {
        let mode = if cfg!(target_os = "android") {
            InputMode::Touch
        } else {
            InputMode::Mouse
        };
        Self {
            mode,
            pending: mode,
        }
    }
}

fn key() -> Id {
    Id::NULL.with("zalor-input-mode")
}

/// Starts watching `ctx`'s input. [`crate::theme::apply`] calls it; calling it again does
/// nothing.
pub fn install(ctx: &Context) {
    let flag = key().with("installed");
    if ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(flag), true)) {
        return;
    }
    ctx.on_begin_pass("zalor-input-mode", Arc::new(|ui| update(ui.ctx())));
}

fn update(ctx: &Context) {
    let (touched, pointed, finger_down, pressed) = ctx.input(|i| {
        (
            i.events.iter().any(|e| matches!(e, Event::Touch { .. })),
            i.events.iter().any(|e| {
                matches!(
                    e,
                    Event::PointerMoved(_) | Event::PointerButton { .. } | Event::MouseWheel { .. }
                )
            }),
            i.any_touches(),
            i.pointer.any_down(),
        )
    });
    let mut tracked: Tracked = ctx.data(|d| d.get_temp(key())).unwrap_or_default();
    // A touch also arrives as pointer events, so it is checked first.
    if touched {
        tracked.pending = InputMode::Touch;
    } else if pointed && !finger_down {
        tracked.pending = InputMode::Mouse;
    }
    if !finger_down && !pressed && tracked.mode != tracked.pending {
        tracked.mode = tracked.pending;
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(key(), tracked));
}

/// The mode in use.
pub fn mode(ctx: &Context) -> InputMode {
    ctx.data(|d| d.get_temp::<Tracked>(key()))
        .unwrap_or_default()
        .mode
}

pub fn is_touch(ctx: &Context) -> bool {
    mode(ctx) == InputMode::Touch
}

/// Sets the mode until the next input says otherwise (tests, and hosts that know better).
#[allow(dead_code, reason = "used by tests")]
pub fn set(ctx: &Context, mode: InputMode) {
    let tracked = Tracked {
        mode,
        pending: mode,
    };
    ctx.data_mut(|d| d.insert_temp(key(), tracked));
}

/// The side of an interactive target that is `compact` points with a mouse: at least
/// [`TOUCH_TARGET`] in touch mode.
pub fn target(ctx: &Context, compact: f32) -> f32 {
    if is_touch(ctx) {
        compact.max(TOUCH_TARGET)
    } else {
        compact
    }
}
