//! What keeps a finger's gesture from pressing something by accident, and what a touch screen
//! needs from egui's own style. [`crate::input_mode::install`] adds it.

use egui::{Context, Event, Pos2, RawInput, TouchId, TouchPhase, vec2};

use crate::input_mode::InputMode;
use crate::tokens::size::TOUCH_TARGET;

/// How long a finger rests before it is a long press.
pub(crate) const LONG_PRESS: f64 = 0.5;

/// Far enough past egui's `max_click_dist` that the press is no click any more.
const SPOIL: f32 = 100.0;

/// Takes the click away from a press once a second finger joins it: two fingers zoom or
/// scroll, and never send, open or delete anything.
#[derive(Default)]
struct OneFinger {
    /// The fingers down, the first one (the pointer) first, with where each is.
    down: Vec<(TouchId, Pos2)>,
}

impl egui::Plugin for OneFinger {
    fn debug_name(&self) -> &'static str {
        "zalor-one-finger"
    }

    fn input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        let mut at = 0;
        while at < input.events.len() {
            if let Event::Touch { id, phase, pos, .. } = input.events[at] {
                match phase {
                    TouchPhase::Start => {
                        self.down.retain(|(f, _)| *f != id);
                        self.down.push((id, pos));
                        if let [(_, first), _] = self.down[..] {
                            // The pointer goes away and back, so nothing that follows it
                            // moves, but egui remembers that it strayed.
                            let spoil = [first + vec2(SPOIL, 0.0), first];
                            let spoil = spoil.map(Event::PointerMoved);
                            input.events.splice(at + 1..at + 1, spoil);
                            at += 2;
                        }
                    }
                    TouchPhase::Move => {
                        if let Some(f) = self.down.iter_mut().find(|(f, _)| *f == id) {
                            f.1 = pos;
                        }
                    }
                    TouchPhase::End | TouchPhase::Cancel => self.down.retain(|(f, _)| *f != id),
                }
            }
            at += 1;
        }
    }
}

/// Adds the guard to `ctx`.
pub(crate) fn install(ctx: &Context) {
    ctx.add_plugin(OneFinger::default());
}

/// Sets how long a press lasts before it is no click, and a resting finger opens the menu.
pub(crate) fn long_press(ctx: &Context, touch: bool) {
    let seconds = if touch {
        LONG_PRESS
    } else {
        egui::InputOptions::default().max_click_duration
    };
    ctx.options_mut(|o| o.input_options.max_click_duration = seconds);
}

/// egui's own widgets and timings for the mode: a long press as short as a phone's, and a
/// panel's splitter as wide as a finger.
pub(crate) fn style(ctx: &Context, mode: InputMode) {
    let touch = mode == InputMode::Touch;
    let mouse = egui::Style::default().interaction.resize_grab_radius_side;
    long_press(ctx, touch);
    ctx.all_styles_mut(|s| {
        s.interaction.resize_grab_radius_side = if touch { TOUCH_TARGET / 2.0 } else { mouse };
    });
}
