//! The questions before a send, where one helps; each has its own switch in Settings.

use egui::Context;
use zalor_model::{ConvId, Mention, RichText, State, Timestamp};

use crate::chat_prefs;

/// `@All` in a group of more members than this is asked about.
const LARGE_GROUP: u32 = 20;
/// Files or photos at once from which it is asked.
const MANY_FILES: usize = 6;
/// A chat written to less recently than this is "rarely written to".
const RARE_MS: i64 = 30 * 24 * 60 * 60 * 1000;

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

/// Whether sending `count` files to `conv` should be asked about first.
pub(crate) fn files(
    ctx: &Context,
    state: &State,
    conv: &ConvId,
    count: usize,
    now: Timestamp,
) -> bool {
    let prefs = chat_prefs::get(ctx);
    let written_lately = || {
        state.messages(conv).is_none_or(|w| {
            w.iter()
                .any(|m| m.outgoing && now.0.saturating_sub(m.ts.0) < RARE_MS)
        })
    };
    prefs.ask_many_files && count >= MANY_FILES
        || prefs.ask_rare_file && count > 0 && !written_lately()
}
