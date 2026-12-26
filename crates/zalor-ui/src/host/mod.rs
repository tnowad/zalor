//! One chat drawn on a surface of its own, beside the main window: what a bubble hosts, and
//! what any other window of the app (an overlay) can host. It draws the real conversation of the
//! same model, over the same connection.
//!
//! # Using it from a view
//!
//! The view needs an `ANativeWindow` (a `SurfaceView`'s), nothing of an activity: an overlay
//! window serves as well. `ZalorSurfaceView.java` and `apps/zalor-android/src/surface/` are that
//! view and its natives. The calls, in order:
//!
//! 1. `open(conv, account, sink)` gives a handle, or nothing: then show something else (no
//!    client in the process, or the chat may not be shown). A bubble asks `simple_bubble()`
//!    first; other windows do not.
//!    `account` is whose chat it is, as known where the surface was asked for.
//! 2. `attach(handle, window, geometry)` when the view has a surface, `resize` when it changes,
//!    `detach` before it goes (blocks until the window is let go). The chat, its scroll place
//!    and what was typed stay with the handle across these; what is typed is saved and nothing
//!    counts as read while detached.
//! 3. `input(handle, ...)` for touches, the keyboard, the screen reader, and
//!    `SurfaceInput::Focus`: only a surface with focus marks the chat read and takes the
//!    message box from the main window.
//! 4. `close(handle)` when the view is gone for good.
//!
//! The sink is called on the render thread, so it hands everything to the UI thread.
//! `SurfaceSink::close` asks for the surface to go (app lock, hidden chat, another account),
//! attached or not; `failed` says it cannot be drawn.
//!
//! One thread and one graphics device serve all surfaces; each has its own egui context, so a
//! pass on one declares nothing on another.
//!
//! # Rules
//!
//! The app's lock and settings are the process's, not the surface's. The lock is read from
//! [`crate::app_lock_ui`], which a surface cannot write; the settings come from [`HostPrefs`].
//! Both are known before anything of the account is drawn, or nothing is. With an app lock set
//! nothing is offered at all. The platform-free rules are in `core.rs`, tested on the desktop.

mod changes;
mod core;
pub(crate) mod handoff;
mod prefs;
#[cfg(any(target_os = "android", test))]
mod recover;
#[cfg(target_os = "android")]
mod render;
#[cfg(any(target_os = "android", test))]
#[cfg_attr(
    test,
    cfg_attr(
        not(target_os = "android"),
        expect(dead_code, reason = "the render thread that uses it is Android's")
    )
)]
mod session;
pub(crate) mod windows;

use std::sync::OnceLock;

pub use self::core::{Blocked, Shown, SurfaceCore};
pub use changes::SurfaceChange;
pub use handoff::open_in_app;
pub use prefs::HostPrefs;
#[cfg(target_os = "android")]
pub(crate) use render::set_client;
#[cfg(target_os = "android")]
pub use render::{attach, close, detach, input, open, refused, resize, simple_bubble, trim};
#[cfg(target_os = "android")]
pub use session::{Geometry, KeyboardCommand, SurfaceInput, SurfaceSink};
pub use windows::{ChatWindows, set_chat_windows};
#[cfg(target_os = "android")]
pub use winit::platform::android::activity::ndk::native_window::NativeWindow;

/// Wakes the surfaces, once there are any to wake.
static POKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Something a surface may have to act on changed: the lock, the settings, a chat. Cheap, and
/// callable from anywhere.
pub(crate) fn poke() {
    if let Some(poke) = POKE.get() {
        poke();
    }
}

fn on_surface_id() -> egui::Id {
    egui::Id::unique("zalor-on-surface")
}

/// Marks `ctx` as a surface's: controls that need the main window are left out.
pub(crate) fn mic_elsewhere(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(mic_id())).unwrap_or(false)
}

/// Says whether this surface has no way to ask for and hold the microphone.
pub(crate) fn set_mic_elsewhere(ctx: &egui::Context, elsewhere: bool) {
    ctx.data_mut(|d| d.insert_temp(mic_id(), elsewhere));
}

/// The user wants to record where this surface cannot.
pub(crate) fn ask_for_mic(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(mic_id().with("asked"), true));
}

pub(crate) fn take_mic_asked(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(mic_id().with("asked")))
        .is_some()
}

fn mic_id() -> egui::Id {
    egui::Id::unique("zalor-surface-mic")
}

pub(crate) fn mark_surface(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(on_surface_id(), true));
}

fn surface_chat_id() -> egui::Id {
    egui::Id::unique("zalor-surface-chat")
}

/// Which chat the surface of `ctx` draws.
pub(crate) fn set_surface_chat(ctx: &egui::Context, conv: &zalor_model::ConvId) {
    ctx.data_mut(|d| d.insert_temp(surface_chat_id(), conv.clone()));
}

/// The chat of the surface drawing, for a notice it causes; `None` in the app's window.
#[cfg(any(target_os = "android", test))]
pub(crate) fn surface_chat(ctx: &egui::Context) -> Option<zalor_model::ConvId> {
    ctx.data(|d| d.get_temp(surface_chat_id()))
}

pub(crate) fn on_surface(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(on_surface_id())).unwrap_or(false)
}

#[cfg(test)]
mod core_tests;
