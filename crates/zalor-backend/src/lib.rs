//! zalor's live backend, without a window system of its own: [`real::RealBackend`] on zalo-client
//! and zalo-realtime, the client thread that runs it ([`backend`]) and the chat cache
//! ([`cache`]). The desktop app (`apps/zalor`) and the Android app (`apps/zalor-android`) link
//! it; what only one platform has (D-Bus, the tray, notifications) stays in that app.
// `real` was written as an app module: its docs link to its private submodules.
#![allow(rustdoc::private_intra_doc_links)]

#[cfg(test)]
mod account_dirs_tests;
mod aside;
pub mod backend;
pub mod backup;
pub mod cache;
pub mod call_media;
mod lock_order;
pub mod platform_media;
pub mod real;
pub mod scan_camera;
pub mod service;
pub mod storage;
pub mod transfer;
pub mod video;
