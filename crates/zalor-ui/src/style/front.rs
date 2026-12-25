//! Whether keys, drops and pastes are meant for what is on screen, by what lies over it in the
//! window being drawn.

use egui::{Context, Event, Id, LayerId, Order, PointerButton, Response, ViewportId};

/// Whether a dialog, or the picture or video viewer, lies over the window.
pub(crate) fn window_covered(ctx: &Context) -> bool {
    let over = ctx.memory(|m| m.top_modal_layer().is_some()) || viewer_open(ctx);
    #[cfg(not(target_arch = "wasm32"))]
    let over = over || crate::sticker_maker::is_open(ctx);
    over
}

/// The picture or video viewer is over this window; only the main one has them.
fn viewer_open(ctx: &Context) -> bool {
    if ctx.viewport_id() != ViewportId::ROOT {
        return false;
    }
    let open = crate::image_viewer::is_open(ctx);
    #[cfg(not(target_arch = "wasm32"))]
    let open = open || crate::video_viewer::is_open();
    open
}

/// Whether a viewer lies over the dialog drawn in `dialog`, so that Escape is the viewer's.
pub(crate) fn viewer_over(ctx: &Context, dialog: LayerId) -> bool {
    if !viewer_open(ctx) {
        return false;
    }
    let area = |id: Id| LayerId::new(Order::Foreground, id.with("area"));
    let picture = area(crate::image_viewer::id());
    #[cfg(not(target_arch = "wasm32"))]
    let layers = [picture, area_video()];
    #[cfg(target_arch = "wasm32")]
    let layers = [picture];
    ctx.memory(|m| {
        layers.iter().any(|front| {
            m.areas().visible_last_frame(front) && crate::covered::below(m, dialog, *front)
        })
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn area_video() -> LayerId {
    LayerId::new(
        Order::Foreground,
        crate::image_viewer::id().with("video-area"),
    )
}

/// Set by the keyboard's plugin: the press that is down now only stopped a gliding list.
pub(crate) fn stopped_glide() -> Id {
    Id::unique("zalor-stopped-glide")
}

/// Whether `response` was pressed once and on purpose, for what one press sends by itself (a
/// sticker, a GIF, the like, a reaction): not the second press of a double click, not the press
/// that stopped a gliding list, not a key held down. A drag and a long press are no click to
/// egui, and what a dialog or viewer covers takes no press.
pub(crate) fn one_press(response: &Response) -> bool {
    let stopped = response.clicked_by(PointerButton::Primary)
        && response
            .ctx
            .data(|d| d.get_temp::<bool>(stopped_glide()))
            .unwrap_or(false);
    let repeated = response.ctx.input(|i| {
        i.events
            .iter()
            .any(|e| matches!(e, Event::Key { repeat: true, .. }))
    });
    let again = response.double_clicked() || response.triple_clicked();
    response.clicked() && !again && !stopped && !repeated
}

/// Whether input that names no place (a held key, a dropped file) is meant for what is on
/// screen: nothing lies over it, a menu or a panel included.
pub(crate) fn pane_has_input(ctx: &Context) -> bool {
    !egui::Popup::is_any_open(ctx) && !window_covered(ctx)
}

/// The chat that was open when a picture that waited came in, for the box that takes it.
pub(crate) fn pasted_from() -> Id {
    Id::unique("zalor-pasted-from")
}
