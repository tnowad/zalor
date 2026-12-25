//! What leaves zalor at the user's own hand: a drag to another app with a mouse, and Android's
//! Translate and Define on selected text. Nothing is offered in a chat that may not be shared
//! from; callers check that.

use egui::{Rect, Ui};

/// What is dragged out.
#[derive(Debug, PartialEq, Eq)]
pub enum Dragged {
    File(std::path::PathBuf),
    /// Contents that are not in a file yet, under a safe name.
    Bytes {
        name: String,
        bytes: Vec<u8>,
    },
    Text(String),
}

/// One of the system's actions on text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAction {
    Translate,
    Define,
}

/// Whether a mouse drag that began in `rect` has just got going: true once for each press.
/// A finger's drag scrolls, and is never taken.
pub(crate) fn drag_started(ui: &Ui, rect: Rect) -> bool {
    let touch = crate::input_mode::is_touch(ui.ctx());
    let shown = rect.intersect(ui.clip_rect());
    let press = ui.input(|i| {
        let from = i.pointer.press_origin()?;
        (!touch
            && i.pointer.primary_down()
            && i.pointer.is_decidedly_dragging()
            && shown.contains(from))
        .then(|| i.pointer.press_start_time())?
    });
    let Some(press) = press else {
        return false;
    };
    let id = egui::Id::unique("zalor-drag-out");
    let before = ui.data_mut(|d| {
        let before = d.get_temp::<f64>(id);
        d.insert_temp(id, press);
        before
    });
    before.is_none_or(|b| b.to_bits() != press.to_bits())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, pos2, vec2};

    #[test]
    fn a_mouse_drag_from_inside_is_told_once() {
        let ctx = egui::Context::default();
        let inside = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        let mut told = Vec::new();
        let button = |pressed| Event::PointerButton {
            pos: pos2(50.0, 50.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let frames = [
            vec![Event::PointerMoved(pos2(50.0, 50.0)), button(true)],
            vec![Event::PointerMoved(pos2(90.0, 50.0))],
            vec![Event::PointerMoved(pos2(200.0, 50.0))],
            vec![button(false)],
        ];
        for (n, events) in frames.into_iter().enumerate() {
            let input = egui::RawInput {
                events,
                time: Some(n as f64 / 10.0),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| told.push(drag_started(ui, inside)));
            out.textures_delta.clear();
        }
        assert_eq!(told.iter().filter(|t| **t).count(), 1, "{told:?}");
    }
}
