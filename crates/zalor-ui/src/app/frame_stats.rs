//! A frame-time debug overlay: how long drawing the window takes, how long the frame waited
//! for the model lock, and how many frames ran in the last second (which shows needless
//! repaints: an idle window should run none). F12 toggles it; `ZALOR_DEBUG_FPS=1` starts with it
//! shown.
//!
//! Showing the overlay does not cause repaints of its own, so the numbers stay honest.

use crate::tokens::{pad, radius, text};
use std::collections::VecDeque;
use std::time::Duration;

use egui::{Align2, Context, Key, Order, RichText, vec2};

/// Frames kept for the statistics.
const KEEP: usize = 240;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    /// When the frame ran (egui input time, seconds).
    at: f64,
    /// Time spent drawing, milliseconds.
    draw_ms: f32,
    /// Time spent waiting for the model lock, milliseconds.
    lock_ms: f32,
}

/// Statistics over the kept frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub last_ms: f32,
    pub avg_ms: f32,
    pub max_ms: f32,
    pub lock_max_ms: f32,
    /// Frames in the second before the newest one.
    pub frames_last_second: usize,
}

#[derive(Debug, Default)]
pub struct FrameStats {
    shown: bool,
    samples: VecDeque<Sample>,
}

impl FrameStats {
    /// Hidden unless `ZALOR_DEBUG_FPS` is set to something other than `0` or empty.
    pub fn from_env() -> Self {
        let shown = std::env::var("ZALOR_DEBUG_FPS").is_ok_and(|v| !v.is_empty() && v != "0");
        Self {
            shown,
            samples: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Records one frame.
    pub fn record(&mut self, at: f64, draw: Duration, lock_wait: Duration) {
        if self.samples.len() == KEEP {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            at,
            draw_ms: draw.as_secs_f32() * 1000.0,
            lock_ms: lock_wait.as_secs_f32() * 1000.0,
        });
    }

    pub fn summary(&self) -> Summary {
        let Some(last) = self.samples.back() else {
            return Summary::default();
        };
        let n = self.samples.len();
        let (sum, max, lock_max) = self.samples.iter().fold((0.0, 0.0_f32, 0.0_f32), |acc, s| {
            (
                acc.0 + s.draw_ms,
                acc.1.max(s.draw_ms),
                acc.2.max(s.lock_ms),
            )
        });
        #[expect(clippy::cast_precision_loss, reason = "at most KEEP samples")]
        let avg_ms = sum / n as f32;
        Summary {
            last_ms: last.draw_ms,
            avg_ms,
            max_ms: max,
            lock_max_ms: lock_max,
            frames_last_second: self.samples.iter().filter(|s| last.at - s.at < 1.0).count(),
        }
    }

    /// F12 toggles the overlay; then it is drawn if shown.
    pub fn show(&mut self, ctx: &Context) {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F12)) {
            self.shown = !self.shown;
        }
        if !self.shown {
            return;
        }
        let s = self.summary();
        egui::Area::new(egui::Id::unique("zalor-frame-stats"))
            .order(Order::Tooltip)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-8.0, -8.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(crate::tokens::overlay::SHADE_STRONG)
                    .corner_radius(radius::CONTROL)
                    .inner_margin(pad::M)
                    .show(ui, |ui| {
                        let line = |ui: &mut egui::Ui, text: String| {
                            ui.label(
                                RichText::new(text)
                                    .monospace()
                                    .size(crate::theme::scaled(text::BADGE))
                                    .color(crate::tokens::overlay::FG),
                            );
                        };
                        line(
                            ui,
                            format!(
                                "draw {:5.2} ms  avg {:5.2}  max {:5.2}",
                                s.last_ms, s.avg_ms, s.max_ms
                            ),
                        );
                        line(
                            ui,
                            format!(
                                "lock wait max {:5.2} ms  frames/s {:3}",
                                s.lock_max_ms, s.frames_last_second
                            ),
                        );
                        line(
                            ui,
                            format!(
                                "zoom {:.0} %  {:.2} px/pt  F12 hides",
                                ctx.zoom_factor() * 100.0,
                                ctx.pixels_per_point()
                            ),
                        );
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_over_recent_frames() {
        let mut stats = FrameStats::default();
        assert_eq!(stats.summary(), Summary::default());
        for i in 0..10_u32 {
            stats.record(
                f64::from(i) * 0.25,
                Duration::from_millis(u64::from(i)),
                Duration::from_micros(100),
            );
        }
        let s = stats.summary();
        assert!((s.last_ms - 9.0).abs() < 1e-3);
        assert!((s.max_ms - 9.0).abs() < 1e-3);
        assert!((s.avg_ms - 4.5).abs() < 1e-3);
        assert!((s.lock_max_ms - 0.1).abs() < 1e-3);
        // Frames at 1.5, 1.75, 2.0 and 2.25 s are within a second of the last.
        assert_eq!(s.frames_last_second, 4);
        for _ in 0..KEEP {
            stats.record(10.0, Duration::ZERO, Duration::ZERO);
        }
        assert_eq!(stats.samples.len(), KEEP);
    }

    #[test]
    fn f12_toggles_the_overlay() {
        let ctx = Context::default();
        let mut stats = FrameStats::default();
        let f12 = egui::Event::Key {
            key: Key::F12,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let frame = |events, stats: &mut FrameStats| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| stats.show(ui.ctx()))
                .textures_delta
                .clear();
        };
        frame(vec![f12.clone()], &mut stats);
        assert!(stats.shown());
        frame(Vec::new(), &mut stats);
        assert!(stats.shown());
        frame(vec![f12], &mut stats);
        assert!(!stats.shown());
    }
}
