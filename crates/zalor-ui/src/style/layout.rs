//! The responsive layout: which panes the main screen shows at a window width, and the layout
//! preferences that outlive the window (zoom, chat-list width).
//!
//! | Mode | Window width (points) | Panes |
//! |---|---|---|
//! | [`LayoutMode::Narrow`] | < [`NARROW_BELOW`] | one pane: the chat list *or* the open conversation (with a back button); a bottom nav bar instead of the rail; the info panel as a drawer |
//! | [`LayoutMode::Medium`] | up to [`WIDE_FROM`] | rail, resizable chat list and conversation; the info panel as a drawer |
//! | [`LayoutMode::Wide`] | ≥ [`WIDE_FROM`] | rail, chat list, conversation and the docked info panel |
//!
//! Widths are in points, so they follow the `HiDPI` scale and the zoom factor: zooming in on a
//! small screen moves to the narrower mode, as in a browser.

use egui::{Context, Key, KeyboardShortcut, Modifiers, Rangef};

use crate::{info_panel, rail};

/// Below this width the main screen shows a single pane.
pub const NARROW_BELOW: f32 = 720.0;
/// From this width the info panel docks beside the conversation.
pub const WIDE_FROM: f32 = 1180.0;
/// Below this window width a modal is a full-screen sheet.
pub const PHONE_DIALOG_BELOW: f32 = 600.0;
/// Below this window height there is little vertical room (a phone on its side): drop
/// decoration and let bodies scroll.
pub const SHORT_BELOW: f32 = 500.0;
/// The smallest window: a phone-sized column still works.
pub const MIN_WINDOW: [f32; 2] = [360.0, 420.0];
/// The narrowest the conversation gets beside the chat list.
pub const MIN_CONVERSATION: f32 = 360.0;
/// Chat-list width limits and default (the reference's list is ~345 px).
pub const LIST_MIN: f32 = 260.0;
pub const LIST_MAX: f32 = 480.0;
pub const LIST_DEFAULT: f32 = 345.0;
/// Height of the bottom nav bar in narrow mode.
pub const NAV_BAR_HEIGHT: f32 = 56.0;
/// Zoom limits and step, as in a browser.
pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 3.0;
pub const ZOOM_STEP: f32 = 0.1;

/// Below this a large screen (an unfolded phone, a small tablet) shows one pane; it has room for
/// two well before a window on a desktop is worth splitting.
#[cfg(any(target_os = "android", test))]
const LARGE_NARROW_BELOW: f32 = 660.0;

thread_local! {
    static NARROW: std::cell::Cell<f32> = const { std::cell::Cell::new(NARROW_BELOW) };
}

/// Says whether the screen is a large one (Android: 600 dp each way).
#[cfg(any(target_os = "android", test))]
pub(crate) fn set_large_screen(large: bool) {
    NARROW.set(if large {
        LARGE_NARROW_BELOW
    } else {
        NARROW_BELOW
    });
}

fn fold_id() -> egui::Id {
    egui::Id::unique("zalor-fold")
}

/// Where a hinge or fold running from top to bottom divides the window, in points from the left.
pub(crate) fn fold(ctx: &Context) -> Option<f32> {
    ctx.data(|d| d.get_temp(fold_id()))
}

#[cfg(any(target_os = "android", test))]
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "only a phone has a hinge")
)]
pub(crate) fn set_fold(ctx: &Context, at: Option<f32>) {
    if fold(ctx) == at {
        return;
    }
    ctx.data_mut(|d| {
        if let Some(at) = at {
            d.insert_temp(fold_id(), at);
        } else {
            d.remove::<f32>(fold_id());
        }
    });
    ctx.request_repaint();
}

fn table_id() -> egui::Id {
    egui::Id::unique("zalor-table")
}

/// Where a fold across a phone held half open on a table starts and ends, in points from the top.
pub(crate) fn table(ctx: &Context) -> Option<(f32, f32)> {
    ctx.data(|d| d.get_temp(table_id()))
}

#[cfg(any(target_os = "android", test))]
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "only a phone folds")
)]
pub(crate) fn set_table(ctx: &Context, at: Option<(f32, f32)>) {
    if table(ctx) == at {
        return;
    }
    ctx.data_mut(|d| {
        if let Some(at) = at {
            d.insert_temp(table_id(), at);
        } else {
            d.remove::<(f32, f32)>(table_id());
        }
    });
    ctx.request_repaint();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutMode {
    Narrow,
    Medium,
    Wide,
}

impl LayoutMode {
    /// The mode for a window `width` points wide.
    pub fn for_width(width: f32) -> Self {
        if width < NARROW.get() {
            Self::Narrow
        } else if width < WIDE_FROM {
            Self::Medium
        } else {
            Self::Wide
        }
    }

    /// One pane at a time, with a back button and a bottom nav bar.
    pub fn single_pane(self) -> bool {
        self == Self::Narrow
    }

    /// The info panel sits beside the conversation; otherwise it is a drawer over it.
    pub fn info_docked(self) -> bool {
        self == Self::Wide
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code, reason = "screens move to it one by one")]
pub enum HeightClass {
    Short,
    Regular,
}

impl HeightClass {
    /// The class for a window `height` points high.
    #[allow(dead_code, reason = "screens move to it one by one")]
    pub fn for_height(height: f32) -> Self {
        if height < SHORT_BELOW {
            Self::Short
        } else {
            Self::Regular
        }
    }
}

/// Whether modals are full-screen sheets in a window `width` points wide.
pub fn is_phone_dialog(width: f32) -> bool {
    width < PHONE_DIALOG_BELOW
}

/// The chat list's width range in a window `width` points wide: it never squeezes the
/// conversation (and in wide mode the docked info panel) below their minimum.
pub fn list_range(mode: LayoutMode, width: f32) -> Rangef {
    let info = if mode.info_docked() {
        info_panel::WIDTH
    } else {
        0.0
    };
    let max = (width - rail::WIDTH - info - MIN_CONVERSATION).clamp(LIST_MIN, LIST_MAX);
    Rangef::new(LIST_MIN, max)
}

/// Layout preferences the app keeps between runs (the app crate stores them; see
/// [`crate::DesktopHooks::prefs_changed`]).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    /// UI zoom on top of the display's scale factor; 1.0 is 100 %.
    pub zoom: f32,
    /// The chat list's width in points (medium and wide modes).
    pub chat_list_width: f32,
    /// The chat-list sidebar is collapsed (medium and wide modes; the rail stays).
    pub sidebar_collapsed: bool,
    /// The conversation info panel is open (docked in wide mode).
    pub info_open: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            chat_list_width: LIST_DEFAULT,
            sidebar_collapsed: false,
            info_open: true,
        }
    }
}

impl UiPrefs {
    /// The preferences with out-of-range values (a hand-edited file) brought back in range.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let zoom = if self.zoom.is_finite() {
            self.zoom.clamp(ZOOM_MIN, ZOOM_MAX)
        } else {
            1.0
        };
        let chat_list_width = if self.chat_list_width.is_finite() {
            self.chat_list_width.clamp(LIST_MIN, LIST_MAX)
        } else {
            LIST_DEFAULT
        };
        Self {
            zoom,
            chat_list_width,
            ..self
        }
    }
}

fn system_scale_id() -> egui::Id {
    egui::Id::unique("zalor-system-scale")
}

/// The part of the zoom factor that follows the system's font size (a phone); 1 elsewhere.
pub(crate) fn system_scale(ctx: &Context) -> f32 {
    ctx.data(|d| d.get_temp(system_scale_id())).unwrap_or(1.0)
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn set_system_scale(ctx: &Context, scale: f32) {
    ctx.data_mut(|d| d.insert_temp(system_scale_id(), scale));
}

fn text_rest_id() -> egui::Id {
    egui::Id::unique("zalor-system-text-rest")
}

/// What message text is enlarged by on top of the zoom, for a system font size the window has no
/// room to zoom to; 1 elsewhere.
pub(crate) fn system_text_rest(ctx: &Context) -> f32 {
    ctx.data(|d| d.get_temp(text_rest_id())).unwrap_or(1.0)
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn set_system_text_rest(ctx: &Context, rest: f32) {
    ctx.data_mut(|d| d.insert_temp(text_rest_id(), rest));
    crate::theme::set_text_scale(ctx, rest);
}

/// The zoom the user chose, which is what is shown, stepped and saved.
pub(crate) fn user_zoom(ctx: &Context) -> f32 {
    (ctx.zoom_factor() / system_scale(ctx) * 1000.0).round() / 1000.0
}

pub(crate) fn set_user_zoom(ctx: &Context, zoom: f32) {
    ctx.set_zoom_factor(zoom * system_scale(ctx));
}

/// `zoom` one step in (`steps` > 0) or out, rounded to the step and kept in range.
pub fn zoom_step(zoom: f32, steps: i8) -> f32 {
    let z = zoom + f32::from(steps) * ZOOM_STEP;
    ((z / ZOOM_STEP).round() * ZOOM_STEP).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// Ctrl/Cmd+Shift+`B` folds and unfolds the chat-list sidebar. Plain Ctrl+B stays the
/// composer's bold (the official client has no sidebar shortcut to copy). The shift is required,
/// so a plain Ctrl+B never reaches this, and the composer matches its keys exactly, so this
/// never makes text bold.
pub const SIDEBAR_SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::B);

/// Ctrl/Cmd `+`, `-` and `0` change the zoom (egui's own handling is turned off in
/// [`crate::launch`] so these run once per key, in the window that has focus).
pub fn zoom_keys(ctx: &Context) {
    let zoom_in = [
        KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus),
        KeyboardShortcut::new(Modifiers::COMMAND, Key::Equals),
    ];
    let reset = KeyboardShortcut::new(Modifiers::COMMAND, Key::Num0);
    let zoom_out = KeyboardShortcut::new(Modifiers::COMMAND, Key::Minus);
    let before = user_zoom(ctx);
    let mut zoom = before;
    ctx.input_mut(|i| {
        if i.consume_shortcut(&reset) {
            zoom = 1.0;
        }
        if zoom_in.iter().any(|s| i.consume_shortcut(s)) {
            zoom = zoom_step(zoom, 1);
        }
        if i.consume_shortcut(&zoom_out) {
            zoom = zoom_step(zoom, -1);
        }
    });
    if (zoom - before).abs() > f32::EPSILON {
        set_user_zoom(ctx, zoom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::responsive_tests::{SYSTEMS, command};

    /// A phone keeps these in a file of its own.
    #[test]
    fn the_layout_is_read_back_as_saved_and_kept_in_range() {
        let dir = std::env::temp_dir().join(format!("zalor-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("layout.json");
        assert_eq!(crate::stored::load::<UiPrefs>(&file), UiPrefs::default());
        let chosen = UiPrefs {
            zoom: 1.3,
            sidebar_collapsed: true,
            ..UiPrefs::default()
        };
        crate::stored::save(&file, &chosen).unwrap();
        assert_eq!(crate::stored::load::<UiPrefs>(&file), chosen);
        std::fs::write(&file, br#"{"zoom": 90.0}"#).unwrap();
        let read = crate::stored::load::<UiPrefs>(&file).sanitized();
        assert_eq!(read.zoom, ZOOM_MAX);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mode_by_width() {
        assert_eq!(LayoutMode::for_width(360.0), LayoutMode::Narrow);
        assert_eq!(LayoutMode::for_width(480.0), LayoutMode::Narrow);
        assert_eq!(LayoutMode::for_width(719.0), LayoutMode::Narrow);
        assert_eq!(LayoutMode::for_width(720.0), LayoutMode::Medium);
        assert_eq!(LayoutMode::for_width(1000.0), LayoutMode::Medium);
        assert_eq!(LayoutMode::for_width(1179.0), LayoutMode::Medium);
        assert_eq!(LayoutMode::for_width(1180.0), LayoutMode::Wide);
        assert_eq!(LayoutMode::for_width(3440.0), LayoutMode::Wide);
        assert!(LayoutMode::Narrow.single_pane());
        assert!(!LayoutMode::Medium.single_pane() && !LayoutMode::Medium.info_docked());
        assert!(LayoutMode::Wide.info_docked());
    }

    #[test]
    fn phone_and_short_thresholds() {
        assert!(is_phone_dialog(320.0) && is_phone_dialog(599.0));
        assert!(!is_phone_dialog(600.0));
        assert_eq!(HeightClass::for_height(499.0), HeightClass::Short);
        assert_eq!(HeightClass::for_height(500.0), HeightClass::Regular);
    }

    #[test]
    #[allow(clippy::float_cmp, reason = "exact constants and clamped values")]
    fn the_list_never_squeezes_the_conversation() {
        // Just above narrow: the list keeps its minimum, the conversation what is left.
        let r = list_range(LayoutMode::Medium, NARROW_BELOW);
        assert_eq!(r.min, LIST_MIN);
        assert!(NARROW_BELOW - rail::WIDTH - r.max >= MIN_CONVERSATION - 1.0 || r.max == LIST_MIN);
        // Roomy medium window: the full range.
        assert_eq!(list_range(LayoutMode::Medium, 1100.0).max, LIST_MAX);
        // Wide leaves room for the docked info panel too.
        let r = list_range(LayoutMode::Wide, WIDE_FROM);
        assert!(WIDE_FROM - rail::WIDTH - r.max - info_panel::WIDTH >= MIN_CONVERSATION - 1.0);
        assert_eq!(list_range(LayoutMode::Wide, 2560.0).max, LIST_MAX);
    }

    #[test]
    fn zoom_steps_round_and_clamp() {
        assert!((zoom_step(1.0, 1) - 1.1).abs() < 1e-6);
        assert!((zoom_step(1.0, -1) - 0.9).abs() < 1e-6);
        assert!((zoom_step(1.04, 1) - 1.1).abs() < 1e-6);
        assert!((zoom_step(ZOOM_MAX, 1) - ZOOM_MAX).abs() < 1e-6);
        assert!((zoom_step(ZOOM_MIN, -1) - ZOOM_MIN).abs() < 1e-6);
    }

    #[test]
    #[allow(clippy::float_cmp, reason = "exact constants and clamped values")]
    fn prefs_are_sanitized() {
        let p = UiPrefs {
            zoom: 40.0,
            chat_list_width: f32::NAN,
            ..UiPrefs::default()
        }
        .sanitized();
        assert_eq!(p.zoom, ZOOM_MAX);
        assert_eq!(p.chat_list_width, LIST_DEFAULT);
        assert_eq!(UiPrefs::default().sanitized(), UiPrefs::default());
    }

    /// Ctrl +, Ctrl - and Ctrl 0 change the context's zoom.
    #[test]
    fn zoom_shortcuts() {
        for os in SYSTEMS {
            let ctx = Context::default();
            ctx.set_os(os);
            let press = |key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: command(os),
            };
            // A new zoom factor takes effect at the start of the next pass.
            let frame = |events: Vec<egui::Event>| {
                for events in [events, Vec::new()] {
                    let input = egui::RawInput {
                        events,
                        ..Default::default()
                    };
                    ctx.run_ui(input, |ui| zoom_keys(ui.ctx()))
                        .textures_delta
                        .clear();
                }
                ctx.zoom_factor()
            };
            assert!((frame(vec![press(Key::Plus)]) - 1.1).abs() < 1e-6);
            assert!((frame(vec![press(Key::Equals)]) - 1.2).abs() < 1e-6);
            assert!((frame(vec![press(Key::Minus)]) - 1.1).abs() < 1e-6);
            assert!((frame(vec![press(Key::Num0)]) - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn a_large_screen_shows_two_panes_sooner() {
        assert_eq!(LayoutMode::for_width(673.0), LayoutMode::Narrow);
        set_large_screen(true);
        assert_eq!(LayoutMode::for_width(673.0), LayoutMode::Medium);
        assert_eq!(LayoutMode::for_width(411.0), LayoutMode::Narrow);
        set_large_screen(false);
        assert_eq!(LayoutMode::for_width(673.0), LayoutMode::Narrow);
    }
}
