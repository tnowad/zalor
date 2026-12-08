//! Monotonic and wall-clock time that also works in the browser.
//!
//! On `wasm32-unknown-unknown`, `std::time::Instant::now` and `std::time::SystemTime::now` panic
//! with "time not implemented on this platform". `web-time` reads `performance.now()` and
//! `Date.now()` there, and is a transparent re-export of `std::time` everywhere else, so the same
//! `use crate::clock::{Instant, SystemTime};` works on the desktop and the web.

#[cfg(not(target_arch = "wasm32"))]
pub use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
pub use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};
