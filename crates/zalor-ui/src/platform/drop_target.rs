//! Which chat row is under something dragged in from another app, so that the row can say so
//! and the drop can be meant for that chat. The system says where the drag is (window pixels);
//! the rows, as they are drawn, answer.

use std::sync::{Mutex, PoisonError};

use egui::{Pos2, Rect, Ui};
use zalor_model::ConvId;

#[derive(Default)]
struct Drag {
    /// Where the drag is, in window pixels.
    at: Option<(f32, f32)>,
    /// The chat whose row is there.
    over: Option<ConvId>,
}

static DRAG: Mutex<Drag> = Mutex::new(Drag {
    at: None,
    over: None,
});

fn drag() -> std::sync::MutexGuard<'static, Drag> {
    DRAG.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The drag is at `at` (window pixels), or has left or ended. Callable from any thread.
pub fn moved(at: Option<(f32, f32)>) {
    let mut drag = drag();
    if drag.at != at {
        drag.at = at;
        drag.over = None;
        drop(drag);
        super::wake();
    }
}

/// The chat whose row the drag is over.
pub fn over() -> Option<ConvId> {
    drag().over.clone()
}

/// Whether the drag is over this chat's row, drawn at `rect`. A row that something lies over or
/// that cannot be used does not count.
pub(crate) fn row(ui: &Ui, rect: Rect, conv: &ConvId) -> bool {
    let at = drag().at;
    let Some((x, y)) = at else { return false };
    let scale = ui.ctx().pixels_per_point();
    let at = Pos2::new(x / scale, y / scale);
    if !ui.is_enabled()
        || !rect.intersect(ui.clip_rect()).contains(at)
        || ui.ctx().layer_id_at(at) != Some(ui.layer_id())
    {
        return false;
    }
    drag().over = Some(conv.clone());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Sense, vec2};

    #[test]
    fn the_row_under_a_drag_is_the_target_until_the_drag_moves_on() {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(2.0);
        let chat = ConvId::new("u:1");
        let mut lit = Vec::new();
        let mut frame = |at| {
            moved(at);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(200.0, 60.0), Sense::hover());
                lit.push(row(ui, rect, &chat));
            });
            out.textures_delta.clear();
            over()
        };
        // The first pass of a context has no layers to ask about yet.
        frame(None);
        // Window pixels: twice the points.
        assert_eq!(frame(Some((100.0, 60.0))), Some(chat.clone()));
        assert_eq!(frame(Some((100.0, 700.0))), None);
        assert_eq!(frame(Some((100.0, 60.0))), Some(chat.clone()));
        assert_eq!(frame(None), None);
    }
}
