//! Mouse or touch: an axis of its own, separate from the window's width ([`crate::layout`]).
//! A desktop window can be narrow and a tablet wide.
//!
//! The mode starts as touch on Android and mouse elsewhere. A touch switches to touch; pointer
//! or wheel input with no finger down switches back. A switch takes effect once nothing is
//! pressed, so targets never grow or shrink under a finger in the middle of a tap. It takes effect
//! in a pass of the window that got the input: another window's pass cannot see that press.

use std::sync::Arc;

use egui::{Context, Event, Id, ViewportId};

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
    /// The viewport whose input asked for `pending`.
    from: ViewportId,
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
            from: ViewportId::ROOT,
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
    crate::touch_guard::install(ctx);
    crate::touch_guard::style(ctx, mode(ctx));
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
    let viewport = ctx.viewport_id();
    if touched {
        (tracked.pending, tracked.from) = (InputMode::Touch, viewport);
        // At once, not when the mode changes: this press may be the long one.
        crate::touch_guard::long_press(ctx, true);
    } else if pointed && !finger_down {
        (tracked.pending, tracked.from) = (InputMode::Mouse, viewport);
    }
    if !finger_down && !pressed && tracked.from == viewport && tracked.mode != tracked.pending {
        tracked.mode = tracked.pending;
        crate::touch_guard::style(ctx, tracked.mode);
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

/// Whether the pointer in use right now is a finger, for reading a gesture in progress. Sizes
/// and layout follow [`mode`], which changes only once nothing is pressed.
pub(crate) fn touching(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Tracked>(key()))
        .unwrap_or_default()
        .pending
        == InputMode::Touch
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
        from: ViewportId::ROOT,
    };
    ctx.data_mut(|d| d.insert_temp(key(), tracked));
    crate::touch_guard::style(ctx, mode);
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, PointerButton, TouchPhase, ViewportInfo, pos2};

    /// A pass of another window cannot see a press in this one, so it must not apply its switch.
    #[test]
    fn another_window_does_not_switch_the_mode_under_a_finger() {
        let ctx = Context::default();
        install(&ctx);
        let pass = |viewport: ViewportId, events: Vec<Event>| {
            let input = egui::RawInput {
                viewport_id: viewport,
                viewports: std::iter::once((viewport, ViewportInfo::default())).collect(),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |_| {}).textures_delta.clear();
        };
        let tap = |phase, pressed| {
            let pos = pos2(10.0, 10.0);
            vec![
                Event::Touch {
                    device_id: egui::TouchDeviceId(0),
                    id: egui::TouchId(1),
                    phase,
                    pos,
                    force: None,
                },
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        pass(ViewportId::ROOT, tap(TouchPhase::Start, true));
        pass(ViewportId::from_hash_of("call"), Vec::new());
        assert_eq!(mode(&ctx), InputMode::Mouse);
        pass(ViewportId::ROOT, tap(TouchPhase::End, false));
        assert_eq!(mode(&ctx), InputMode::Touch);
    }
}
