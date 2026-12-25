//! The main window's saved placement (docs/architecture.md).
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

/// One screen, in physical pixels of the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub position: [i32; 2],
    pub size: [u32; 2],
}

/// How much of the title bar has to be on a screen for the window to be reachable.
const GRAB: [i64; 2] = [100, 10];
/// The height the title bar is taken to have.
const TITLE_BAR: i64 = 40;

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

    /// Drops a saved position that none of `monitors` shows enough of to drag the window by (a
    /// screen was unplugged or rearranged), leaving the place to the desktop. Returns whether
    /// the position stays. Without a list of screens nothing is changed.
    pub fn keep_on_screen(&mut self, monitors: &[Monitor]) -> bool {
        let Some([x, y]) = self.position else {
            return true;
        };
        let (x, y, w) = (i64::from(x), i64::from(y), i64::from(self.size[0]));
        let reachable = monitors.is_empty()
            || monitors.iter().any(|m| {
                let (mx, my) = (i64::from(m.position[0]), i64::from(m.position[1]));
                let (mw, mh) = (i64::from(m.size[0]), i64::from(m.size[1]));
                let across = (x + w).min(mx + mw) - x.max(mx);
                let down = (y + TITLE_BAR).min(my + mh) - y.max(my);
                across >= GRAB[0].min(w) && down >= GRAB[1]
            });
        if !reachable {
            self.position = None;
        }
        reachable
    }

    /// Where to put the window in the middle of the first screen.
    pub fn centred_on(&self, monitors: &[Monitor]) -> Option<[i32; 2]> {
        let m = monitors.first()?;
        let middle = |start: i32, room: u32, size: u32| {
            let free = i64::from(room.saturating_sub(size)) / 2;
            i32::try_from(i64::from(start) + free).unwrap_or(start)
        };
        Some([
            middle(m.position[0], m.size[0], self.size[0]),
            middle(m.position[1], m.size[1], self.size[1]),
        ])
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
    fn a_position_on_a_removed_screen_is_dropped() {
        let left = Monitor {
            position: [-1920, 0],
            size: [1920, 1080],
        };
        let main = Monitor {
            position: [0, 0],
            size: [2560, 1440],
        };
        let at = |x, y| WindowState {
            position: Some([x, y]),
            size: [1000, 700],
            ..WindowState::default()
        };
        let kept = |state: WindowState, screens: &[Monitor]| {
            let mut state = state;
            let kept = state.keep_on_screen(screens);
            assert_eq!(kept, state.position.is_some());
            kept
        };
        // On the second screen while it is there, not once it is gone.
        assert!(kept(at(-1500, 100), &[main, left]));
        assert!(!kept(at(-1500, 100), &[main]));
        // Half off an edge is still reachable; a sliver or a title bar above the top is not.
        assert!(kept(at(2000, 100), &[main]));
        assert!(!kept(at(2500, 100), &[main]));
        assert!(!kept(at(100, -100), &[main]));
        assert!(!kept(at(100, 1435), &[main]));
        // Nothing is known about the screens (Wayland): kept as it is.
        assert!(kept(at(9000, 9000), &[]));
        assert_eq!(at(0, 0).centred_on(&[main]), Some([780, 370]));
        assert_eq!(at(0, 0).centred_on(&[]), None);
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
