//! The chat switches of Zalo Android's settings that live on this device: Enter sends, HD
//! photos, voice messages in sequence, voice to text without asking and where a chat with
//! unread messages opens, and QR detection in viewed photos.

use egui::{Context, Id};
use serde::{Deserialize, Serialize};

/// Kept in [`crate::AppPrefs::chat`] and `settings.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct ChatPrefs {
    /// Enter sends the message; off, Enter starts a new line and Ctrl+Enter sends.
    pub enter_sends: bool,
    /// Photos go at their original size.
    pub hd_photos: bool,
    /// When a voice message ends, the next one of the open conversation plays.
    pub play_voices_in_sequence: bool,
    /// Received voice messages are converted to text as they are shown.
    pub auto_voice_text: bool,
    /// A chat with unread messages opens at the first of them, not at the newest one.
    pub open_at_last_seen: bool,
    /// Look for QR codes in the photo shown in the viewer, and offer what they say.
    pub detect_qr: bool,
}

impl Default for ChatPrefs {
    fn default() -> Self {
        Self {
            enter_sends: true,
            hd_photos: false,
            play_voices_in_sequence: false,
            auto_voice_text: false,
            open_at_last_seen: false,
            detect_qr: true,
        }
    }
}

fn id() -> Id {
    Id::unique("zalor-chat-prefs")
}

/// Hands the preferences to the widgets (each frame, before they are drawn).
pub(crate) fn set(ctx: &Context, prefs: ChatPrefs) {
    ctx.data_mut(|d| d.insert_temp(id(), prefs));
}

pub(crate) fn get(ctx: &Context) -> ChatPrefs {
    ctx.data(|d| d.get_temp(id())).unwrap_or_default()
}
