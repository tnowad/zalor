//! The chat switches that live on this device (Enter sends, voice messages in sequence, voice to
//! text without asking, where an unread chat opens, QR detection in viewed photos), handed to
//! the widgets every frame along with the floating react button; and the sticker suggestion
//! strip's "turn off" on its way back to the preferences.

use egui::{Context, Id};
use serde::{Deserialize, Serialize};

/// Kept in [`crate::AppPrefs::chat`] and `settings.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct ChatPrefs {
    /// Enter sends the message; off, Enter starts a new line and Ctrl+Enter sends.
    pub enter_sends: bool,
    /// When a voice message ends, the next one of the open conversation plays.
    pub play_voices_in_sequence: bool,
    /// Received voice messages are converted to text as they are shown.
    pub auto_voice_text: bool,
    /// A chat with unread messages opens at the first of them, not at the newest one.
    pub open_at_last_seen: bool,
    /// Look for QR codes in the photo shown in the viewer, and offer what they say.
    pub detect_qr: bool,
    /// Search finds photos by their words (`crate::ocr::index`). Off unless turned on.
    pub photo_search: bool,
    /// Videos on screen play by themselves, without sound (`crate::media::autoplay`).
    pub autoplay_videos: bool,
    /// A deleted conversation can be taken back for a few seconds (`crate::undo_delete`).
    pub undo_delete: bool,
    /// Underline misspelled words while writing (on this device only).
    pub spellcheck: bool,
    /// Offer emoji for the typed word.
    pub emoji_suggest: bool,
    /// Ask before `@All` in a large group, many files at once, files to a rarely written chat.
    pub ask_mention_all: bool,
    pub ask_many_files: bool,
    pub ask_rare_file: bool,
    /// The size of message text: an index into `TEXT_SIZES`.
    pub text_size: u8,
}

/// The message text sizes of Settings (label key, scale), "Small" to "Very large".
pub(crate) const TEXT_SIZES: [(&str, f32); 4] = [
    ("settings.text_size_small", 0.87),
    ("settings.text_size_medium", 1.0),
    ("settings.text_size_large", 1.2),
    ("settings.text_size_huge", 1.4),
];

impl ChatPrefs {
    /// How much message text is scaled.
    pub(crate) fn text_scale(self) -> f32 {
        TEXT_SIZES
            .get(usize::from(self.text_size))
            .map_or(1.0, |s| s.1)
    }
}

impl Default for ChatPrefs {
    fn default() -> Self {
        Self {
            enter_sends: true,
            play_voices_in_sequence: false,
            auto_voice_text: false,
            open_at_last_seen: false,
            detect_qr: true,
            photo_search: false,
            autoplay_videos: false,
            undo_delete: false,
            spellcheck: true,
            emoji_suggest: true,
            ask_mention_all: true,
            ask_many_files: true,
            ask_rare_file: false,
            text_size: 1,
        }
    }
}

fn id() -> Id {
    Id::unique("zalor-chat-prefs")
}

fn react_id() -> Id {
    Id::unique("zalor-chat-react-button")
}

fn off_id() -> Id {
    Id::unique("zalor-chat-suggest-off")
}

/// Hands the preferences to the widgets (each frame, before they are drawn).
pub(crate) fn set(ctx: &Context, prefs: ChatPrefs) {
    ctx.data_mut(|d| d.insert_temp(id(), prefs));
}

/// How large message text is drawn against its normal size: the user's choice, and what a
/// phone's font size asks beyond the zoom (`platform::system_config`).
pub(crate) fn message_scale(ctx: &egui::Context) -> f32 {
    get(ctx).text_scale() * crate::layout::system_text_rest(ctx)
}

pub(crate) fn get(ctx: &Context) -> ChatPrefs {
    ctx.data(|d| d.get_temp(id())).unwrap_or_default()
}

pub(crate) fn set_react_button(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(react_id(), on));
}

pub(crate) fn react_button(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(react_id())).unwrap_or(true)
}

pub(crate) fn turn_off_suggestions(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(off_id(), true));
}

pub(crate) fn take_suggestions_off(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(off_id()))
        .unwrap_or(false)
}
