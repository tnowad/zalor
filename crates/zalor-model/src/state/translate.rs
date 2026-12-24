//! Message translation intents on [`State`] (`crate::translate`).

use super::State;
use crate::event::Command;
use crate::ids::ConvId;
use crate::translate::{TransLang, Translation};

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
        if self.e2ee(conv).is_some() {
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
