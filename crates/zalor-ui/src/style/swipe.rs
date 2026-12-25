//! Swipe recognition: one finger's drag locks to an axis, follows the finger along it, and on
//! release is a swipe when it went far enough or was flicked. Pure (positions and seconds in,
//! a direction out), so anything draggable can use it: the picture viewer, the video player,
//! and later swipe-to-reply on messages.

use egui::{Pos2, Vec2, vec2};

/// Travel before the axis is chosen.
const SLOP: f32 = 10.0;
/// Travel along the axis that makes a swipe however slowly it was done.
pub(crate) const DISTANCE: f32 = 64.0;
/// Travel that is enough when it was a flick.
const FLICK_DISTANCE: f32 = 24.0;
/// Average speed of a flick, points per second.
const FLICK_SPEED: f32 = 500.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// A drag in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Swipe {
    start: Pos2,
    last: Pos2,
    started: f64,
    axis: Option<Axis>,
}

impl Swipe {
    /// A finger went down at `pos` at `time` seconds.
    pub(crate) fn new(pos: Pos2, time: f64) -> Self {
        Self {
            start: pos,
            last: pos,
            started: time,
            axis: None,
        }
    }

    /// The finger is at `pos`. The first move past the slop picks the axis for good.
    pub(crate) fn update(&mut self, pos: Pos2) {
        self.last = pos;
        let d = pos - self.start;
        if self.axis.is_none() && d.length() >= SLOP {
            self.axis = Some(if d.x.abs() >= d.y.abs() {
                Axis::Horizontal
            } else {
                Axis::Vertical
            });
        }
    }

    /// How far to move what is dragged: the travel along the locked axis.
    pub(crate) fn offset(&self) -> Vec2 {
        let d = self.last - self.start;
        match self.axis {
            Some(Axis::Horizontal) => vec2(d.x, 0.0),
            Some(Axis::Vertical) => vec2(0.0, d.y),
            None => Vec2::ZERO,
        }
    }

    /// The finger lifted at `time`: the swipe it made, if any. Dragging back to the start
    /// takes it back.
    pub(crate) fn release(self, time: f64) -> Option<Direction> {
        let offset = self.offset();
        let travel = offset.length();
        #[expect(clippy::cast_possible_truncation, reason = "a few seconds at most")]
        let seconds = (time - self.started).max(1.0 / 120.0) as f32;
        let flick = travel >= FLICK_DISTANCE && travel / seconds >= FLICK_SPEED;
        if travel < DISTANCE && !flick {
            return None;
        }
        Some(match self.axis? {
            Axis::Horizontal if offset.x < 0.0 => Direction::Left,
            Axis::Horizontal => Direction::Right,
            Axis::Vertical if offset.y < 0.0 => Direction::Up,
            Axis::Vertical => Direction::Down,
        })
    }
}

/// Whether the single tap noted in `pending` (when it happened) is due: it waits out the time in
/// which a second tap would make it a double tap. The caller clears `pending` on a double tap.
pub(crate) fn single_tap_due(ctx: &egui::Context, pending: &mut Option<f64>) -> bool {
    let Some(at) = *pending else {
        return false;
    };
    let now = ctx.input(|i| i.time);
    let delay = ctx.options(|o| o.input_options.max_double_click_delay);
    let left = delay - (now - at);
    if left > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        return false;
    }
    *pending = None;
    ctx.request_repaint();
    true
}

/// Whether the system took the finger away (no swipe then).
pub(crate) fn cancelled(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Touch {
                    phase: egui::TouchPhase::Cancel,
                    ..
                }
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::*;

    fn swipe(path: &[(f32, f32)], seconds: f64) -> Option<Direction> {
        let mut s = Swipe::new(pos2(100.0, 100.0), 0.0);
        for (x, y) in path {
            s.update(pos2(100.0 + x, 100.0 + y));
        }
        s.release(seconds)
    }

    #[test]
    fn long_drags_are_swipes_in_their_direction() {
        assert_eq!(swipe(&[(-80.0, 5.0)], 1.0), Some(Direction::Left));
        assert_eq!(swipe(&[(80.0, -5.0)], 1.0), Some(Direction::Right));
        assert_eq!(swipe(&[(3.0, 90.0)], 1.0), Some(Direction::Down));
        assert_eq!(swipe(&[(3.0, -90.0)], 1.0), Some(Direction::Up));
    }

    #[test]
    fn short_slow_drags_are_not_but_flicks_are() {
        assert_eq!(swipe(&[(40.0, 0.0)], 1.0), None);
        assert_eq!(swipe(&[(40.0, 0.0)], 0.05), Some(Direction::Right));
        assert_eq!(swipe(&[(8.0, 0.0)], 0.001), None, "a jittery tap");
    }

    #[test]
    fn the_axis_locks_at_the_first_move() {
        let mut s = Swipe::new(Pos2::ZERO, 0.0);
        s.update(pos2(4.0, 3.0));
        assert_eq!(s.offset(), Vec2::ZERO);
        s.update(pos2(20.0, 5.0));
        s.update(pos2(30.0, 200.0));
        assert_eq!(s.offset(), vec2(30.0, 0.0));
        assert_eq!(s.release(1.0), None, "the vertical travel does not count");
    }

    #[test]
    fn dragging_back_cancels() {
        assert_eq!(swipe(&[(-120.0, 0.0), (-10.0, 0.0)], 1.0), None);
    }
}
