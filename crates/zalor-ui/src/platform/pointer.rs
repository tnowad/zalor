//! Fingers and a mouse as `InputLayer.java` reports them, as egui's input. winit on Android knows
//! touches only: it drops the hover, the other buttons and the wheel, so while a mouse or a
//! screen reader is there the layer takes the pointer and it comes this way.

use egui::{Event, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, pos2, vec2};

/// How far one step of a mouse wheel scrolls, in points.
const WHEEL_STEP: f32 = 48.0;

/// What `InputLayer.java` sends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Raw {
    pub kind: i32,
    /// In the window's pixels.
    pub x: f32,
    pub y: f32,
    /// The finger, or the mouse button (0 primary, 1 secondary, 2 middle).
    pub id: i32,
    /// The wheel's steps.
    pub dx: f32,
    pub dy: f32,
    /// Bit 1 Ctrl, 2 Shift, 4 Alt.
    pub modifiers: i32,
}

pub(crate) mod kind {
    pub const TOUCH_DOWN: i32 = 0;
    pub const TOUCH_MOVE: i32 = 1;
    pub const TOUCH_UP: i32 = 2;
    pub const TOUCH_CANCEL: i32 = 3;
    pub const MOUSE_MOVE: i32 = 4;
    pub const MOUSE_DOWN: i32 = 5;
    pub const MOUSE_UP: i32 = 6;
    pub const MOUSE_GONE: i32 = 7;
    pub const WHEEL: i32 = 8;
}

/// Which finger stands for the pointer.
#[derive(Default)]
pub(crate) struct Pointers {
    primary: Option<i32>,
}

impl Pointers {
    /// Adds what `raw` means to `events`; `ppp` is pixels per point.
    pub fn push(&mut self, raw: Raw, ppp: f32, events: &mut Vec<Event>) {
        if !(raw.x.is_finite() && raw.y.is_finite() && ppp > 0.0) {
            return;
        }
        let pos = pos2(raw.x / ppp, raw.y / ppp);
        let modifiers = modifiers(raw.modifiers);
        let button = |button, pressed| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        };
        let which = match raw.id {
            1 => PointerButton::Secondary,
            2 => PointerButton::Middle,
            _ => PointerButton::Primary,
        };
        match raw.kind {
            kind::TOUCH_DOWN => {
                events.push(touch(raw.id, TouchPhase::Start, pos));
                if self.primary.is_none() {
                    self.primary = Some(raw.id);
                    events.push(Event::PointerMoved(pos));
                    events.push(button(PointerButton::Primary, true));
                }
            }
            kind::TOUCH_MOVE => {
                events.push(touch(raw.id, TouchPhase::Move, pos));
                if self.primary == Some(raw.id) {
                    events.push(Event::PointerMoved(pos));
                }
            }
            kind::TOUCH_UP | kind::TOUCH_CANCEL => {
                let lifted = raw.kind == kind::TOUCH_UP;
                let phase = if lifted {
                    TouchPhase::End
                } else {
                    TouchPhase::Cancel
                };
                events.push(touch(raw.id, phase, pos));
                if self.primary == Some(raw.id) {
                    self.primary = None;
                    if lifted {
                        events.push(button(PointerButton::Primary, false));
                    }
                    events.push(Event::PointerGone);
                }
            }
            kind::MOUSE_MOVE => events.push(Event::PointerMoved(pos)),
            kind::MOUSE_DOWN | kind::MOUSE_UP => {
                events.push(Event::PointerMoved(pos));
                events.push(button(which, raw.kind == kind::MOUSE_DOWN));
            }
            kind::MOUSE_GONE => events.push(Event::PointerGone),
            kind::WHEEL if raw.dx.is_finite() && raw.dy.is_finite() => {
                events.push(Event::PointerMoved(pos));
                events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(raw.dx, raw.dy).clamp(vec2(-20.0, -20.0), vec2(20.0, 20.0))
                        * WHEEL_STEP,
                    phase: TouchPhase::Move,
                    modifiers,
                    source: egui::MouseWheelSource::Wheel,
                });
            }
            _ => {}
        }
    }
}

pub(crate) fn modifiers(bits: i32) -> Modifiers {
    Modifiers {
        ctrl: bits & 1 != 0,
        command: bits & 1 != 0,
        shift: bits & 2 != 0,
        alt: bits & 4 != 0,
        mac_cmd: false,
    }
}

fn touch(id: i32, phase: TouchPhase, pos: Pos2) -> Event {
    Event::Touch {
        device_id: TouchDeviceId(0),
        id: TouchId::from(u64::from(id.unsigned_abs())),
        phase,
        pos,
        force: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pointers: &mut Pointers, kinds: &[(i32, i32)]) -> Vec<Event> {
        let mut events = Vec::new();
        for &(kind, id) in kinds {
            let raw = Raw {
                kind,
                x: 20.0,
                y: 40.0,
                id,
                dx: 0.0,
                dy: -1.0,
                modifiers: 0,
            };
            pointers.push(raw, 2.0, &mut events);
        }
        events
    }

    /// Clicks, other clicks and scrolling of a button that fills the window.
    fn clicks(frames: &[Vec<Event>]) -> (u32, u32, f32) {
        let ctx = egui::Context::default();
        let (mut left, mut right, mut scrolled) = (0, 0, 0.0);
        for events in [Vec::new()].iter().chain(frames) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0))),
                events: events.clone(),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let all = ui.add_sized(vec2(90.0, 90.0), egui::Button::new("x"));
                left += u32::from(all.clicked());
                right += u32::from(all.secondary_clicked());
                scrolled += ui.input(|i| i.smooth_scroll_delta().y);
            })
            .textures_delta
            .clear();
        }
        (left, right, scrolled)
    }

    #[test]
    fn a_tap_the_other_button_and_the_wheel_reach_widgets() {
        let p = &mut Pointers::default();
        let tap = [
            run(p, &[(kind::TOUCH_DOWN, 0)]),
            run(p, &[(kind::TOUCH_UP, 0)]),
        ];
        assert_eq!(clicks(&tap).0, 1);
        let right = [
            run(p, &[(kind::MOUSE_DOWN, 1)]),
            run(p, &[(kind::MOUSE_UP, 1)]),
        ];
        assert_eq!(clicks(&right), (0, 1, 0.0));
        assert!(clicks(&[run(p, &[(kind::WHEEL, 0)])]).2 < 0.0);
    }

    #[test]
    fn a_cancelled_touch_does_not_click_and_a_second_finger_is_no_pointer() {
        let p = &mut Pointers::default();
        let cancelled = [
            run(p, &[(kind::TOUCH_DOWN, 0)]),
            run(p, &[(kind::TOUCH_CANCEL, 0)]),
        ];
        assert_eq!(clicks(&cancelled).0, 0);
        let two = run(p, &[(kind::TOUCH_DOWN, 0), (kind::TOUCH_DOWN, 1)]);
        let buttons = two
            .iter()
            .filter(|e| matches!(e, Event::PointerButton { .. }))
            .count();
        assert_eq!(buttons, 1);
        assert!(matches!(two.last(), Some(Event::Touch { .. })));
    }
}
