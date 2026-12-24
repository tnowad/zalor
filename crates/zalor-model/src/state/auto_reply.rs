//! Auto reply intents on [`State`] (`crate::auto_reply`).

use super::State;
use crate::auto_reply::{AutoReplies, AutoReplyCommand};
use crate::event::Command;

impl State {
    pub fn auto_replies(&self) -> &AutoReplies {
        &self.auto_replies
    }

    /// Loads, saves or deletes rules; `None` when signed out or the rule is incomplete.
    pub fn auto_reply(&mut self, command: AutoReplyCommand) -> Option<Command> {
        self.account()?;
        self.auto_replies.start(command).map(Command::AutoReply)
    }
}
