//! Text recognition in pictures, on the device only (`docs/ocr.md`).
//!
//! [`detect`] finds the engine this system has: an installed Tesseract, else Windows' or
//! macOS's own. Without one it says `None` and the app does not show the feature. Nothing here
//! opens a connection or writes a file: the picture goes to the engine in memory (to Tesseract
//! through a pipe) and the words come back in memory.

mod engine;
pub mod find;
mod page;
pub mod tesseract;

#[cfg(target_os = "macos")]
mod apple;

#[cfg(windows)]
mod windows_ocr;

pub use engine::{Cancel, Engine, Error, Info, Limits, Picture, detect, recognise, system_engine};
pub use page::{Line, Page, Rect, Word};
