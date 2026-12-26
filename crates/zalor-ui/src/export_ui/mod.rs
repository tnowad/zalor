//! "Export chat" (docs/export.md): the dialog, and the job that writes the files with
//! `zalor-export` off the UI thread.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use zalor_export::Words;
use zalor_model::{ConvId, IncomingMessage, MessageBody};

use crate::i18n::{Lang, t_dyn, with_lang};
use crate::system_line;

#[cfg(not(target_arch = "wasm32"))]
mod data;
#[cfg(not(target_arch = "wasm32"))]
mod dialog;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use dialog::ExportUi;

/// What the app's backend reads from this device for an export, without connecting.
#[derive(Clone, Copy)]
pub struct LocalData {
    /// `(uid, chat)`: the messages in the history on this device, oldest first. An error when
    /// they cannot be read now: an export without them would pass for all of the chat.
    pub history: fn(&str, &ConvId) -> std::io::Result<Vec<IncomingMessage>>,
    /// `(uid, url)`: the file on this device that holds what is at `url`.
    pub file: fn(&str, &str) -> Option<PathBuf>,
    /// `(uid, url)`: whether this device holds it only still encrypted.
    pub locked: fn(&str, &str) -> bool,
    /// A private folder for a zip that the system's picker copies out (Android).
    pub temp: fn() -> Option<PathBuf>,
    /// `uid`: the sign-in an export is made for. Does not block.
    pub session: fn(&str) -> u64,
    /// `(uid, session, stop)`: sets `stop` at the sign-out that ends that sign-in, at once.
    pub watch: fn(&str, u64, &Arc<AtomicBool>),
    /// `(uid, session, write)`: runs `write` unless that sign-in has ended; false then. A
    /// sign-out comes before or after it, never during. Not with the model locked.
    pub commit: fn(&str, u64, &mut dyn FnMut()) -> bool,
}

static LOCAL: OnceLock<LocalData> = OnceLock::new();

/// Called once by the app. Without it an export has the loaded messages only.
pub fn set_local_data(data: LocalData) {
    let _ = LOCAL.set(data);
}

/// What [`set_local_data`] was given, for who else reads the device's files.
#[cfg(any(target_os = "android", test))]
pub(crate) fn local_data() -> Option<LocalData> {
    LOCAL.get().copied()
}

/// The words of an export in one language, for the app and `zalor export`.
pub struct UiWords(pub Lang);

impl Words for UiWords {
    fn language(&self) -> String {
        self.0.code().to_owned()
    }

    fn word(&self, key: &'static str) -> String {
        with_lang(self.0, || t_dyn(key).to_owned())
    }

    fn line(&self, body: &MessageBody) -> String {
        with_lang(self.0, || system_line::body_line(body))
    }

    fn system(&self, text: &str) -> String {
        with_lang(self.0, || {
            let worded = system_line::localize(text);
            if worded == text {
                system_line::message(text)
            } else {
                worded
            }
        })
    }
}
