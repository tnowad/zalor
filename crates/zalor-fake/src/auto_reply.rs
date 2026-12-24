//! The scripted backend's auto-replies: kept in memory, answered at once.

use std::sync::{Arc, Mutex, PoisonError};

use zalor_model::{AutoReplyCommand, AutoReplyEvent, ClientEvent, ReplyRule};

use crate::fake::Shared;

static RULES: Mutex<Vec<ReplyRule>> = Mutex::new(Vec::new());

pub(super) fn command(shared: &Arc<Shared>, command: AutoReplyCommand) {
    let mut rules = RULES.lock().unwrap_or_else(PoisonError::into_inner);
    match command {
        AutoReplyCommand::Load => {}
        AutoReplyCommand::Save(mut rule) => {
            if let Some(old) = rules.iter_mut().find(|r| r.id == rule.id) {
                *old = rule;
            } else {
                rule.id = (rules.len() + 1).to_string();
                rules.push(rule);
            }
        }
        AutoReplyCommand::Delete { id } => rules.retain(|r| r.id != id),
    }
    shared.emit(ClientEvent::AutoReply(AutoReplyEvent::Loaded(
        rules.clone(),
    )));
}
