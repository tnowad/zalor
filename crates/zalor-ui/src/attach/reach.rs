//! Whether what is pasted or dropped on the window may reach the chat on screen.

use egui::Context;

/// The one answer for paste, drop and whatever else puts content into a chat without a choice of
/// chat: no while anything lies over the chat (a dialog, sheet, menu, panel, viewer or the sticker
/// maker) or another text field has the keyboard. The app lock and "no chat open" need no asking:
/// no conversation is drawn then.
pub(crate) fn input_reaches_chat(ctx: &Context) -> bool {
    if egui::Popup::is_any_open(ctx)
        || ctx.memory(|m| m.top_modal_layer().is_some())
        || crate::image_viewer::is_open(ctx)
    {
        return false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::video_viewer::is_open() || crate::sticker_maker::is_open(ctx) {
        return false;
    }
    let composer = crate::composer::input_id();
    !ctx.memory(egui::Memory::focused)
        .is_some_and(|id| id != composer && egui::TextEdit::load_state(ctx, id).is_some())
}
