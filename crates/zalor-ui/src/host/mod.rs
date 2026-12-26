//! One chat drawn on a surface of its own, beside the main window: what a bubble hosts. No
//! platform code here, so that its rules are tested on the desktop.
//!
//! The app's lock and settings are the process's, not the surface's. The lock is read from
//! [`crate::app_lock_ui`], which the surface cannot write; the settings come from [`HostPrefs`].
//! Both are known before anything of the account is drawn, or nothing is.

mod core;
mod prefs;

pub use self::core::{Blocked, Shown, SurfaceCore};
pub use prefs::HostPrefs;

#[cfg(test)]
mod core_tests;
