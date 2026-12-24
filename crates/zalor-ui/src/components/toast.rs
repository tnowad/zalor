//! A short notice at the bottom of the window that goes away by itself.

use std::time::Duration;

use egui::{Align2, Context, Id, vec2};

/// How long a notice stays, in seconds.
pub const SECONDS: f64 = 3.0;

/// The notice a screen is showing, if any. Keep one in the screen's state.
#[derive(Default)]
pub struct Toast {
    shown: Option<(String, f64)>,
}

impl Toast {
    /// Shows `text` for [`SECONDS`] from `now` (`egui`'s input time), replacing any other.
    pub fn say(&mut self, text: impl Into<String>, now: f64) {
        self.shown = Some((text.into(), now + SECONDS));
    }

    #[cfg(test)]
    pub fn is_showing(&self) -> bool {
        self.shown.is_some()
    }

    /// Draws it; call once a frame. `id` must be unique among the screens that have one.
    pub fn show(&mut self, ctx: &Context, id: &str) {
        let now = ctx.input(|i| i.time);
        let Some((text, until)) = &self.shown else {
            return;
        };
        if now >= *until {
            self.shown = None;
            return;
        }
        egui::Area::new(Id::NULL.with(("toast", id)))
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -48.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width((ui.ctx().content_rect().width() - 48.0).min(400.0));
                    ui.add(egui::Label::new(text).wrap());
                });
            });
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}
