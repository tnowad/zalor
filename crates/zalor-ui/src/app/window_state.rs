//! The main window's saved placement (docs/stage2-ui.md §5).
//!
//! eframe's own `persist_window` is inert without its `persistence` feature, and it cannot cover
//! the document viewport the window lives in on Wayland, Windows and macOS. The app stores a
//! [`WindowState`] instead, reports changes through [`crate::DesktopHooks::window_state_changed`]
//! and passes it back in [`crate::LaunchOptions::window`].
//!
//! Geometry is kept in physical pixels (native scale × ui zoom), with the native scale it was
//! saved at: [`WindowState::builder_units`] turns it back into the egui points `ViewportBuilder`
//! takes. Wayland does not report a position (the compositor owns it), so `position` is `None`
//! there and only the size is restored.

use egui::{Pos2, Vec2};

/// The main window's normal placement, in physical pixels, plus the scale it was saved at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// Outer (frame) top-left in physical pixels. `None` on Wayland.
    pub position: Option<[i32; 2]>,
    /// Inner (content) size in physical pixels.
    pub size: [u32; 2],
    /// Native OS scale factor at save time ×1000 (1250 = 1.25).
    pub scale_milli: u16,
    /// Maximized at the last save.
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            position: None,
            size: [1280, 760],
            scale_milli: 1000,
            maximized: false,
        }
    }
}

impl WindowState {
    /// Clamps values from a hand-edited or corrupted settings file to something a window can use.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.size[0] = self.size[0].clamp(1, 16_384);
        self.size[1] = self.size[1].clamp(1, 16_384);
        self.scale_milli = self.scale_milli.clamp(500, 8000);
        // `unsigned_abs` so that a hand-edited i32::MIN does not overflow.
        if let Some([x, y]) = self.position
            && (x.unsigned_abs() > 100_000 || y.unsigned_abs() > 100_000)
        {
            self.position = None;
        }
        self
    }

    /// Units [`egui::ViewportBuilder`] takes: egui points = physical px / (current zoom * saved
    /// scale).
    #[expect(
        clippy::cast_precision_loss,
        reason = "pixel counts are far below 2^23, where f32 integers stop being exact"
    )]
    pub fn builder_units(&self, zoom: f32) -> (Option<Pos2>, Vec2) {
        let s = self.sanitized();
        let scale = (f32::from(s.scale_milli) / 1000.0) * zoom.max(0.1);
        let size = Vec2::new(s.size[0] as f32, s.size[1] as f32) / scale;
        let pos = s
            .position
            .map(|[x, y]| Pos2::new(x as f32, y as f32) / scale);
        (pos, size)
    }

    /// Update the normal geometry from live viewport info; skip minimized/fullscreen.
    ///
    /// `outer_min`, `inner_size` and `native_scale` come from [`egui::ViewportInfo`];
    /// `viewport_size` is [`egui::InputState::viewport_rect`]'s size, which Wayland does report
    /// even when the window's position does not. Both sizes are in egui points and are stored as
    /// physical pixels with `pixels_per_point` (the native scale times the ui zoom).
    #[expect(
        clippy::cast_sign_loss,
        reason = "sizes and the scale are checked non-negative before the unsigned cast"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "one field of the live viewport info per argument"
    )]
    pub fn observe(
        &mut self,
        outer_min: Option<Pos2>,
        inner_size: Option<Vec2>,
        viewport_size: Vec2,
        minimized: Option<bool>,
        maximized: Option<bool>,
        fullscreen: Option<bool>,
        native_scale: Option<f32>,
        pixels_per_point: f32,
    ) {
        if minimized == Some(true) {
            return;
        }
        let maximized = maximized.unwrap_or(false);
        let fullscreen = fullscreen.unwrap_or(false);
        if !maximized && !fullscreen {
            let size = inner_size
                .filter(|s| s.x > 0.0 && s.y > 0.0)
                .unwrap_or(viewport_size);
            if size.x > 0.0 && size.y > 0.0 {
                self.size = [
                    (size.x * pixels_per_point).round() as u32,
                    (size.y * pixels_per_point).round() as u32,
                ];
            }
            if let Some(pos) = outer_min {
                self.position = Some([
                    (pos.x * pixels_per_point).round() as i32,
                    (pos.y * pixels_per_point).round() as i32,
                ]);
            }
            if let Some(s) = native_scale.filter(|s| s.is_finite() && *s > 0.1) {
                self.scale_milli = (s * 1000.0).round() as u16;
            }
        }
        self.maximized = maximized;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_clamps_the_saved_geometry() {
        let state = WindowState {
            position: Some([100_001, -5]),
            size: [0, 99_999],
            scale_milli: 1,
            maximized: true,
        }
        .sanitized();
        assert_eq!(state.position, None);
        assert_eq!(state.size, [1, 16_384]);
        assert_eq!(state.scale_milli, 500);
        assert!(state.maximized);

        // The edge of the accepted range stays.
        let state = WindowState {
            position: Some([-100_000, 100_000]),
            ..WindowState::default()
        }
        .sanitized();
        assert_eq!(state.position, Some([-100_000, 100_000]));

        // A hand-edited i32::MIN does not overflow.
        let state = WindowState {
            position: Some([i32::MIN, 0]),
            ..WindowState::default()
        }
        .sanitized();
        assert_eq!(state.position, None);
    }

    #[test]
    fn builder_units_undo_the_saved_scale_and_zoom() {
        let state = WindowState {
            position: Some([200, 100]),
            size: [1000, 500],
            scale_milli: 2000,
            maximized: false,
        };
        let (pos, size) = state.builder_units(1.0);
        assert_eq!(pos, Some(Pos2::new(100.0, 50.0)));
        assert_eq!(size, Vec2::new(500.0, 250.0));
        // A larger ui zoom asks for fewer egui points, so the physical size stays the same.
        let (_, size) = state.builder_units(2.0);
        assert_eq!(size, Vec2::new(250.0, 125.0));
        // No position (Wayland) stays no position.
        let (pos, _) = WindowState::default().builder_units(1.0);
        assert_eq!(pos, None);
    }

    #[test]
    fn observe_records_normal_geometry_only() {
        let mut state = WindowState::default();
        state.observe(
            Some(Pos2::new(10.0, 20.0)),
            Some(Vec2::new(800.0, 600.0)),
            Vec2::new(800.0, 600.0),
            Some(false),
            Some(false),
            Some(false),
            Some(1.5),
            2.0,
        );
        assert_eq!(state.position, Some([20, 40]));
        assert_eq!(state.size, [1600, 1200]);
        assert_eq!(state.scale_milli, 1500);
        assert!(!state.maximized);

        // Minimized: nothing is recorded.
        state.observe(
            Some(Pos2::new(99.0, 99.0)),
            Some(Vec2::new(1.0, 1.0)),
            Vec2::new(1.0, 1.0),
            Some(true),
            Some(true),
            Some(false),
            None,
            2.0,
        );
        assert_eq!(state.position, Some([20, 40]));
        assert_eq!(state.size, [1600, 1200]);
        assert!(!state.maximized);

        // Maximized: the normal geometry is kept, the flag is set.
        state.observe(
            Some(Pos2::new(0.0, 0.0)),
            Some(Vec2::new(1.0, 1.0)),
            Vec2::new(1920.0, 1080.0),
            Some(false),
            Some(true),
            Some(false),
            Some(1.0),
            1.0,
        );
        assert_eq!(state.position, Some([20, 40]));
        assert_eq!(state.size, [1600, 1200]);
        assert!(state.maximized);

        // Wayland: no position or inner rect, but `viewport_rect` gives the size.
        let mut wayland = WindowState::default();
        wayland.observe(
            None,
            None,
            Vec2::new(900.0, 700.0),
            Some(false),
            None,
            None,
            Some(1.0),
            1.0,
        );
        assert_eq!(wayland.position, None);
        assert_eq!(wayland.size, [900, 700]);
    }
}
