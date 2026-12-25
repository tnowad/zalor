//! Message translation intents on [`State`] (`crate::translate`).
//!
//! [`State`]'s voice-to-text conversions, by the voice message's URL.

use super::State;
use crate::event::Command;
use crate::ids::ConvId;
use crate::translate::{TransLang, Translation};
use crate::voice_text::VoiceText;

impl State {
    /// What the server last said about maintenance.
    pub fn maintenance(&self) -> crate::maintenance::Maintenance {
        self.maintenance
    }

    pub fn translation(&self) -> Option<&Translation> {
        self.translator.current()
    }

    /// Translates `text`, a message of `conv`; `None` when signed out, the chat is end-to-end
    /// encrypted (the PC does not send those to Zalo AI) or the text cannot be translated.
    pub fn translate(
        &mut self,
        conv: &ConvId,
        text: &str,
        target: Option<TransLang>,
    ) -> Option<Command> {
        self.account()?;
        if !self.may_look_up(conv) {
            return None;
        }
        self.translator
            .start(conv, text, target)
            .map(Command::Translate)
    }

    pub fn close_translation(&mut self) {
        self.translator.close();
    }
}

impl State {
    /// Where the conversion of `url` is, if it was asked for.
    pub fn voice_text(&self, url: &str) -> Option<&VoiceText> {
        self.voice_texts.get(url)
    }

    /// Moves when a conversion's state does (the log lays its card out again).
    pub fn voice_text_rev(&self) -> u64 {
        self.voice_text_rev
    }

    /// Asks for the text of the voice message at `url` in `conv`, unless it is coming or
    /// known. Zalo AI fetches the recording itself, so only for a chat known not to be
    /// end-to-end encrypted ([`Self::may_look_up`]).
    pub fn request_voice_text(&mut self, conv: &ConvId, url: &str) -> Option<Command> {
        let ask = matches!(
            self.voice_texts.get(url),
            None | Some(VoiceText::Failed { retry: true })
        );
        if !ask || url.is_empty() || self.account().is_none() || !self.may_look_up(conv) {
            return None;
        }
        self.set_voice_text(url.to_owned(), VoiceText::Pending);
        Some(Command::VoiceToText {
            url: url.to_owned(),
        })
    }

    pub(in crate::state) fn set_voice_text(&mut self, url: String, state: VoiceText) {
        self.voice_texts.insert(url, state);
        self.voice_text_rev += 1;
    }
}
