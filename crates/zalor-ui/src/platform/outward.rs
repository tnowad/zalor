//! What leaves zalor at the user's own hand: a drag to another app with a mouse, and Android's
//! Translate and Define on selected text. Nothing is offered in a chat that may not be shared
//! from; callers check that.

use egui::{Rect, Ui};

/// What is dragged out.
#[derive(Debug, PartialEq, Eq)]
pub enum Dragged {
    File(std::path::PathBuf),
    /// Several files at once.
    Files(Vec<std::path::PathBuf>),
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
    !crate::input_mode::is_touch(ui.ctx()) && pulled(ui, rect)
}

/// [`drag_started`] on a handle that is there for dragging: a finger takes it too.
pub(crate) fn pulled(ui: &Ui, rect: Rect) -> bool {
    let press = ui.input(|i| {
        let from = i.pointer.press_origin()?;
        let going = i.pointer.primary_down() && i.pointer.is_decidedly_dragging();
        going.then(|| Some((from, i.pointer.press_start_time()?)))?
    });
    let Some((_, press)) = press.filter(|(from, _)| pressed_on(ui, rect, *from)) else {
        return false;
    };
    once(ui, press)
}

/// How long a finger rests on a picture before moving it takes it out of the app.
const RESTED: f64 = 0.6;

/// Whether a finger that rested in `rect` for a moment has just started to move: true once for
/// each press. One that moves at once pans, turns the page or closes, as ever.
pub(crate) fn held_drag(ui: &Ui, rect: Rect) -> bool {
    if !crate::input_mode::is_touch(ui.ctx()) {
        return false;
    }
    let Some((from, press, at, now, one)) = ui.input(|i| {
        let down = i.pointer.primary_down();
        let from = i.pointer.press_origin().filter(|_| down)?;
        let press = i.pointer.press_start_time()?;
        let at = i.pointer.latest_pos()?;
        Some((from, press, at, i.time, i.multi_touch().is_none()))
    }) else {
        return false;
    };
    // When this press first moved.
    let id = egui::Id::unique("zalor-held-drag");
    let moved: Option<(f64, f64)> = ui.data(|d| d.get_temp(id));
    if moved.is_some_and(|(of, _)| of.to_bits() == press.to_bits()) {
        return false;
    }
    if at.distance(from) <= 6.0 {
        return false;
    }
    ui.data_mut(|d| d.insert_temp(id, (press, now)));
    one && now - press >= RESTED && pressed_on(ui, rect, from) && once(ui, press)
}

/// True the first time it is asked about the press that began at `press`.
fn once(ui: &Ui, press: f64) -> bool {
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

    /// A finger on a picture: down, `rest` seconds still, then moved.
    fn finger_takes(rest: f64) -> bool {
        let ctx = egui::Context::default();
        crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
        let picture = Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 300.0));
        let at = pos2(150.0, 150.0);
        let press = Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        };
        let frames = [
            (0.0, vec![Event::PointerMoved(at)]),
            (0.1, vec![press]),
            (0.1 + rest, vec![]),
            (0.15 + rest, vec![Event::PointerMoved(at + vec2(30.0, 0.0))]),
            (0.2 + rest, vec![Event::PointerMoved(at + vec2(60.0, 0.0))]),
        ];
        let mut taken = 0;
        for (time, events) in frames {
            let input = egui::RawInput {
                events,
                screen_rect: Some(picture),
                time: Some(time),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                taken += u8::from(held_drag(ui, picture));
            });
            out.textures_delta.clear();
        }
        taken == 1
    }

    #[test]
    fn a_finger_takes_a_picture_only_after_resting_on_it() {
        assert!(finger_takes(0.8));
        assert!(!finger_takes(0.1), "a swipe stays a swipe");
    }
}
