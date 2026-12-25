//! A finger drawn sideways to the left across a list row opens the row's menu, the one a long
//! press or the right button opens.

use egui::response::Flags;
use egui::{Event, Id, Response, TouchId, TouchPhase, Ui};

use crate::swipe::{DISTANCE, Swipe};

#[derive(Clone, Copy)]
struct Drag {
    row: Id,
    finger: TouchId,
    swipe: Swipe,
    start: egui::Pos2,
    dead: bool,
}

/// Call for a row that has a context menu, each frame it is drawn and before its
/// `context_menu`: a swipe counts as the long press that opens it.
pub(crate) fn opens_menu(ui: &Ui, response: &mut Response) {
    let key = Id::NULL.with("zalor-row-swipe");
    let mut drag: Option<Drag> = ui.data(|d| d.get_temp(key));
    let mine = drag.is_some_and(|d| d.row == response.id);
    let (events, now) = ui.input(|i| {
        let touch = |e: &&Event| matches!(e, Event::Touch { .. });
        let events: Vec<Event> = i.events.iter().filter(touch).cloned().collect();
        (events, i.time)
    });
    if events.is_empty() {
        return;
    }
    let mut changed = false;
    for event in events {
        let Event::Touch { id, phase, pos, .. } = event else {
            continue;
        };
        match phase {
            TouchPhase::Start => {
                // A second finger is a pinch, not a swipe.
                if let Some(d) = drag.as_mut().filter(|d| d.row == response.id)
                    && d.finger != id
                {
                    d.dead = true;
                    changed = true;
                } else if response.rect.contains(pos)
                    && ui.clip_rect().contains(pos)
                    && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
                    && ui.input(|i| i.multi_touch().is_none())
                {
                    drag = Some(Drag {
                        row: response.id,
                        finger: id,
                        swipe: Swipe::new(pos, now),
                        start: pos,
                        dead: false,
                    });
                    changed = true;
                }
            }
            TouchPhase::Move => {
                if let Some(d) = drag
                    .as_mut()
                    .filter(|d| d.row == response.id && d.finger == id)
                {
                    let locked = d.swipe.offset() != egui::Vec2::ZERO;
                    d.swipe.update(pos);
                    let way = pos - d.start;
                    // Clearly sideways when it first moves, or it is a scroll.
                    d.dead |=
                        !locked && d.swipe.offset().x != 0.0 && way.x.abs() < 1.5 * way.y.abs();
                    // While the finger is down, so the menu has a place to open at.
                    if !d.dead && d.swipe.offset().x <= -DISTANCE {
                        response.flags.set(Flags::LONG_TOUCHED, true);
                        d.dead = true;
                    }
                    changed = true;
                }
            }
            TouchPhase::End | TouchPhase::Cancel => {
                if drag.take_if(|d| mine && d.finger == id).is_some() {
                    changed = true;
                }
            }
        }
    }
    if changed {
        ui.data_mut(|d| {
            if let Some(drag) = drag {
                d.insert_temp(key, drag);
            } else {
                d.remove::<Drag>(key);
            }
        });
    }
}
