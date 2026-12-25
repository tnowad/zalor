//! Whether what is pasted on the window may reach the chat on screen.

use egui::Context;

/// The one answer for whatever is pasted into a chat without a choice of chat: not while
/// something lies over the chat, and not while another text field has the keyboard, which the
/// paste is then meant for. A dropped file asks first, so only the former stops it
/// ([`crate::front::pane_has_input`]). Whether a chat is open at all is the caller's to see.
pub(crate) fn input_reaches_chat(ctx: &Context) -> bool {
    let composer = crate::composer::input_id();
    crate::front::pane_has_input(ctx)
        && !ctx
            .memory(egui::Memory::focused)
            .is_some_and(|id| id != composer && egui::TextEdit::load_state(ctx, id).is_some())
}
