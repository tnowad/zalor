//! Taking focus on Wayland with an xdg-activation token.
//!
//! A Wayland client cannot focus itself: winit's `focus_window` does nothing there. The
//! compositor only moves focus to a surface that presents a token it issued, and tokens come
//! from outside: the launcher's `XDG_ACTIVATION_TOKEN` (second launch, `zalo:` link, "Open
//! with") and the notification server's `ActivationToken` signal (notification click). The
//! fork's eframe applies only the very first startup token and has no API for a later one, so
//! this does it directly: [`Hooks`] (eframe's `ViewportHooks`) remembers each viewport's
//! `wl_display` and `wl_surface` pointers while its window exists, and [`activate`] binds
//! `xdg_activation_v1` on that display and calls `activate(token, surface)`. No fork change.
//!
//! Without a token (tray click, desktop search: nobody hands those one, and a client can only
//! request one with an input serial it does not have in the background), or off Wayland, the
//! caller falls back to `Focus` (works on X11) and a request for attention.

use egui::ViewportId;

/// Something that can hand focus to a viewport's window with a token. A trait so the app's
/// plumbing is tested without a compositor.
pub(crate) trait Activator {
    /// Presents `token` for `viewport`'s window. `true` when the request was sent (the
    /// compositor may still decline it).
    fn activate(&mut self, viewport: ViewportId, token: &str) -> bool;
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, MutexGuard};

    use egui::ViewportId;

    use super::Activator;

    /// The Wayland pointers of one window, valid from `window_created` to `window_destroyed`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct WaylandWindow {
        pub(super) display: usize,
        pub(super) surface: usize,
    }

    static WINDOWS: Mutex<Option<HashMap<ViewportId, WaylandWindow>>> = Mutex::new(None);

    pub(super) fn windows() -> MutexGuard<'static, Option<HashMap<ViewportId, WaylandWindow>>> {
        WINDOWS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// eframe's per-window callbacks: records the Wayland handles of every viewport's window.
    pub(crate) struct Hooks;

    impl Hooks {
        pub(crate) fn shared() -> Arc<dyn eframe::ViewportHooks> {
            Arc::new(Self)
        }
    }

    impl eframe::ViewportHooks for Hooks {
        #[cfg(target_os = "linux")]
        fn window_created(&self, viewport: ViewportId, window: &winit::window::Window) {
            use raw_window_handle::RawWindowHandle;
            use raw_window_handle::{
                HasDisplayHandle as _, HasWindowHandle as _, RawDisplayHandle,
            };
            let (Ok(display), Ok(handle)) = (window.display_handle(), window.window_handle())
            else {
                return;
            };
            if viewport == ViewportId::ROOT {
                match handle.as_raw() {
                    RawWindowHandle::Xlib(x) => crate::x11_map::set_root(x.window as u32),
                    RawWindowHandle::Xcb(x) => crate::x11_map::set_root(x.window.get()),
                    _ => {}
                }
            }
            if let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) =
                (display.as_raw(), handle.as_raw())
            {
                super::native::windows().get_or_insert_default().insert(
                    viewport,
                    super::native::WaylandWindow {
                        display: display.display.as_ptr() as usize,
                        surface: surface.surface.as_ptr() as usize,
                    },
                );
            }
        }

        fn window_destroyed(&self, viewport: ViewportId) {
            if let Some(map) = windows().as_mut() {
                map.remove(&viewport);
            }
        }
    }

    /// The real thing: xdg-activation on the viewport's Wayland surface.
    #[derive(Default)]
    pub(crate) struct NativeActivator;

    impl Activator for NativeActivator {
        #[allow(unsafe_code, reason = "see `wayland`")]
        fn activate(&mut self, viewport: ViewportId, token: &str) -> bool {
            let window = windows().as_ref().and_then(|m| m.get(&viewport).copied());
            let Some(window) = window else {
                log::debug!("activation token: {viewport:?} has no Wayland window (X11 or none)");
                return false;
            };
            #[cfg(target_os = "linux")]
            {
                // SAFETY: the pointers are recorded between `window_created` and `window_destroyed`
                // of a window owned by eframe, and both hooks and this call run on the event loop
                // thread, so the window is alive.
                match unsafe { wayland::activate(window.display, window.surface, token) } {
                    Ok(()) => true,
                    Err(e) => {
                        log::debug!("xdg-activation failed: {e}");
                        false
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (window, token);
                false
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[allow(
        unsafe_code,
        reason = "wraps the display and surface pointers eframe's window exposes"
    )]
    mod wayland {
        use wayland_client::backend::{Backend, ObjectId};
        use wayland_client::globals::{GlobalListContents, registry_queue_init};
        use wayland_client::protocol::wl_registry::WlRegistry;
        use wayland_client::protocol::wl_surface::WlSurface;
        use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
        use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

        struct Nothing;

        impl Dispatch<WlRegistry, GlobalListContents> for Nothing {
            fn event(
                _: &mut Self,
                _: &WlRegistry,
                _: <WlRegistry as Proxy>::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<XdgActivationV1, ()> for Nothing {
            fn event(
                _: &mut Self,
                _: &XdgActivationV1,
                _: <XdgActivationV1 as Proxy>::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        /// Presents `token` for the surface on the display eframe already connected.
        ///
        /// # Safety
        /// `display` must be a live `wl_display*` and `surface` a live `wl_surface*` of that display.
        pub(super) unsafe fn activate(
            display: usize,
            surface: usize,
            token: &str,
        ) -> Result<(), String> {
            // A foreign backend does not close the display when dropped.
            let backend = unsafe { Backend::from_foreign_display(display as *mut _) };
            let conn = Connection::from_backend(backend);
            let (globals, mut queue) =
                registry_queue_init::<Nothing>(&conn).map_err(|e| e.to_string())?;
            let qh = queue.handle();
            let activation: XdgActivationV1 = globals
                .bind(&qh, 1..=1, ())
                .map_err(|e| format!("no xdg_activation_v1: {e}"))?;
            let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface as *mut _) }
                .map_err(|e| e.to_string())?;
            let surface = WlSurface::from_id(&conn, id).map_err(|e| e.to_string())?;
            activation.activate(token.to_owned(), &surface);
            activation.destroy();
            conn.flush().map_err(|e| e.to_string())?;
            // Lets the server see it before we return; our queue has nothing to dispatch.
            let _ = queue.roundtrip(&mut Nothing);
            Ok(())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{Hooks, NativeActivator};

/// What a web build has: no window to hand focus to.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(crate) struct NativeActivator;

#[cfg(target_arch = "wasm32")]
impl Activator for NativeActivator {
    fn activate(&mut self, _: ViewportId, _: &str) -> bool {
        false
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Records what the app asked for.
    #[derive(Clone, Default)]
    pub(crate) struct Recorder(pub Arc<Mutex<Vec<(ViewportId, String)>>>);

    impl Activator for Recorder {
        fn activate(&mut self, viewport: ViewportId, token: &str) -> bool {
            self.0.lock().unwrap().push((viewport, token.to_owned()));
            true
        }
    }

    #[test]
    fn a_viewport_without_a_wayland_window_is_not_activated() {
        let id = ViewportId::from_hash_of("activation-test-no-window");
        assert!(!NativeActivator.activate(id, "tok"));
    }

    #[test]
    fn destroying_a_window_forgets_its_pointers() {
        let id = ViewportId::from_hash_of("activation-test-destroyed");
        super::native::windows().get_or_insert_default().insert(
            id,
            super::native::WaylandWindow {
                display: 1,
                surface: 2,
            },
        );
        eframe::ViewportHooks::window_destroyed(&Hooks, id);
        assert!(
            super::native::windows()
                .as_ref()
                .is_none_or(|m| !m.contains_key(&id))
        );
    }
}
