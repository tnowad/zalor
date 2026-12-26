//! Whether the X server has the root window mapped.
//!
//! A window closed to the tray on X11 still gets focus reports that arrive late, and winit has no
//! way to tell them from a window that something mapped again, so [`crate::lifecycle`] asks the
//! server. Off X11 there is no answer.

#[cfg(target_os = "linux")]
mod native {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};

    use x11rb::protocol::xproto::{ConnectionExt as _, MapState};
    use x11rb::rust_connection::RustConnection;

    /// The root window's X11 id; 0 while there is none.
    static ROOT: AtomicU32 = AtomicU32::new(0);
    static CONNECTION: OnceLock<Option<RustConnection>> = OnceLock::new();

    pub(crate) fn set_root(window: u32) {
        ROOT.store(window, Ordering::Relaxed);
    }

    pub(crate) fn root_mapped() -> Option<bool> {
        let window = ROOT.load(Ordering::Relaxed);
        if window == 0 {
            return None;
        }
        let connection = CONNECTION
            .get_or_init(|| x11rb::connect(None).ok().map(|(connection, _)| connection))
            .as_ref()?;
        let reply = connection
            .get_window_attributes(window)
            .ok()?
            .reply()
            .ok()?;
        Some(reply.map_state != MapState::UNMAPPED)
    }
}

#[cfg(target_os = "linux")]
pub(crate) use native::{root_mapped, set_root};

#[cfg(not(target_os = "linux"))]
pub(crate) fn root_mapped() -> Option<bool> {
    None
}
