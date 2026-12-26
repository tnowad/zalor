//! The Android entry point of the UI (docs/android-build.md).
//!
//! What winit does not do on Android is done here: it reports no content-rect changes (status
//! bar, navigation bar, soft keyboard), gives the app no way to act on the Back key, and has no
//! input method support (`ime_bridge`, which needs the activity in `apps/zalor-android`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eframe::egui;
use winit::platform::android::StylusMotion;
pub use winit::platform::android::activity::AndroidApp;
use winit::platform::android::activity::input::{MotionAction, ToolType};

use crate::app::Back;
use crate::diagnostics::vitals;
use crate::ime_bridge::{Bridge, ToJava};
use crate::platform::desktop_mode;
use crate::platform::system_config;
use crate::pointer::Raw;
use crate::{
    Desktop, LaunchError, LaunchOptions, SharedModel, Surface, UiApp, Waker, WindowSpec,
    android_a11y, android_ime, android_window, keyboard, mobile_notify,
};

/// How long after a new layout the content rect is read once more, where the activity does not
/// report the insets (before Android 11): it may follow the layout by a moment.
const SETTLE: Duration = Duration::from_millis(250);

/// How often a resting finger is looked at again: nothing else repaints while it is still.
const TOUCH_POLL: Duration = Duration::from_millis(50);

/// Runs the UI in the activity's window until it quits (Back on the chat list).
///
/// Call it once per process: winit cannot create a second event loop.
pub fn launch_android(
    options: &LaunchOptions,
    waker: &Waker,
    model: SharedModel,
    android_app: AndroidApp,
    desktop: Option<Desktop>,
) -> Result<(), LaunchError> {
    let window = WindowSpec {
        title: options.title.clone(),
        app_id: options.app_id.clone(),
    };
    let prefs = options.prefs.sanitized();
    let native = eframe::NativeOptions {
        android_app: Some(android_app.clone()),
        wgpu_options: crate::gpu_configuration(options.safe_mode),
        ..Default::default()
    };
    crate::platform::android_phone::install(&android_app);
    let waker = waker.clone();
    crate::host::set_client(model.clone(), &waker);
    let safe_mode = options.safe_mode;
    eframe::run_native(
        &options.title,
        native,
        Box::new(move |cc| {
            vitals::mark("window");
            let inner = crate::build_app(
                cc,
                &waker,
                model,
                Surface::Root { can_hide: false },
                window,
                crate::WindowState::default(),
                prefs,
                desktop,
                safe_mode,
            );
            if let Some(platform) = crate::platform::get() {
                cc.egui_ctx
                    .add_plugin(crate::platform::RouteOutput(platform));
                crate::platform::set_waker(cc.egui_ctx.clone());
            }
            android_ime::set_context(cc.egui_ctx.clone());
            winit::platform::android::set_stylus_handler(stylus);
            cc.egui_ctx.add_plugin(DesktopMode {
                app: android_app.clone(),
                pointer: None,
            });
            let layer: Arc<Mutex<android_a11y::State>> = Arc::default();
            cc.egui_ctx.add_plugin(ScreenReader {
                layer: layer.clone(),
                app: android_app.clone(),
            });
            Ok(Box::new(AndroidShell {
                inner,
                android_app,
                ime: Bridge::default(),
                layer,
                modifiers: egui::Modifiers::NONE,
                told: None,
            }))
        }),
    )
}

/// Sends the tree of each pass to the screen reader, once the plugins before have cleaned it.
struct ScreenReader {
    layer: Arc<Mutex<android_a11y::State>>,
    app: AndroidApp,
}

impl egui::Plugin for ScreenReader {
    fn debug_name(&self) -> &'static str {
        "zalor-screen-reader"
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        self.layer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .after_frame(&self.app, &output.platform_output);
    }
}

/// The stylus, and whether it has begun to write.
static PEN: Mutex<Option<desktop_mode::Pen>> = Mutex::new(None);
static HANDWRITE: AtomicBool = AtomicBool::new(false);

fn pen() -> std::sync::MutexGuard<'static, Option<desktop_mode::Pen>> {
    PEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// winit's stylus motions (zalor patch Z2), on the event loop's thread.
fn stylus(motion: &StylusMotion) -> bool {
    use desktop_mode::PenAction;
    let action = match motion.action {
        MotionAction::Down | MotionAction::PointerDown => PenAction::Down,
        MotionAction::Up | MotionAction::PointerUp => PenAction::Up,
        MotionAction::Move => PenAction::Move,
        MotionAction::Cancel => PenAction::Cancel,
        MotionAction::HoverEnter | MotionAction::HoverMove => PenAction::Hover,
        MotionAction::HoverExit => PenAction::HoverExit,
        _ => return false,
    };
    let answer = pen()
        .get_or_insert_default()
        .motion(desktop_mode::PenMotion {
            action,
            id: motion.pointer_id,
            button: motion.buttons.stylus_primary() || motion.buttons.secondary(),
            eraser: motion.tool == ToolType::Eraser,
            x: motion.x,
            y: motion.y,
        });
    if answer.retract {
        android_a11y::drop_hover();
    }
    for (kind, x, y, id) in answer.send {
        android_a11y::pointer(Raw {
            kind,
            x,
            y,
            id,
            dx: 0.0,
            dy: 0.0,
            modifiers: 0,
        });
    }
    if answer.handwrite {
        HANDWRITE.store(true, Ordering::Relaxed);
        crate::platform::wake();
    }
    answer.taken
}

/// The mouse's pointer and the keys of the system's shortcut helper (`desktop_mode`).
struct DesktopMode {
    app: AndroidApp,
    /// The pointer last asked for.
    pointer: Option<i32>,
}

impl egui::Plugin for DesktopMode {
    fn debug_name(&self) -> &'static str {
        "zalor-desktop-mode"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        desktop_mode::note_keys(ui.ctx());
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        let icon = desktop_mode::pointer_icon(output.platform_output.cursor_icon);
        if self.pointer != Some(icon) {
            self.pointer = Some(icon);
            android_window::tell_pointer(&self.app, icon);
        }
    }
}

/// [`UiApp`] plus the insets, the Back key and the soft keyboard.
struct AndroidShell {
    inner: UiApp,
    android_app: AndroidApp,
    ime: Bridge,
    /// The screen reader's tree and the pointer of `InputLayer.java`.
    layer: Arc<Mutex<android_a11y::State>>,
    /// The modifiers last told to egui.
    modifiers: egui::Modifiers,
    /// Whether the window was last told the app is dark.
    told: Option<bool>,
}

impl AndroidShell {
    /// The parts of the window the system bars and the soft keyboard cover, in points.
    fn insets(&self, ctx: &egui::Context) -> Option<egui::SafeAreaInsets> {
        let [left, top, right, bottom] = if let Some(reported) = android_window::insets() {
            reported
        } else {
            let window = self.android_app.native_window()?;
            let content = self.android_app.content_rect();
            // Before the first layout the content rect is empty.
            if content.right <= content.left || content.bottom <= content.top {
                return None;
            }
            [
                content.left,
                content.top,
                window.width() - content.right,
                window.height() - content.bottom,
            ]
        };
        let ppp = ctx.pixels_per_point();
        let points = |px: i32| f64::from(px.max(0)) as f32 / ppp;
        Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
            left: points(left),
            right: points(right),
            top: points(top),
            bottom: points(bottom),
        }))
    }
}

impl eframe::App for AndroidShell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Nothing else redraws under a resting finger; with nothing happening, no frame is
        // drawn.
        if ctx.input(egui::InputState::any_touches) {
            ctx.request_repaint_after(TOUCH_POLL);
        } else if android_window::take_moved() {
            ctx.request_repaint_after(SETTLE);
        }
        eframe::App::logic(&mut self.inner, ctx, frame);
        self.inner.resume_frame(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        vitals::mark("first frame");
        vitals::frame();
        // The root `Ui` covers the whole window whatever the insets say, so the app is drawn in
        // a child of the part nothing covers, over a plain background for the rest.
        let safe = ui.ctx().content_rect();
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, ui.visuals().panel_fill);
        ui.scope_builder(egui::UiBuilder::new().max_rect(safe), |ui| {
            ui.shrink_clip_rect(safe);
            eframe::App::ui(&mut self.inner, ui, frame);
        });

        let ctx = ui.ctx();
        // Taken, not read: `egui-winit` would otherwise hide and show the keyboard through
        // winit, which shows it for the window and not for `ImeView`, where it is ignored.
        let ime = ctx.output_mut(|o| o.ime.take());
        let command = self.ime.after_frame(ctx, ime.as_ref());
        if let Some(command) = &command {
            android_ime::send(&self.android_app, command);
        }
        // The keyboard can be dismissed with the field still focused: a tap brings it back.
        // (`Start` shows it anyway.)
        if let Some(ime) = &ime
            && !matches!(command, Some(ToJava::Start { .. }))
            && ctx.input(|i| {
                i.pointer.primary_clicked()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| ime.rect.contains(p))
            })
        {
            android_ime::show(&self.android_app);
        }
        // Where a stylus writes: the field typed in, with some room above and below, and never
        // a password's.
        let ppp = ctx.pixels_per_point();
        let field = ime
            .as_ref()
            .filter(|ime| ime.purpose != egui::IMEPurpose::Password)
            .map(|ime| {
                let at = ime
                    .rect
                    .expand2(egui::vec2(0.0, desktop_mode::WRITING_SLOP * 2.0));
                (
                    egui::Rect::from_min_max(
                        (at.min.to_vec2() * ppp).to_pos2(),
                        (at.max.to_vec2() * ppp).to_pos2(),
                    ),
                    desktop_mode::WRITING_SLOP * ppp,
                )
            });
        pen().get_or_insert_default().set_field(field);
        if HANDWRITE.swap(false, Ordering::Relaxed) {
            android_ime::handwrite(&self.android_app);
        }
        if self.ime.has_pending() {
            ctx.request_repaint();
        }
        let now = ctx.global_style().visuals.dark_mode;
        if self.told != Some(now) {
            self.told = Some(now);
            android_window::tell(&self.android_app, now);
        }
        #[expect(clippy::cast_precision_loss, reason = "pixels of a screen")]
        let fold = android_window::fold_px().map(|at| at as f32 / ctx.pixels_per_point());
        crate::layout::set_fold(ctx, fold);
        #[expect(clippy::cast_precision_loss, reason = "pixels of a screen")]
        let table = android_window::table_px().map(|(top, bottom)| {
            let ppp = ctx.pixels_per_point();
            (top as f32 / ppp, bottom as f32 / ppp)
        });
        crate::layout::set_table(ctx, table);
        // Last, so that nothing else of this frame reads a zoom that is about to change.
        if let Some(system) = system_config::current() {
            system_config::follow_font_scale(ctx, system);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(insets) = self.insets(ctx) {
            raw_input.safe_area_insets = Some(insets);
        }
        if let Some(system) = system_config::current() {
            system_config::follow_theme(system, raw_input);
        }
        if android_window::take_back() {
            // As the key would have arrived before Android 13 gave Back to a callback.
            raw_input
                .events
                .extend([true, false].map(|pressed| egui::Event::Key {
                    key: egui::Key::BrowserBack,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }));
        }
        let mut events = Vec::with_capacity(raw_input.events.len());
        for mut event in raw_input.events.drain(..) {
            if matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::BrowserBack,
                    pressed: true,
                    ..
                }
            ) {
                match self.inner.back(ctx) {
                    Back::Escape => event = crate::app::escape_key(true),
                    Back::Done => {
                        ctx.request_repaint();
                        continue;
                    }
                    Back::Leave => {
                        // Quitting ends the connection: with background delivery the app only
                        // goes to the background.
                        if mobile_notify::leave_to_background() {
                            continue;
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        continue;
                    }
                }
            }
            events.push(event);
        }
        for message in android_ime::take_messages() {
            self.ime.receive(message);
        }
        self.layer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .before_frame(ctx, &mut events);
        self.ime.before_frame(&mut events);
        let held = android_ime::modifiers();
        keyboard::with_modifiers(&mut events, held, || {
            crate::platform::get().and_then(|p| p.clipboard_text())
        });
        if held != self.modifiers {
            self.modifiers = held;
            events.insert(0, egui::Event::ModifiersChanged(held));
        }
        events.extend(crate::platform::take_paste_events());
        raw_input.events = events;
    }

    fn on_exit(&mut self) {
        eframe::App::on_exit(&mut self.inner);
    }
}
