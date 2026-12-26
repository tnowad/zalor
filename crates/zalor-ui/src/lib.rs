//! zalor desktop UI.
//!
//! The only zalor crate that depends on egui or eframe (docs/architecture.md). The app crate
//! creates a [`SharedModel`] (a [`zalor_model::State`] behind a mutex) and a [`ModelThread`] that
//! applies [`zalor_model::ClientEvent`]s to it, then calls [`launch`], which runs [`UiApp`] on the
//! main thread. [`zalor_model::Command`]s go out through a [`CommandSink`]. The app crate never
//! touches egui types.
//!
//! egui and eframe come from the storytold fork pinned in the root `Cargo.toml`
//! (`[patch.crates-io]`), for its Vietnamese IME patches and its windowless root, which is what
//! lets the window close to the tray on Wayland.

mod account;
mod app;
pub mod attach;
mod calls;
mod chats;
mod components;
mod contacts;
mod conversation;
pub mod diagnostics;
pub mod export_ui;
mod gallery;
mod groups;
pub mod host;
pub mod i18n;
mod leaving;
mod locale_fmt;
mod media;
mod messages;
mod ocr;
pub mod picture;
pub mod platform;
pub use platform::desktop_facts;
mod search;
mod settings;
mod shell;
mod stickers;
mod style;
mod time_fmt;
#[cfg(test)]
mod ui_guard_tests;
#[cfg(test)]
mod ui_tests;
mod writing;

// Public modules keep their paths.
pub use account::account_prefs;
pub use account::app_lock_ui;
pub(crate) use account::idle_lock;
pub use account::restored_lock;
pub use app::keymap;
pub use app::shortcuts;
#[cfg(not(target_arch = "wasm32"))]
pub use attach::set_temp_dir;
pub use calls::call_devices_ui;
pub use chat_prefs::ChatPrefs;
pub use emoji_picker::KeptEmoji;
pub use gallery::GalleryPrefs;
pub use media::autoplay::set_autoplay_restriction;
pub use messages::expired_ui;
pub use messages::system_line;
pub use msg_menu::set_double_click_reply;
pub use ocr::set_engine as set_ocr_engine;
#[cfg(not(target_arch = "wasm32"))]
pub use platform::files::calendar_dir;
#[cfg(not(target_arch = "wasm32"))]
pub use platform::files::uri::path_from_uri;
pub use settings::app_prefs;
pub use settings::desktop_prefs;
pub use settings::screenshot_keys;
pub use shell::call_surface;
pub use shell::chat_heads;
pub use shell::home_view;
#[cfg(target_os = "android")]
pub use shell::jni_policy;
pub use shell::mobile_notify;
pub use shell::mute;
pub use shell::notify_faces;
pub use shell::notify_rules;
pub use style::contrast;
pub use style::fonts;
pub use style::icons;
pub use style::look;
pub use style::theme;
pub use style::zalo_icons;

// Every module is also named at the crate root (`crate::chat_list`), wherever its folder is.
use account::{
    account_security_ui, catalog_ui, login, my_profile_ui, ownerless, password_ui,
    profile_media_ui, switcher,
};
use app::{frame_stats, lifecycle, model, window_state, wiring};
use calls::{call_bar, call_text, group_call_add, video_view};
use chats::{
    banners, busy_ui, catch_up, chat_list, chat_list_menu, chat_select, collections_ui, favorites,
    folder_dialog, hidden_chats, my_docs_picker, my_docs_ui, noti_center, pin_limit, rail,
    reversal, row_dialogs, snooze, starred_list, sync_suggest, undo_delete, welcome,
};
use conversation::{
    chat_bg, composer, e2ee, info_panel, jump_buttons, last_pos, pin_banner, presence, sharing_ui,
    special_chat, vanish_ui,
};
pub use diagnostics::device_check::{Answers, DeviceProbe, Part, set_device_probe};
use groups::{group_admin, group_invite, group_tools, member_dialog, new_group, todo_ui};
#[cfg(not(target_arch = "wasm32"))]
use media::video_viewer;
#[cfg(not(target_arch = "wasm32"))]
pub use media::video_viewer::float::{
    Float, VideoButton, VideoHost, VideoShown, install_video_host, video_button, video_hidden,
};
#[cfg(any(target_os = "android", test))]
use media::voice_remote;
#[cfg(target_os = "android")]
pub use media::voice_remote::{HandBack, Offered, ask_next, hand_back, left_alone, offered};
use media::{avatar, image_viewer, qr, qr_scan, voice, voice_rec, voice_text_ui};
/// What a voice message is called outside the app: never whose it is.
#[cfg(any(target_os = "android", test))]
pub fn voice_title() -> String {
    i18n::t("chat.voice_message").to_owned()
}
use messages::{
    card_actions, describe, forward_dialog, log_extras, log_geometry, message_log, message_parts,
    msg_dialogs, msg_menu, msg_select, multi_actions, picker, place_ui, reaction_burst, reactions,
    seen_dialog, send_to, speech_ui, template_card, transfer_ui, translate_ui, urgency_ui,
    widget_card,
};
#[cfg(any(target_os = "android", test))]
use platform::a11y_bridge;
#[cfg(not(target_arch = "wasm32"))]
use platform::files;
use platform::keyboard;
use platform::private_file;
pub use platform::stored;
#[cfg(any(target_arch = "wasm32", test))]
use platform::web_back;
#[cfg(target_arch = "wasm32")]
use platform::web_bridge;
#[cfg(target_os = "android")]
use platform::{android, android_a11y, android_ime, android_window};
#[cfg(target_os = "android")]
use platform::{ime_bridge, pointer};
use search::{date_jump, palette, recent_panel, search_bar, search_filter_ui, search_panel, typed};
use settings::{
    autoreply_ui, backdrop_ui, backup_ui, battery_ui, chat_prefs, desktop_ui, dialogs,
    e2ee_setup_ui, maintenance_ui, move_ui, muted_callers_ui, privacy_hub, privacy_ui,
    settings_search, settings_ui, storage_job, storage_ui,
};
use shell::{activation, catch_up_notice, extra_notices, media_session, x11_map};
#[cfg(not(target_arch = "wasm32"))]
use stickers::maker as sticker_maker;
use stickers::{
    emoji_art, emoji_data, emoji_picker, emoji_vi, gif_anim, own as own_stickers,
    sticker_pack_dialog, sticker_store_dialog, sticker_view,
};
#[cfg(not(target_arch = "wasm32"))]
use style::system_font;
use style::{
    brand, covered, focus_keys, front, input_mode, layout, modal, swipe, texture, tokens,
    touch_guard, widgets,
};
#[cfg(test)]
use ui_tests::{
    menu_check, painted_checks, perf_tests, responsive_tests, screen_list, snapshot_tests,
    support as test_support,
};

pub use account_prefs::AccountPrefs;
#[cfg(target_os = "android")]
pub use android::{AndroidApp, launch_android};
pub use app::UiApp;
pub use app_prefs::{
    AccessPrefs, AppPrefs, DoNotDisturb, LoginStorage, NotifyPrefs, SheetPaste, ThemeChoice,
};
pub use backup_ui::{BackupOutcome, BackupRequest, BackupStatus, LeftOut, Password};
pub use calls::{
    AudioRoute, AudioRoutes, CallControls, Capture, FullScreenCalls, SystemCallHandling,
    call_controls, set_audio_routes, set_call_controls, set_full_screen_calls,
    set_picture_in_picture, set_system_call_handling,
};
pub use i18n::Lang;
pub use layout::UiPrefs;
pub use lifecycle::Surface;
pub use login::{QrSaver, set_qr_saver};
pub use model::{CallTone, ModelCore, ModelOptions, ModelThread, NoticeSink, Pump, SharedModel};
pub use mute::{ExceptionList, MuteChoice, MuteExceptions, MuteList, exceptions_of};
pub use platform::budget::set_low_memory;
pub use platform::outward;
#[cfg(target_os = "android")]
pub use platform::resume;
#[cfg(all(test, not(target_os = "android")))]
pub(crate) use platform::resume;
pub use settings::auto_backup;
pub use settings::battery_ui::{PowerState, set_power_reader};
pub use settings::{move_api, move_prefs};
pub use shell::link_intent;
pub use shell::{
    CallNotice, Desktop, DesktopHooks, LaunchIntent, MessageNotice, NoticeKind, ShellRequest,
    ShellSender, ShellStatus, SystemAppearance, UnreadConv, shell_channel, usable_token,
};
pub use speech_ui::Speech;
pub use storage_job::{
    CopyGroup, LeftFiles, StorageJob, StorageJobKind, StorageOutcome, StorageRequest, StorageStatus,
};
pub use template_card::GREET_URL;
#[cfg(target_arch = "wasm32")]
pub use web_back::WebBack;
#[cfg(target_arch = "wasm32")]
pub use web_bridge::{FromPage, ToPage, on_page, send};
pub use window_state::WindowState;
pub use wiring::{CommandSink, EventGate, EventSink, Waker, event_channel};

use app::WindowSpec;
#[cfg(not(target_arch = "wasm32"))]
use eframe::RootViewportMode;

/// The error [`launch`] returns when the window cannot be created.
pub type LaunchError = eframe::Error;

#[derive(Clone)]
pub struct LaunchOptions {
    /// Wayland app id / X11 WM class, matching the `.desktop` file.
    pub app_id: String,
    pub title: String,
    /// Layout preferences saved by the app (see [`DesktopHooks::prefs_changed`]).
    pub prefs: UiPrefs,
    /// Saved placement of the main window; `None` = default size, compositor position.
    pub window: Option<WindowState>,
    /// The start guard found a previous crash (or `--safe-mode`): prefer a software adapter.
    pub safe_mode: bool,
}

zalo_redact::redacted_debug!(struct LaunchOptions { safe_mode });

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            app_id: "zalor".to_owned(),
            title: "zalor".to_owned(),
            prefs: UiPrefs::default(),
            window: None,
            safe_mode: false,
        }
    }
}

/// Runs the UI on the calling (main) thread until the app quits. Returns the [`Surface`] it ran
/// with.
///
/// The window can close to the tray and come back while the process keeps running
/// (docs/architecture.md). For that, eframe's root viewport is **windowless** where the fork
/// supports it (Wayland, Windows, macOS): the root keeps the event loop, the tray and the shell
/// logic alive without a window, and the UI is a document viewport whose native window is created
/// on Show and destroyed on close. Where it is not supported, this uses a windowed root that is
/// hidden with `Visible(false)`: on an X11 session it goes there directly, and if the windowless
/// root fails to start anyway (eframe reports that before the app is created, for example a GPU
/// that cannot start without a surface), it falls back. A windowed root on Wayland cannot be
/// hidden, so there closing the window quits.
///
/// `waker` is attached to the egui context here, so the model thread and the shell channel start
/// waking the UI from the first pass on.
#[cfg(not(target_arch = "wasm32"))]
pub fn launch(
    options: &LaunchOptions,
    waker: &Waker,
    model: SharedModel,
    desktop: Option<Desktop>,
) -> Result<Surface, LaunchError> {
    let window = WindowSpec {
        title: options.title.clone(),
        app_id: options.app_id.clone(),
    };
    #[cfg(target_os = "linux")]
    platform::budget::detect();
    let prefs = options.prefs.sanitized();
    let mut parts = Some((model, desktop));
    let wayland = wayland_session(|var| std::env::var_os(var));
    let attempts = [
        (RootViewportMode::Windowless, Surface::Document),
        (
            RootViewportMode::Windowed,
            Surface::Root { can_hide: !wayland },
        ),
    ];
    // eframe's windowless root needs Wayland on Linux/BSD; on X11 it would only log an error.
    let skip = usize::from(cfg!(all(unix, not(target_os = "macos"))) && !wayland);
    // A failure before the app is created may be the GPU: retry once on a safer adapter, unless
    // safe mode asked for one from the start.
    let gpu_modes: &[bool] = if options.safe_mode {
        &[true]
    } else {
        &[false, true]
    };
    let mut last = None;
    'gpu: for &safe in gpu_modes {
        for (root, surface) in attempts.iter().copied().skip(skip) {
            let mut created = false;
            let native = eframe::NativeOptions {
                viewport: window.builder(options.window.as_ref(), prefs.zoom),
                root_viewport_mode: root,
                // Lets a failed windowless start return here and try the windowed root.
                run_and_return: true,
                wgpu_options: gpu_configuration(safe),
                viewport_hooks: Some(activation::Hooks::shared()),
                ..Default::default()
            };
            let result = eframe::run_native(
                &options.title,
                native,
                Box::new(|cc| {
                    created = true;
                    let (model, desktop) = parts.take().ok_or("the UI was already created")?;
                    Ok(Box::new(build_app(
                        cc,
                        waker,
                        model,
                        surface,
                        window.clone(),
                        options.window.unwrap_or_default(),
                        prefs,
                        desktop,
                        safe,
                    )))
                }),
            );
            match result {
                Err(e) if !created && root == RootViewportMode::Windowless => {
                    log::info!("no windowless root here ({e}); the window is the root viewport");
                    last = Some(e);
                }
                Err(e) if !created => {
                    // Nothing was created, so a retry can still start: try the safer GPU once.
                    log::info!("the window could not start ({e})");
                    last = Some(e);
                    continue 'gpu;
                }
                Err(e) => return Err(e),
                Ok(()) => return Ok(surface),
            }
        }
    }
    Err(last.unwrap_or_else(|| {
        eframe::Error::UnsupportedConfiguration("no window surface could be started".into())
    }))
}

/// Whether the window is drawn by the processor, as without a graphics driver.
#[cfg(not(target_arch = "wasm32"))]
fn software_renderer(cc: &eframe::CreationContext<'_>) -> bool {
    cc.wgpu_render_state.as_ref().is_some_and(|render| {
        render.adapter.get_info().device_type == eframe::wgpu::DeviceType::Cpu
    })
}

/// Unpacks the bundled fonts and reads the texts on a thread of its own, while the window and
/// the cached chats are made ready: the first frame needs both, and unpacking the emoji font is
/// more work than drawing it. Call once the language is set; a first frame that comes sooner
/// waits for what is under way.
#[cfg(not(target_arch = "wasm32"))]
pub fn prewarm() {
    // A thread that cannot start only leaves the work to the first frame.
    let _ = std::thread::Builder::new()
        .name("zalor-prewarm".into())
        .spawn(|| {
            fonts::definitions();
            i18n::t("common.cancel");
        });
}

/// Builds the [`UiApp`] from a fresh eframe creation context: installs the fonts and theme, applies
/// the zoom and saved preferences, attaches the [`Waker`] and wires the optional [`Desktop`]. Shared
/// by [`launch`] (native) and `launch_web` (web) so both start the UI identically.
#[expect(
    clippy::too_many_arguments,
    reason = "one parameter per piece of startup state; a struct would have no behavior"
)]
fn build_app(
    cc: &eframe::CreationContext<'_>,
    waker: &Waker,
    model: SharedModel,
    surface: Surface,
    window: WindowSpec,
    window_state: WindowState,
    prefs: UiPrefs,
    desktop: Option<Desktop>,
    #[cfg_attr(target_arch = "wasm32", expect(unused_variables))] safe_mode: bool,
) -> UiApp {
    // Zalo's own icons, when the user has extracted them (`zalor icons extract`).
    #[cfg(not(target_arch = "wasm32"))]
    zalo_icons::attach_user_set(&cc.egui_ctx);
    fonts::install(&cc.egui_ctx);
    // Segoe UI, the official client's face, when the system has it (never bundled). There is no
    // system font scan on the web.
    #[cfg(not(target_arch = "wasm32"))]
    system_font::spawn_discovery(&cc.egui_ctx);
    theme::apply(&cc.egui_ctx);
    #[cfg(not(target_arch = "wasm32"))]
    if safe_mode || platform::budget::low_memory() || software_renderer(cc) {
        look::set_light(&cc.egui_ctx);
    }
    cc.egui_ctx
        .add_plugin(platform::typing::TypingOrder::default());
    // The zoom keys are handled by the app (layout::zoom_keys), once per press. The zoom
    // multiplies the display's own scale factor, which eframe applies.
    cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
    cc.egui_ctx.set_zoom_factor(prefs.zoom);
    waker.attach(&cc.egui_ctx);
    let mut desktop = desktop;
    // The saved theme and language are in effect from the first frame.
    let app_prefs = desktop.as_mut().and_then(|d| d.hooks.app_prefs());
    if let Some(app_prefs) = &app_prefs {
        let system = desktop
            .as_mut()
            .and_then(|d| d.hooks.system_appearance())
            .unwrap_or_default();
        cc.egui_ctx
            .set_theme(app_prefs.theme.preference_with(system.dark));
        theme::apply_accent(&cc.egui_ctx, system.accent);
        i18n::set_language(app_prefs.effective_language());
    }
    let mut app = UiApp::with_surface(model, surface, window)
        .with_window_state(window_state)
        .with_prefs(prefs);
    if let Some(app_prefs) = app_prefs {
        app = app.with_app_prefs(app_prefs);
    }
    log::info!("window surface: {surface:?}");
    match desktop {
        Some(desktop) => app.with_desktop(desktop),
        None => app,
    }
}

/// A [`UiApp`] whose model is pumped on the UI thread. There is no [`ModelThread`] on the web
/// (`std::thread` is unavailable), so `launch_web` applies queued [`zalor_model::ClientEvent`]s
/// here, once per frame, before the UI is drawn.
#[cfg(target_arch = "wasm32")]
struct WebApp {
    inner: UiApp,
    model: SharedModel,
    events: std::sync::mpsc::Receiver<zalor_model::ClientEvent>,
    back: web_back::Driver,
}

#[cfg(target_arch = "wasm32")]
impl eframe::App for WebApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        web_bridge::before_pass(ctx, raw_input);
        self.back.before_pass(&mut self.inner, ctx, raw_input);
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Apply queued events before the frame renders. There are no desktop notifications on the
        // web, so the notices are discarded.
        let mut notices = Vec::new();
        let pump = self.model.pump(&self.events, &mut notices);
        // A burst larger than one batch leaves more in the channel; come back for it even if no
        // new event (and so no wake) arrives.
        if pump.more_pending {
            ctx.request_repaint();
        }
        eframe::App::logic(&mut self.inner, ctx, frame);
        let (signed_in, unread, chat, shown, takes) = self.inner.web_status(ctx);
        web_bridge::follow(signed_in, unread, chat, shown, takes);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.inner, ui, frame);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        eframe::App::on_exit(&mut self.inner, gl);
    }
}

/// Runs the same [`UiApp`] in a browser canvas via `eframe::WebRunner`. The caller (the
/// `apps/zalor-web` crate) resolves `canvas_id` in the document and feeds [`zalor_model::ClientEvent`]s
/// into `events`; fonts, theme and prefs are applied here exactly as [`launch`] does. There is no
/// tray, so the surface is a root window that cannot be hidden, and no [`Desktop`] is wired. The
/// model is pumped on the UI thread, once per frame (see [`WebApp`]). `back` carries the browser's
/// Back to the app.
#[cfg(target_arch = "wasm32")]
pub async fn launch_web(
    options: &LaunchOptions,
    waker: &Waker,
    model: SharedModel,
    events: std::sync::mpsc::Receiver<zalor_model::ClientEvent>,
    canvas_id: &str,
    web_options: eframe::WebOptions,
    back: WebBack,
) -> Result<(), eframe::wasm_bindgen::JsValue> {
    use eframe::wasm_bindgen::JsCast as _;
    use eframe::wasm_bindgen::JsValue;

    let window = WindowSpec {
        title: options.title.clone(),
        app_id: options.app_id.clone(),
    };
    let prefs = options.prefs.sanitized();
    let surface = Surface::Root { can_hide: false };
    // The app creator must be 'static: own the waker and the saved placement rather than borrow
    // the launch options. The model is cloned: one goes into the UI, one stays here to pump.
    let waker = waker.clone();
    let window_state = options.window.unwrap_or_default();
    let app_model = model.clone();

    let document = eframe::web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let element = document
        .get_element_by_id(canvas_id)
        .ok_or_else(|| JsValue::from_str("no canvas with that id"))?;
    let canvas = element
        .dyn_into::<eframe::web_sys::HtmlCanvasElement>()
        .map_err(|_| JsValue::from_str("the element is not a canvas"))?;

    eframe::WebRunner::new()
        .start(
            canvas,
            web_options,
            Box::new(move |cc| {
                let inner = build_app(
                    cc,
                    &waker,
                    app_model,
                    surface,
                    window,
                    window_state,
                    prefs,
                    None,
                    false,
                );
                web_bridge::setup(&cc.egui_ctx);
                Ok(Box::new(WebApp {
                    inner,
                    model,
                    events,
                    back: web_back::Driver::new(back, &cc.egui_ctx),
                }))
            }),
        )
        .await
}

/// The wgpu configuration eframe starts with. In safe mode a custom adapter selector prefers a
/// software (CPU) or integrated GPU that can present to the window, so a machine whose discrete
/// GPU driver crashes on startup still runs.
#[cfg(not(target_arch = "wasm32"))]
fn gpu_configuration(safe: bool) -> eframe::WgpuConfiguration {
    let mut config = eframe::WgpuConfiguration::default();
    // Not vsynced: a vsynced present waits for the compositor's frame callback, and Wayland
    // compositors withhold those from a window that is not shown (another workspace, covered).
    // The UI thread would sit in that wait and handle no tray, notification or search request
    // until the window came back. egui paints on demand, so nothing spins.
    // AutoNoVsync resolves to Immediate, then Mailbox, then Fifo (wgpu-core 30 surface_config).
    // Mailbox-first would avoid tearing, but an explicit unsupported mode is a configure error
    // in wgpu 30 (no fallback), and egui-wgpu has no per-surface capability hook.
    config.surface.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
    if safe && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        let selector: eframe::egui_wgpu::NativeAdapterSelectorMethod = std::sync::Arc::new(
            |adapters: &[eframe::wgpu::Adapter], surface: Option<&eframe::wgpu::Surface<'_>>| {
                use eframe::wgpu::DeviceType;
                let rank = |device_type: DeviceType| match device_type {
                    DeviceType::Cpu => 0,
                    DeviceType::IntegratedGpu => 1,
                    DeviceType::VirtualGpu => 2,
                    DeviceType::Other => 3,
                    DeviceType::DiscreteGpu => 4,
                };
                adapters
                    .iter()
                    .filter(|adapter| {
                        surface.is_none_or(|surface| adapter.is_surface_supported(surface))
                    })
                    .min_by_key(|adapter| rank(adapter.get_info().device_type))
                    .cloned()
                    .ok_or_else(|| "no adapter can present to the window".to_owned())
            },
        );
        setup.native_adapter_selector = Some(selector);
    }
    config
}

/// Whether winit will connect to Wayland: it does when `WAYLAND_DISPLAY` or `WAYLAND_SOCKET` is
/// set. Only used for the windowed fallback, where a Wayland toplevel cannot be hidden.
#[cfg(not(target_arch = "wasm32"))]
fn wayland_session(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let set = |var: &str| env(var).is_some_and(|v| !v.is_empty());
    cfg!(all(unix, not(target_os = "macos"))) && (set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"))
}

/// How long the start took until the first frame, for the device check.
pub(crate) fn vitals_start() -> Option<String> {
    diagnostics::vitals::lines()
        .into_iter()
        .find(|line| line.starts_with("first frame:"))
}

#[cfg(test)]
mod tests {
    /// A vsynced present waits for a compositor frame callback, which Wayland withholds from a
    /// window on another workspace; the UI thread must not sit in that wait.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn presenting_does_not_wait_for_vsync() {
        use eframe::wgpu::PresentMode;
        for safe in [false, true] {
            let mode = gpu_configuration(safe).surface.present_mode;
            assert!(
                !matches!(
                    mode,
                    PresentMode::AutoVsync | PresentMode::Fifo | PresentMode::FifoRelaxed
                ),
                "{mode:?}"
            );
        }
    }

    use super::*;

    #[test]
    fn wayland_session_follows_the_environment() {
        let wayland = |var: &str| (var == "WAYLAND_DISPLAY").then(|| "wayland-1".into());
        let x11 = |var: &str| (var == "DISPLAY").then(|| ":0".into());
        let empty = |var: &str| (var == "WAYLAND_DISPLAY").then(std::ffi::OsString::new);
        assert_eq!(
            wayland_session(wayland),
            cfg!(all(unix, not(target_os = "macos")))
        );
        assert!(!wayland_session(x11));
        assert!(!wayland_session(empty));
    }
}
