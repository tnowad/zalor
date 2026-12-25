//! What leaves zalor at the user's own hand: a drag to another app with a mouse, and Android's
//! Translate and Define on selected text. Nothing is offered in a chat that may not be shared
//! from; callers check that.

use egui::{Rect, Ui};

/// What is dragged out.
#[derive(Debug, PartialEq, Eq)]
pub enum Dragged {
    File(std::path::PathBuf),
    Text(String),
}

/// One of the system's actions on text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAction {
    Translate,
    Define,
}

/// Whether a press at `from` is one on what `ui` shows in `rect`: the interface is enabled and
/// nothing lies over that spot. Every drag out asks this, or what a viewer, a dialog or a menu
/// covers would leave zalor.
fn pressed_on(ui: &Ui, rect: Rect, from: egui::Pos2) -> bool {
    ui.is_enabled()
        && rect.intersect(ui.clip_rect()).contains(from)
        && ui.ctx().layer_id_at(from) == Some(ui.layer_id())
}

/// Whether a mouse drag that began in `rect` has just got going: true once for each press.
/// A finger's drag scrolls, and is never taken.
pub(crate) fn drag_started(ui: &Ui, rect: Rect) -> bool {
    let touch = crate::input_mode::is_touch(ui.ctx());
    let press = ui.input(|i| {
        let from = i.pointer.press_origin()?;
        let going = !touch && i.pointer.primary_down() && i.pointer.is_decidedly_dragging();
        going.then(|| Some((from, i.pointer.press_start_time()?)))?
    });
    let Some((_, press)) = press.filter(|(from, _)| pressed_on(ui, rect, *from)) else {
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
        for (n, events) in (0_u32..).zip(frames) {
            let input = egui::RawInput {
                events,
                time: Some(f64::from(n) / 10.0),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| told.push(drag_started(ui, inside)));
            out.textures_delta.clear();
        }
        assert_eq!(told.iter().filter(|t| **t).count(), 1, "{told:?}");
    }

    /// A mouse drag over the middle of a card in the panel with `over` above it. Says whether
    /// the card took it.
    fn dragged_under(over: impl Fn(&egui::Context), enabled: bool) -> bool {
        let ctx = egui::Context::default();
        let card = Rect::from_min_size(pos2(100.0, 100.0), vec2(200.0, 100.0));
        let press = Event::PointerButton {
            pos: card.center(),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        };
        let frames = [
            vec![Event::PointerMoved(card.center())],
            vec![],
            vec![press],
            vec![Event::PointerMoved(card.center() + vec2(40.0, 0.0))],
        ];
        let mut took = false;
        for (n, events) in (0_u32..).zip(frames) {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
                time: Some(f64::from(n) * 0.1),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.add_enabled_ui(enabled, |ui| took |= drag_started(ui, card));
                over(ui.ctx());
            });
            out.textures_delta.clear();
        }
        took
    }

    #[test]
    fn what_is_covered_or_disabled_is_not_dragged_out() {
        assert!(dragged_under(|_| {}, true), "bare, the card is dragged");
        let viewer = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("viewer"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(0.0, 0.0))
                .show(ctx, |ui| ui.allocate_space(vec2(800.0, 600.0)));
        };
        assert!(!dragged_under(viewer, true), "under the picture viewer");
        let dialog = |ctx: &egui::Context| {
            egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
                ui.label("Delete?");
            });
        };
        assert!(!dragged_under(dialog, true), "behind a dialog");
        let menu = |ctx: &egui::Context| {
            egui::Area::new(egui::Id::unique("menu"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos2(90.0, 90.0))
                .show(ctx, |ui| ui.allocate_space(vec2(260.0, 140.0)));
        };
        assert!(!dragged_under(menu, true), "under a menu");
        assert!(!dragged_under(|_| {}, false), "behind the lock or disabled");
    }
}
