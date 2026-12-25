//! The question before mentioning everybody; it has its own switch in Settings. Files are always
//! asked about (`attach`).

use egui::Context;
use zalor_model::{ConvId, Mention, RichText, State};

use crate::chat_prefs;

/// `@All` in a group of more members than this is asked about.
const LARGE_GROUP: u32 = 20;

/// The members who would be called, when `text` should be asked about first.
pub(crate) fn mention_all(
    ctx: &Context,
    state: &State,
    conv: &ConvId,
    text: &RichText,
) -> Option<u32> {
    if !chat_prefs::get(ctx).ask_mention_all
        || !text
            .mentions
            .iter()
            .any(|m| m.uid.as_str() == Mention::ALL_UID)
    {
        return None;
    }
    match state.conversation(conv)?.kind {
        zalor_model::ConversationKind::Group { member_count } => {
            (member_count > LARGE_GROUP).then_some(member_count)
        }
        zalor_model::ConversationKind::Direct { .. } => None,
    }
}
