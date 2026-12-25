//! What egui's `ScrollArea` lacks under a finger.

use egui::scroll_area::ScrollAreaOutput;
use egui::{Event, TouchPhase, Ui};

/// Puts an area that can be scrolled up and down into the accessibility tree, so that a
/// screen reader walking past its last row scrolls on (egui has no node of its own for it).
pub(crate) fn mark_list<R>(ui: &Ui, output: &ScrollAreaOutput<R>) {
    let view = output.inner_rect;
    if output.content_size.y <= view.height() + 1.0 {
        return;
    }
    ui.ctx()
        .accesskit_node_builder(output.id.with("a11y-list"), |node| {
            node.set_role(egui::accesskit::Role::ScrollView);
            node.set_bounds(egui::accesskit::Rect {
                x0: view.min.x.into(),
                y0: view.min.y.into(),
                x1: view.max.x.into(),
                y1: view.max.y.into(),
            });
        });
}

/// Makes the first finger drag of a session scroll. Call it after every `ScrollArea` is shown.
///
/// egui hit-tests a press against the last frame's widgets, and before the first touch a scroll
/// area had no drag-to-scroll among them, so that first drag did nothing. This gives it to the
/// area. Rows keep their taps and long presses. With nested areas the inner one, shown first,
/// takes the drag.
pub(crate) fn finger_scroll<R>(ui: &Ui, output: &ScrollAreaOutput<R>) {
    mark_list(ui, output);
    note_glide(ui.ctx(), output);
    let key = output.id.with("finger-ready");
    let touch_seen = ui.input(egui::InputState::has_touch_screen);
    let ready =
        ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(key), touch_seen));
    if ready {
        return;
    }
    let landed = ui.input(|i| {
        // A tap that is over within its frame has nothing left to release a drag.
        if !i.pointer.any_down() {
            return None;
        }
        i.events.iter().find_map(|e| match e {
            Event::Touch {
                phase: TouchPhase::Start,
                pos,
                ..
            } => Some(*pos),
            _ => None,
        })
    });
    let overflows = output.content_size.y > output.inner_rect.height()
        || output.content_size.x > output.inner_rect.width();
    if let Some(pos) = landed
        && overflows
        && ui.is_enabled()
        && output.inner_rect.contains(pos)
        && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
        && ui.ctx().dragged_id().is_none()
    {
        // The id `ScrollArea` gives its drag-to-scroll background.
        ui.ctx().set_dragged_id(output.id.with("area"));
    }
}

fn glide_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique(("zalor-glide", ctx.viewport_id()))
}

/// Remembers that this list still glides.
pub(crate) fn note_glide<R>(ctx: &egui::Context, output: &ScrollAreaOutput<R>) {
    if output.state.velocity() != egui::Vec2::ZERO {
        let (id, pass) = (glide_id(ctx), ctx.cumulative_pass_nr());
        ctx.data_mut(|d| d.insert_temp(id, pass));
    }
}

/// Whether a list glided in the last pass.
pub(crate) fn gliding(ctx: &egui::Context) -> bool {
    let (id, now) = (glide_id(ctx), ctx.cumulative_pass_nr());
    ctx.data(|d| d.get_temp::<u64>(id))
        .is_some_and(|pass| pass + 2 >= now)
}

/// A list that scrolls on its own inside a page or dialog that scrolls too. With large text
/// there is no room for two: the list is then laid out whole, and what is around it scrolls.
pub fn inner_list(
    ui: &mut Ui,
    salt: impl egui::AsIdSalt,
    max_height: f32,
    contents: impl FnOnce(&mut Ui),
) {
    if crate::theme::text_scale() > 1.3 {
        contents(ui);
        return;
    }
    let scrolled = egui::ScrollArea::vertical()
        .id_salt(salt)
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, contents);
    finger_scroll(ui, &scrolled);
}
