//! Whether keys, drops and pastes are meant for what is on screen, by what lies over it in the
//! window being drawn.

use egui::Context;

/// Whether a dialog, or the picture or video viewer, lies over the window.
pub(crate) fn window_covered(ctx: &Context) -> bool {
    let over = ctx.memory(|m| m.top_modal_layer().is_some()) || crate::image_viewer::is_open(ctx);
    #[cfg(not(target_arch = "wasm32"))]
    let over = over || crate::video_viewer::is_open() || crate::sticker_maker::is_open(ctx);
    over
}

/// Whether input that names no place (a held key, a dropped file) is meant for what is on
/// screen: nothing lies over it, a menu or a panel included.
pub(crate) fn pane_has_input(ctx: &Context) -> bool {
    !egui::Popup::is_any_open(ctx) && !window_covered(ctx)
}
