//! Template messages: Official Account lists (`chat.list.action`), e-cards (`chat.ecard`),
//! server widgets (`chat.webcontent`) and any other card-shaped message zalor has no dedicated
//! view for (docs/re/oa-templates.md). One shape covers them all, so an unknown template still
//! shows its title, text, picture and buttons, never raw JSON.
//!
//! What an Official Account's card button, list row or quick-reply chip does when it is not a
//! plain web link (docs/re/oa-templates.md §6). The client reads these from the wire; the UI
//! carries them out, asking first where an action sends something or leaves the app.

use crate::UserId;
use serde::{Deserialize, Serialize};
/// What kind of template it was, for the layout and the preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TemplateKind {
    /// An Official Account message: a banner header and list rows (`chat.list.action`).
    #[default]
    OaList,
    /// A greeting card: a background picture, an avatar, a title and buttons (`chat.ecard`).
    Ecard,
    /// A server-rendered widget (`chat.webcontent`, "zinstant"): its text and buttons.
    Widget,
    /// A card-shaped message of a type or action zalor does not know.
    Generic,
}

/// A header or a row of a template.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TemplateItem {
    pub title: String,
    pub description: String,
    /// A picture: the banner of a header, the square thumbnail of a row.
    pub thumb_url: Option<String>,
    /// Opened in the browser on click.
    pub url: Option<String>,
    /// What a click does when it is not a web link.
    #[serde(default)]
    pub action: Option<crate::CardAction>,
}

zalo_redact::redacted_debug!(
    struct TemplateItem {}
);

/// A button under a template.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TemplateButton {
    pub label: String,
    /// Opened in the browser on click; `None` for actions only the phone can do.
    pub url: Option<String>,
    /// What a click does when it is not a web link.
    #[serde(default)]
    pub action: Option<crate::CardAction>,
}

zalo_redact::redacted_debug!(
    struct TemplateButton {}
);

/// A template message.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Template {
    pub kind: TemplateKind,
    /// The top part: banner picture, title, text.
    pub header: Option<TemplateItem>,
    /// List rows under the header (thumbnail and title).
    pub rows: Vec<TemplateItem>,
    pub buttons: Vec<TemplateButton>,
    /// A round avatar on the banner (e-cards).
    pub avatar_url: Option<String>,
    /// The one-line text for the chat list.
    pub preview: String,
    /// A widget's layout document (`params.item.data_url`), fetched and drawn by the UI; the
    /// fields above are its fallback.
    #[serde(default)]
    pub data_url: Option<String>,
    /// Chips offered with the message.
    #[serde(default)]
    pub quick_replies: Vec<crate::QuickReply>,
}

zalo_redact::redacted_debug!(
    struct Template {}
);

impl Template {
    /// The chat-list line: the preview, else the header's or first row's title, else a tag.
    pub fn preview_text(&self) -> String {
        let title = self
            .header
            .iter()
            .chain(&self.rows)
            .map(|i| i.title.trim())
            .find(|t| !t.is_empty());
        let text = if self.preview.trim().is_empty() {
            title.unwrap_or_default()
        } else {
            self.preview.trim()
        };
        let line = text.lines().next().unwrap_or_default();
        match (self.kind, line.is_empty()) {
            (TemplateKind::Ecard, true) => "[Ecard]".to_owned(),
            (TemplateKind::Widget, true) => "[Media]".to_owned(),
            (_, true) => "[Message]".to_owned(),
            (_, false) => line.to_owned(),
        }
    }
}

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
