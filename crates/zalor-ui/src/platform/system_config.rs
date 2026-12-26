//! What a phone's settings say and winit does not pass on: the font size, dark mode and the
//! language. The activity reports them (`apps/zalor-android`), and the UI follows while it runs.
//! Nothing here is Android code, so that it is tested on the desktop.

use std::sync::{Mutex, PoisonError};

#[cfg(any(target_os = "android", test))]
use egui::{Context, RawInput, Theme};

use crate::i18n::{self, Lang};
#[cfg(any(target_os = "android", test))]
use crate::layout;

#[cfg(any(target_os = "android", test))]
/// The range of font sizes followed. Below it, buttons would become too small for a finger;
/// above it, too little of a screen is left.
const SCALE_MIN: f32 = 0.9;
#[cfg(any(target_os = "android", test))]
const SCALE_MAX: f32 = 1.3;
#[cfg(any(target_os = "android", test))]
/// Android's largest font size (200 %). Past what zooming the window can give, message text
/// alone grows to it.
const TEXT_MAX: f32 = 2.0;
#[cfg(any(target_os = "android", test))]
/// The smallest window the screens are laid out for, in points: its short and long side.
const SMALLEST: (f32, f32) = (320.0, 568.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemConfig {
    /// Android's `fontScale`: 1 is the default size.
    pub font_scale: f32,
    pub dark: bool,
    pub language: Lang,
    /// The window in density-independent pixels, without the system bars.
    pub width_dp: f32,
    pub height_dp: f32,
}

static CURRENT: Mutex<Option<SystemConfig>> = Mutex::new(None);

/// Takes what the system says now. Returns whether the language differs from the last report.
pub fn report(config: SystemConfig) -> bool {
    i18n::set_system_language(config.language);
    let before = CURRENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(config);
    before.is_none_or(|b| b.language != config.language)
}

/// The last report; `None` where nothing reports (the desktop and the web).
pub fn current() -> Option<SystemConfig> {
    *CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The language for a comma-separated list of tags in the user's order (`fr-FR,vi-VN`): the
/// first one the app has, else English.
pub fn language_of(tags: &str) -> Lang {
    tags.split(',')
        .find_map(|tag| match tag.trim().split(['-', '_']).next() {
            Some("vi") => Some(Lang::Vi),
            Some("en") => Some(Lang::En),
            _ => None,
        })
        .unwrap_or(Lang::En)
}

#[cfg(any(target_os = "android", test))]
/// How much larger than normal to draw for the system's `font_scale`, on top of the user's own
/// `zoom`: within the range followed, and never so large that the window has fewer points than
/// the smallest one laid out for.
pub(crate) fn scale_for(font_scale: f32, width_dp: f32, height_dp: f32, zoom: f32) -> f32 {
    if !font_scale.is_finite() || font_scale <= 0.0 {
        return 1.0;
    }
    let scale = font_scale.clamp(SCALE_MIN, SCALE_MAX);
    if scale <= 1.0 {
        return scale;
    }
    let short = width_dp.min(height_dp) / SMALLEST.0;
    let long = width_dp.max(height_dp) / SMALLEST.1;
    scale.min((short.min(long) / zoom).max(1.0))
}

/// Only the font size, as a view with no activity of its own hears of it.
pub fn report_font_scale(font_scale: f32) {
    let changed = CURRENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .is_some_and(|c| {
            std::mem::replace(&mut c.font_scale, font_scale).to_bits() != font_scale.to_bits()
        });
    if changed {
        crate::host::poke();
    }
}

#[cfg(any(target_os = "android", test))]
/// The zoom of a chat view `width_dp` wide: the user's zoom, the system's scale on top of it,
/// and what message text is enlarged by beyond both. As in the app, except that a view narrower
/// than the screen keeps at least as many points across as the app has, or [`SMALLEST`]'s.
/// `display` is the size of the view's screen in dp, (0, 0) where not known; the report's size
/// is that of the main window, which may be a narrow one beside this view.
pub(crate) fn surface_scale(
    config: Option<SystemConfig>,
    user_zoom: f32,
    width_dp: f32,
    display: (f32, f32),
) -> (f32, f32, f32) {
    let Some(config) = config else {
        return (user_zoom, 1.0, 1.0);
    };
    let (screen_width, screen_height) = screen_of(Some(config), display);
    let screen = screen_width.min(screen_height);
    let floor = SMALLEST.0.min(screen / user_zoom);
    let zoom = if floor > 0.0 {
        user_zoom.min((width_dp / floor).max(1.0))
    } else {
        user_zoom
    };
    // The screen's height, which the keyboard does not move.
    let wide = if screen_width > 0.0 {
        width_dp.min(screen_width)
    } else {
        width_dp
    };
    let scale = scale_for(config.font_scale, wide, screen_height, zoom);
    let rest = text_rest(config.font_scale, scale);
    (zoom, scale, rest)
}

#[cfg(any(target_os = "android", test))]
/// Puts [`surface_scale`] on a chat view's context, at once: its next pass is laid out so.
pub(crate) fn zoom_surface(
    ctx: &Context,
    config: Option<SystemConfig>,
    user_zoom: f32,
    width_dp: f32,
    display: (f32, f32),
) {
    let (screen_width, screen_height) = screen_of(config, display);
    // Of this thread, which draws this view.
    layout::set_large_screen(large(screen_width, screen_height));
    let (zoom, scale, rest) = surface_scale(config, user_zoom, width_dp, display);
    if (rest - layout::system_text_rest(ctx)).abs() > 0.001 {
        layout::set_system_text_rest(ctx, rest);
    }
    layout::set_system_scale(ctx, scale);
    // Not `set_zoom_factor`, which lays the next pass out in the last one's rectangle: the
    // view's rectangle is its own, and known here.
    ctx.options_mut(|o| o.zoom_factor = zoom * scale);
}

#[cfg(any(target_os = "android", test))]
/// The view's screen: `display`, or where that is not known the main window.
fn screen_of(config: Option<SystemConfig>, display: (f32, f32)) -> (f32, f32) {
    if display.0 > 0.0 && display.1 > 0.0 {
        display
    } else {
        config.map_or((0.0, 0.0), |c| (c.width_dp, c.height_dp))
    }
}

#[cfg(any(target_os = "android", test))]
/// Android's large screen: 600 dp each way.
fn large(width_dp: f32, height_dp: f32) -> bool {
    width_dp.min(height_dp) >= 600.0
}

#[cfg(any(target_os = "android", test))]
fn text_rest(font_scale: f32, scale: f32) -> f32 {
    if font_scale.is_finite() {
        (font_scale.min(TEXT_MAX) / scale).max(1.0)
    } else {
        1.0
    }
}

#[cfg(any(target_os = "android", test))]
/// Zooms `ctx` for the system's font size; the user's zoom stays as it is. Takes effect with
/// the next pass.
pub(crate) fn follow_font_scale(ctx: &Context, config: SystemConfig) {
    layout::set_large_screen(large(config.width_dp, config.height_dp));
    let zoom = layout::user_zoom(ctx);
    let scale = scale_for(config.font_scale, config.width_dp, config.height_dp, zoom);
    let rest = text_rest(config.font_scale, scale);
    if (rest - layout::system_text_rest(ctx)).abs() > 0.001 {
        layout::set_system_text_rest(ctx, rest);
        ctx.request_repaint();
    }
    if (scale - layout::system_scale(ctx)).abs() > 0.001 {
        layout::set_system_scale(ctx, scale);
        layout::set_user_zoom(ctx, zoom);
        ctx.request_repaint();
    }
}

#[cfg(any(target_os = "android", test))]
/// Tells egui the system's theme, which the theme setting "System" follows.
pub(crate) fn follow_theme(config: SystemConfig, raw_input: &mut RawInput) {
    raw_input.system_theme = Some(if config.dark {
        Theme::Dark
    } else {
        Theme::Light
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(font_scale: f32, dark: bool) -> SystemConfig {
        SystemConfig {
            font_scale,
            dark,
            language: Lang::En,
            width_dp: 411.0,
            height_dp: 843.0,
        }
    }

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.002, "{a} is not {b}");
    }

    #[test]
    fn the_font_size_is_followed_within_the_range_and_the_window() {
        close(scale_for(1.0, 411.0, 843.0, 1.0), 1.0);
        close(scale_for(1.15, 411.0, 843.0, 1.0), 1.15);
        close(scale_for(0.85, 411.0, 843.0, 1.0), 0.9);
        close(scale_for(2.0, 600.0, 1100.0, 1.0), 1.3);
        // A 360 dp phone has room for 320 points and no less, both ways up.
        close(scale_for(1.3, 360.0, 752.0, 1.0), 1.125);
        close(scale_for(1.3, 752.0, 360.0, 1.0), 1.125);
        close(scale_for(1.3, 320.0, 568.0, 1.0), 1.0);
        close(scale_for(1.3, 0.0, 0.0, 1.0), 1.0);
        close(scale_for(f32::NAN, 411.0, 843.0, 1.0), 1.0);
    }

    #[test]
    fn the_users_zoom_takes_its_room_first_and_is_never_reduced() {
        close(scale_for(1.3, 411.0, 843.0, 1.2), 1.07);
        close(scale_for(1.3, 411.0, 843.0, 2.0), 1.0);
    }

    #[test]
    fn the_zoom_follows_and_the_users_stays() {
        let ctx = Context::default();
        let frame = |config: SystemConfig| {
            for _ in 0..2 {
                ctx.run_ui(RawInput::default(), |ui| {
                    follow_font_scale(ui.ctx(), config);
                })
                .textures_delta
                .clear();
            }
        };
        ctx.set_zoom_factor(1.1);
        frame(config(1.15, false));
        close(ctx.zoom_factor(), 1.1 * 1.15);
        close(layout::user_zoom(&ctx), 1.1);
        frame(config(1.0, false));
        close(ctx.zoom_factor(), 1.1);
    }

    #[test]
    fn message_text_reaches_200_percent_where_the_window_cannot_zoom_that_far() {
        let ctx = Context::default();
        let frame = |font: f32| {
            for _ in 0..2 {
                ctx.run_ui(RawInput::default(), |ui| {
                    follow_font_scale(ui.ctx(), config(font, false));
                })
                .textures_delta
                .clear();
            }
            (
                layout::system_scale(&ctx),
                layout::system_text_rest(&ctx),
                crate::chat_prefs::message_scale(&ctx),
            )
        };
        let (zoom, rest, message) = frame(2.0);
        close(zoom * rest, 2.0);
        close(message, rest);
        close(frame(1.0).1, 1.0);
    }

    #[test]
    fn a_chat_view_is_zoomed_as_the_app_is_and_keeps_room_when_narrow() {
        let of =
            |font, user, width| surface_scale(Some(config(font, false)), user, width, (0.0, 0.0));
        // As wide as the screen: what the app does.
        for (font, user) in [(1.0, 1.0), (1.3, 1.2), (2.0, 2.0), (0.85, 0.8)] {
            let (zoom, scale, _) = of(font, user, 411.0);
            close(zoom, user);
            close(scale, scale_for(font, 411.0, 843.0, user));
        }
        // Narrower: the zoom gives way before the chat has fewer points than the app.
        close(of(1.0, 2.0, 360.0).0, 360.0 / 205.5);
        close(of(1.0, 1.5, 300.0).0, 300.0 / 274.0);
        close(of(1.0, 2.0, 180.0).0, 1.0);
        close(of(1.0, 0.8, 180.0).0, 0.8);
        // The system's font size still reaches the messages.
        let (zoom, scale, rest) = of(2.0, 1.0, 320.0);
        close(zoom * scale, 1.0);
        close(rest, 2.0);
        close(surface_scale(None, 1.5, 100.0, (0.0, 0.0)).0, 1.5);
        // A tablet, its app window a narrow one beside the chat: the tablet's size counts.
        let narrow = SystemConfig {
            width_dp: 220.0,
            height_dp: 752.0,
            ..config(1.3, false)
        };
        let (zoom, scale, _) = surface_scale(Some(narrow), 1.0, 700.0, (1280.0, 800.0));
        close(zoom, 1.0);
        close(scale, 1.3);
    }

    #[test]
    fn a_window_on_a_large_screen_splits_sooner_whatever_the_app_window_is() {
        use crate::layout::LayoutMode;
        let ctx = Context::default();
        let narrow = SystemConfig {
            width_dp: 220.0,
            ..config(1.0, false)
        };
        zoom_surface(&ctx, Some(narrow), 1.0, 673.0, (1280.0, 800.0));
        assert_eq!(LayoutMode::for_width(673.0), LayoutMode::Medium);
        // A phone's, also with a report of none.
        zoom_surface(&ctx, None, 1.0, 411.0, (411.0, 890.0));
        assert_eq!(LayoutMode::for_width(673.0), LayoutMode::Narrow);
    }

    #[test]
    fn the_system_theme_follows_the_phone_while_it_runs() {
        let ctx = Context::default();
        crate::theme::apply(&ctx);
        ctx.set_theme(egui::ThemePreference::System);
        for dark in [true, false, true] {
            let mut input = RawInput::default();
            follow_theme(config(1.0, dark), &mut input);
            ctx.run_ui(input, |_| {}).textures_delta.clear();
            assert_eq!(ctx.global_style().visuals.dark_mode, dark);
        }
    }

    #[test]
    fn the_language_is_the_first_of_the_phones_that_the_app_has() {
        assert_eq!(language_of("vi-VN"), Lang::Vi);
        assert_eq!(language_of("vi"), Lang::Vi);
        assert_eq!(language_of("fr-FR,vi-VN,en-US"), Lang::Vi);
        assert_eq!(language_of("en-GB,vi-VN"), Lang::En);
        assert_eq!(language_of("ja-JP"), Lang::En);
        assert_eq!(language_of(""), Lang::En);
    }
}
