//! zalor's scripted fake backend (no network): a stand-in for the real Zalo client, so the app
//! can be clicked through — and, on the web, served — without an account.
//!
//! [`FakeBackend`] implements [`Backend`] with a hard-coded script of conversations, messages
//! and (with the `calls` feature) simulated 1-1 calls. It runs on any async executor: the desktop
//! app drives it with tokio, the web build with `wasm_bindgen_futures::spawn_local`; [`rt`] hides
//! the difference (spawn, sleep and the wall clock all behave differently on `wasm32`).

mod account;
mod attach;
pub mod backend;
mod business;
mod chat_extras;
mod contacts;
mod fake;
mod group_admin;
mod password;
pub mod rt;
mod todo;

pub use backend::Backend;
pub use fake::{FakeBackend, FakeScript, set_connection_log};

#[cfg(feature = "calls")]
pub use fake::{CallVideo, CallVideoFactory};
