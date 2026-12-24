//! The Android entry point of the UI (docs/android-build.md).
//!
//! Two things winit does not do on Android are done here: it reports neither content-rect changes
//! (status bar, navigation bar, soft keyboard) nor gives the app a way to act on the Back key.

use std::time::Duration;

use eframe::egui;
pub use winit::platform::android::activity::AndroidApp;

use crate::app::Back;
use crate::{LaunchError, LaunchOptions, SharedModel, Surface, UiApp, Waker, WindowSpec};

/// How often the content rect is read again while nothing else repaints the window.
const INSETS_POLL: Duration = Duration::from_millis(250);

/// Runs the UI in the activity's window until it quits (Back on the chat list).
///
/// Call it once per process: winit cannot create a second event loop.
pub fn launch_android(
    options: &LaunchOptions,
    waker: &Waker,
    model: SharedModel,
    android_app: AndroidApp,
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
    let waker = waker.clone();
    eframe::run_native(
        &options.title,
        native,
        Box::new(move |cc| {
            let inner = crate::build_app(
                cc,
                &waker,
                model,
                Surface::Root { can_hide: false },
                window,
                crate::WindowState::default(),
                prefs,
                None,
            );
            Ok(Box::new(AndroidShell { inner, android_app }))
        }),
    )
}

/// [`UiApp`] plus the insets and the Back key.
struct AndroidShell {
    inner: UiApp,
    android_app: AndroidApp,
}

impl AndroidShell {
    /// The parts of the window the system bars and the soft keyboard cover, in points.
    fn insets(&self, ctx: &egui::Context) -> Option<egui::SafeAreaInsets> {
        let window = self.android_app.native_window()?;
        let content = self.android_app.content_rect();
        // Before the first layout the content rect is empty.
        if content.right <= content.left || content.bottom <= content.top {
            return None;
        }
        let ppp = ctx.pixels_per_point();
        let points = |px: i32| f64::from(px.max(0)) as f32 / ppp;
        Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
            left: points(content.left),
            right: points(window.width() - content.right),
            top: points(content.top),
            bottom: points(window.height() - content.bottom),
        }))
    }
}

impl eframe::App for AndroidShell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        ctx.request_repaint_after(INSETS_POLL);
        eframe::App::logic(&mut self.inner, ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // The root `Ui` covers the whole window whatever the insets say, so the app is drawn in
        // a child of the part nothing covers, over a plain background for the rest.
        let safe = ui.ctx().content_rect();
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, ui.visuals().panel_fill);
        ui.scope_builder(egui::UiBuilder::new().max_rect(safe), |ui| {
            ui.shrink_clip_rect(safe);
            eframe::App::ui(&mut self.inner, ui, frame);
        });
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(insets) = self.insets(ctx) {
            raw_input.safe_area_insets = Some(insets);
        }
        let mut events = Vec::with_capacity(raw_input.events.len());
        for mut event in raw_input.events.drain(..) {
            if let egui::Event::Key {
                key, pressed: true, ..
            } = &mut event
                && *key == egui::Key::BrowserBack
            {
                match self.inner.back(ctx) {
                    Back::Escape => *key = egui::Key::Escape,
                    Back::Done => {
                        ctx.request_repaint();
                        continue;
                    }
                    Back::Leave => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        continue;
                    }
                }
            }
            events.push(event);
        }
        raw_input.events = events;
    }

    fn on_exit(&mut self) {
        eframe::App::on_exit(&mut self.inner);
    }
}
