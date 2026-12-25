//! A window with nothing happening, over ten made-up minutes: how often it draws.

use std::time::Duration;

use egui::{Context, RawInput, ViewportId};

use super::perf_tests::model_with;
use crate::app::UiApp;
use crate::model::SharedModel;

const WATCHED: f64 = 600.0;

struct Window {
    ctx: Context,
    app: UiApp,
    time: f64,
    focused: bool,
    minimized: bool,
}

impl Window {
    fn new(model: SharedModel) -> Self {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        Self {
            ctx,
            app: UiApp::new(model),
            time: 0.0,
            focused: true,
            minimized: false,
        }
    }

    /// One frame at the current time; returns when the next one was asked for.
    fn frame(&mut self) -> Duration {
        let mut input = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            time: Some(self.time),
            focused: self.focused,
            ..Default::default()
        };
        let root = input.viewports.entry(ViewportId::ROOT).or_default();
        root.focused = Some(self.focused);
        root.minimized = Some(self.minimized);
        let mut output = self.ctx.run_ui(input, |ui| self.app.draw(ui));
        output.textures_delta.clear();
        output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX)
    }

    /// Frames drawn in [`WATCHED`] seconds without any input or event, and what asked for the
    /// last few.
    fn idle(&mut self) -> (usize, Vec<String>) {
        // What opening it takes.
        for _ in 0..2000 {
            let next = self.frame();
            self.time += 1.0 / 60.0;
            if next > Duration::from_secs(1) {
                break;
            }
        }
        let end = self.time + WATCHED;
        let (mut frames, mut why) = (0, Vec::new());
        let mut next = self.frame();
        while next < Duration::from_secs_f64(end - self.time) {
            self.time += next.as_secs_f64().max(1.0 / 60.0);
            next = self.frame();
            frames += 1;
            if frames <= 4 {
                why.extend(self.ctx.repaint_causes().iter().map(ToString::to_string));
            }
        }
        (frames, why)
    }
}

/// A frame a minute at most; the one or two left are what opening a chat still owed.
#[test]
fn an_idle_window_hardly_ever_draws() {
    // What is open, whether zalor is the window in front, whether it is minimized.
    let states: [(&str, bool, bool, bool, usize); 6] = [
        ("a chat open", true, true, false, 2),
        // The pictures of the start page turn every six seconds while it is looked at.
        ("the start page", false, true, false, 101),
        (
            "a chat open, another window in front",
            true,
            false,
            false,
            2,
        ),
        (
            "the start page, another window in front",
            false,
            false,
            false,
            2,
        ),
        ("a chat open, minimized", true, false, true, 2),
        ("the start page, minimized", false, false, true, 2),
    ];
    for (what, open, focused, minimized, most) in states {
        let (model, _commands) = model_with(200);
        if !open {
            model.lock().state_mut().close_conversation();
        }
        let mut window = Window::new(model);
        window.focused = focused;
        window.minimized = minimized;
        let (frames, why) = window.idle();
        assert!(frames <= most, "{what}: {frames} frames, asked by {why:?}");
    }
}
