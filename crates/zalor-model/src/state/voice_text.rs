//! [`State`]'s voice-to-text conversions, by the voice message's URL.

use super::State;
use crate::event::Command;
use crate::voice_text::VoiceText;

impl State {
    /// Where the conversion of `url` is, if it was asked for.
    pub fn voice_text(&self, url: &str) -> Option<&VoiceText> {
        self.voice_texts.get(url)
    }

    /// Moves when a conversion's state does (the log lays its card out again).
    pub fn voice_text_rev(&self) -> u64 {
        self.voice_text_rev
    }

    /// Asks for the text of the voice message at `url`, unless it is coming or known.
    pub fn request_voice_text(&mut self, url: &str) -> Option<Command> {
        let ask = matches!(
            self.voice_texts.get(url),
            None | Some(VoiceText::Failed { retry: true })
        );
        if !ask || url.is_empty() || self.account().is_none() {
            return None;
        }
        self.set_voice_text(url.to_owned(), VoiceText::Pending);
        Some(Command::VoiceToText {
            url: url.to_owned(),
        })
    }

    pub(super) fn set_voice_text(&mut self, url: String, state: VoiceText) {
        self.voice_texts.insert(url, state);
        self.voice_text_rev += 1;
    }
}
