//! Writes chats to a folder or a zip file: a static HTML page, plain text and JSON
//! (docs/export.md describes the files).
//!
//! The crate reads messages through [`Source`] and words what is not typed by a person through
//! [`Words`]; it decides nothing about who may export what. The caller keeps hidden chats
//! behind their PIN, leaves disappearing messages out of the source and says which chats have
//! sharing blocked ([`Chat::protected`]).
//!
//! Everything in a message comes from outside. In the HTML it is escaped and the page loads
//! nothing but the export's own files and runs no script; in the text file a message cannot
//! start a line that reads like another message; file names are never taken as they come.
// A browser has nowhere to write an export: the app only needs the words there.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use zalor_model::{ConvId, IncomingMessage, UserId};

mod entry;
mod html;
mod json;
mod media;
mod text;
mod time;

#[cfg(not(target_arch = "wasm32"))]
mod run;
#[cfg(not(target_arch = "wasm32"))]
mod sink;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use media::{safe_name, wanted_download};
#[cfg(not(target_arch = "wasm32"))]
pub use run::{Publish, run, write_json, run_committed};
pub use time::parse_date;

/// Messages of one HTML page.
pub const PAGE_SIZE: usize = 2000;

/// Where messages and media come from: the app's loaded messages, the history on this device.
pub trait Source {
    /// Calls `each` for every message of `chat`, oldest first, and stops at its first error.
    /// Asked once per output format, so it must give the same messages each time.
    fn messages(
        &self,
        chat: &ConvId,
        each: &mut dyn FnMut(&IncomingMessage) -> io::Result<()>,
    ) -> io::Result<()>;

    /// The name to show for `user`, if known.
    fn name(&self, user: &UserId) -> Option<String>;

    /// Every name known, so that initials can replace those in lines that only spell a name.
    fn people(&self) -> Vec<String> {
        Vec::new()
    }

    /// The file on this device that holds what is at `url`, if there is one.
    fn local_file(&self, url: &str) -> Option<PathBuf>;

    /// Whether this device holds what is at `url` only still encrypted, so that
    /// [`Self::local_file`] gives nothing.
    fn only_encrypted(&self, _url: &str) -> bool {
        false
    }
}

/// The words of the export, in the language of whoever makes it.
pub trait Words {
    /// The language code of the HTML page (`en`, `vi`).
    fn language(&self) -> String;
    /// The text of `key`, one of [`KEYS`].
    fn word(&self, key: &'static str) -> String;
    /// A message that is not typed text (a call, a sticker, a system line) as one line.
    fn line(&self, body: &zalor_model::MessageBody) -> String;
    /// A system line the model keeps as data ([`zalor_model::system_line`]) as text.
    fn system(&self, text: &str) -> String;
}

/// Every key [`Words::word`] is asked for.
pub const KEYS: [&str; 16] = [
    "export.you",
    "export.someone",
    "export.reactions",
    "export.exported_on",
    "export.messages",
    "export.not_on_device",
    "export.sharing_blocked",
    "export.previous",
    "export.next",
    "export.page",
    "export.all_chats",
    "export.photo",
    "export.video",
    "export.voice",
    "export.file",
    "export.sticker",
];

/// One chat to export.
#[derive(Clone)]
pub struct Chat {
    pub id: ConvId,
    pub name: String,
    pub group: bool,
    /// Sharing is blocked in this chat: its photos and videos stay out.
    pub protected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Formats {
    pub html: bool,
    pub text: bool,
    pub json: bool,
}

impl Default for Formats {
    fn default() -> Self {
        Self {
            html: true,
            text: true,
            json: true,
        }
    }
}

/// Which media files are copied into the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct Include {
    /// Photos, GIFs and stickers.
    pub pictures: bool,
    pub videos: bool,
    pub voice: bool,
    pub files: bool,
}

impl Default for Include {
    fn default() -> Self {
        Self {
            pictures: true,
            videos: true,
            voice: true,
            files: true,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Target {
    /// A folder, which must not exist or be empty.
    Folder(PathBuf),
    /// A zip file; with a password, encrypted with AES-256 (`WinZip` AE-2).
    Zip {
        path: PathBuf,
        password: Option<String>,
    },
}

#[derive(Clone)]
pub struct Options {
    pub formats: Formats,
    pub include: Include,
    /// Messages from this time (ms since the epoch) on.
    pub from: Option<i64>,
    /// Messages before this time.
    pub to: Option<i64>,
    /// Initials instead of names.
    pub initials: bool,
    /// The account that exports: its messages are marked as its own.
    pub me: UserId,
    /// Seconds east of UTC for the times shown; `None` for this computer's zone.
    pub offset: Option<i32>,
    /// When the export is made (ms since the epoch).
    pub now: i64,
    pub page_size: usize,
}

impl Options {
    pub fn new(me: UserId, now: i64) -> Self {
        Self {
            formats: Formats::default(),
            include: Include::default(),
            from: None,
            to: None,
            initials: false,
            me,
            offset: None,
            now,
            page_size: PAGE_SIZE,
        }
    }
}

/// How far the export is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Message writes done, over all chats and formats.
    pub done: u64,
    /// Of this many, once the first format has counted them.
    pub total: Option<u64>,
}

/// What was written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub messages: u64,
    pub media: u64,
    /// Media the options ask for that is not on this device.
    pub missing: u64,
    /// Of those, the ones that are here only still encrypted ([`Source::only_encrypted`]).
    pub encrypted: u64,
}

/// Watches and stops a running export.
pub struct Watch<'a> {
    pub cancel: &'a AtomicBool,
    pub progress: &'a mut dyn FnMut(Progress),
}

/// Whether `error` is the end of a cancelled export.
pub fn is_cancelled(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted
}
