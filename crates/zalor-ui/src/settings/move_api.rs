//! What the "Move to another device" card and the app say to each other. The work (the local
//! network, the files) is the app's (`zalor_backend::transfer`), which installs a [`Mover`];
//! where none is installed (the web build, the fake backend) the card is not shown.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use zalor_model::QrImage;

use crate::backup_ui::Password;

/// What is moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum What {
    /// Chats, settings and downloaded files.
    #[default]
    All,
    /// Chats and settings.
    NoFiles,
    /// Settings, folders and notes.
    Settings,
}

/// What the sending side was asked for.
#[derive(Clone, Default)]
pub struct SendOptions {
    pub what: What,
    /// Set only after the hidden chats' PIN was typed.
    pub hidden_chats: bool,
    /// [`crate::move_prefs::Portable`] as bytes.
    pub prefs: Vec<u8>,
}

zalo_redact::redacted_debug!(struct SendOptions { what, hidden_chats });

/// Why a move stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NotSignedIn,
    /// No address on a local network.
    NoNetwork,
    /// The code is mistyped or is not one.
    BadCode,
    /// Nothing answers at the code's address, or it is not the device that showed it.
    Unreachable,
    /// The code's or the move's time is over.
    Expired,
    /// The sending side said no.
    Refused,
    /// The other device is signed in to another account.
    OtherAccount,
    /// Another device is connected already.
    Busy,
    /// The other side runs a version that speaks differently.
    Version,
    /// The other side cancelled.
    Cancelled,
    /// The app was locked.
    Locked,
    /// What arrived is not what was announced, or cannot be read.
    Damaged,
    /// Not enough free space, or a file cannot be written.
    Disk,
    /// Which chats are hidden is not known yet.
    HiddenUnknown,
    /// The file's password is missing or wrong.
    WrongPassword,
    /// The file is not a zalor backup.
    NotBackup,
    /// It stopped while adding: this much was added already, chats and drafts were not.
    Partly(Parts),
}

/// Parts of a move: those added before it stopped, or those that could not be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent parts")]
pub struct Parts {
    pub history: bool,
    pub imported: bool,
    pub drafts: bool,
    pub stickers: bool,
    pub files: u32,
}

/// Where a move stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// Collecting what is to be moved.
    Preparing,
    /// Sending side: the code is shown.
    Waiting {
        code: String,
        qr: Arc<QrImage>,
        seconds_left: u64,
        bytes: u64,
        /// Older messages did not fit and are left out.
        cut: bool,
    },
    /// Sending side: a device connected; the user compares the number and says yes or no.
    Confirm {
        number: String,
        bytes: u64,
        seconds_left: u64,
        cut: bool,
    },
    /// Receiving side: looking for the other device.
    Connecting,
    /// Receiving side: the number to compare, while the other side decides.
    Compare {
        number: String,
    },
    Running {
        done: u64,
        total: u64,
        seconds_left: Option<u64>,
    },
    Paused {
        done: u64,
        total: u64,
    },
    /// The connection is lost; it goes on by itself when it is back.
    Lost {
        done: u64,
        total: u64,
    },
    /// Receiving side: everything is here and nothing is changed yet.
    Received {
        prefs: Arc<Vec<u8>>,
    },
    Applying,
    Done {
        cut: bool,
    },
    Failed(Failure),
}

/// One move, sending or receiving. Dropping it cancels it and closes the connection.
pub trait Session: Send {
    fn stage(&self) -> Stage;
    /// Sending side, at [`Stage::Confirm`].
    fn confirm(&self, _yes: bool) {}
    /// Receiving side.
    fn pause(&self, _pause: bool) {}
    /// Sending side, at [`Stage::Lost`]: a new code for the same move.
    fn renew(&self) {}
    /// The parts that are there and could not be read, so they do not move.
    fn unread(&self) -> Parts {
        Parts::default()
    }
    /// Receiving side, at [`Stage::Received`]: merge what arrived into this device.
    fn apply(&self) {}
}

pub trait Mover: Send + Sync {
    fn send(&self, options: SendOptions) -> Box<dyn Session>;
    /// `code` as scanned or typed.
    fn receive(&self, code: &str) -> Box<dyn Session>;
    /// The same by way of a file: writes it.
    fn save_file(
        &self,
        path: PathBuf,
        password: Password,
        options: SendOptions,
    ) -> Box<dyn Session>;
    /// Reads one; the session then goes on as a received move does.
    fn open_file(&self, path: PathBuf, password: Password) -> Box<dyn Session>;
    /// Where a phone writes the file before the user says where it goes.
    fn scratch_file(&self, _name: &str) -> Option<PathBuf> {
        None
    }
    /// Whether the device is on a network that may cost money.
    fn metered(&self) -> bool {
        false
    }
}

static MOVER: Mutex<Option<Arc<dyn Mover>>> = Mutex::new(None);

pub fn set_mover(mover: Arc<dyn Mover>) {
    *MOVER.lock().unwrap_or_else(PoisonError::into_inner) = Some(mover);
}

pub(crate) fn mover() -> Option<Arc<dyn Mover>> {
    MOVER.lock().unwrap_or_else(PoisonError::into_inner).clone()
}
