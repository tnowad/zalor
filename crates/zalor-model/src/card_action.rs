//! What an Official Account's card button, list row or quick-reply chip does when it is not a
//! plain web link (docs/re/oa-templates.md §6). The client reads these from the wire; the UI
//! carries them out, asking first where an action sends something or leaves the app.

use serde::{Deserialize, Serialize};

use crate::UserId;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CardAction {
    /// A web link.
    Open(String),
    /// Send these texts into the conversation as the user.
    Send(Vec<String>),
    Copy(String),
    /// Show the profile of a person or Official Account.
    Profile(UserId),
    /// Open the conversation with them.
    Chat(UserId),
    /// Digits, optionally with a leading `+`.
    Call(String),
    Sms {
        number: String,
        body: String,
    },
}

zalo_redact::redacted_debug!(
    enum CardAction {
        Open,
        Send,
        Copy,
        Profile,
        Chat,
        Call,
        Sms,
    }
);

/// A chip an Official Account offers with its last message.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickReply {
    pub title: String,
    pub action: CardAction,
}

zalo_redact::redacted_debug!(
    struct QuickReply {}
);
