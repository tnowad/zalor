//! Swipe to reply: a finger drags a message towards the middle of the log. It follows the finger,
//! a reply arrow fills in behind it, and letting go past [`ARM`] replies.
//!
//! The raw touch events are read, not the bubble's drag: a bubble that sensed drags would take
//! them from the scroll area.

use crate::tokens::size;
use egui::{Align2, Event, FontId, Pos2, Rect, TouchId, TouchPhase, Ui, vec2};
use zalor_model::{Message, MessageBody};

use crate::swipe::{self, Direction, Swipe};
use crate::{icons, input_mode, msg_select, theme};

/// Travel at which letting go replies, however slowly the finger went ([`crate::swipe`]).
const ARM: f32 = 64.0;
/// The furthest a message follows the finger.
const MAX_PULL: f32 = 80.0;
/// Kept free at the screen's sides for the system's Back gesture.
const EDGE_GUARD: f32 = 32.0;

/// The finger on a message.
struct Drag {
    finger: TouchId,
    uid: u64,
    outgoing: bool,
    swipe: Swipe,
    start: Pos2,
    started: f64,
    /// The log's scroll offset when the finger landed, held while the message is dragged.
    offset: f32,
    /// The drag turned out to be something else: nothing moves until the fingers lift.
    dead: bool,
}

impl Drag {
    /// How far the message is pulled towards the middle.
    fn pull(&self) -> f32 {
        let x = self.swipe.offset().x;
        let towards = if self.outgoing { -x } else { x };
        if self.dead {
            0.0
        } else {
            towards.clamp(0.0, MAX_PULL)
        }
    }

    fn sideways(&self) -> bool {
        !self.dead && self.swipe.offset().x != 0.0
    }
}

/// What a frame's touches did.
#[derive(Default)]
pub(super) struct Outcome {
    /// Reply to the message with this row id.
    pub(super) reply: Option<u64>,
    /// Keep the log at this offset and do not let the drag scroll it.
    pub(super) hold: Option<f32>,
}

#[derive(Default)]
pub(super) struct SwipeReply {
    fingers: Vec<TouchId>,
    drag: Option<Drag>,
}

impl SwipeReply {
    /// Drops any drag, when the log shows something else.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Follows the finger through this frame's events. `scroll` is the log's scroll area.
    pub(super) fn update(&mut self, ui: &Ui, scroll: Option<egui::Id>) -> Outcome {
        let ctx = ui.ctx();
        let mut out = Outcome::default();
        let (events, now) = ui.input(|i| (i.events.clone(), i.time));
        let patience = ctx.options(|o| o.input_options.max_click_duration);
        // A drag something else took (a slider, another scroll area) is not a swipe.
        let taken = ctx
            .dragged_id()
            .is_some_and(|id| scroll.is_none_or(|s| id != s.with("area")));
        let blocked = swipe::cancelled(ctx)
            || msg_select::multi_active(ctx)
            || msg_select::text_mode(ctx).is_some()
            || egui::Popup::is_any_open(ctx);
        if let Some(d) = &mut self.drag {
            d.dead |= blocked || taken;
        }
        for event in events {
            let Event::Touch { id, phase, pos, .. } = event else {
                continue;
            };
            match phase {
                TouchPhase::Start => {
                    self.fingers.push(id);
                    // A second finger is a pinch, not a swipe.
                    if let Some(d) = &mut self.drag {
                        d.dead |= d.finger != id;
                    }
                }
                TouchPhase::Move => {
                    if let Some(d) = self.drag.as_mut().filter(|d| d.finger == id) {
                        let locked = d.swipe.offset() != vec2(0.0, 0.0);
                        // Held still for a long press: that opens the menu instead.
                        d.dead |= !locked && now - d.started > patience;
                        d.swipe.update(pos);
                        let way = pos - d.start;
                        // Clearly sideways when it first moves, or it is a scroll.
                        d.dead |=
                            !locked && d.swipe.offset().x != 0.0 && way.x.abs() < 1.5 * way.y.abs();
                    }
                }
                TouchPhase::End | TouchPhase::Cancel => {
                    self.fingers.retain(|f| *f != id);
                    if let Some(mut d) = self.drag.take_if(|d| d.finger == id) {
                        if d.sideways() {
                            out.hold = Some(d.offset);
                        }
                        d.swipe.update(pos);
                        let way = if d.outgoing {
                            Direction::Left
                        } else {
                            Direction::Right
                        };
                        if phase == TouchPhase::End && !d.dead && d.swipe.release(now) == Some(way)
                        {
                            out.reply = Some(d.uid);
                        }
                    }
                }
            }
        }
        if !ui.input(egui::InputState::any_touches) {
            self.fingers.clear();
            self.drag = None;
        }
        if let Some(d) = self.drag.as_ref().filter(|d| d.sideways()) {
            out.hold = Some(d.offset);
        }
        out
    }

    /// Starts a drag when a finger lands on the row `rect` of `m` this frame.
    pub(super) fn begin(&mut self, ui: &Ui, rect: Rect, m: &Message, offset: f32) {
        let ctx = ui.ctx();
        if self.drag.is_some()
            || self.fingers.len() > 1
            || !input_mode::touching(ctx)
            || m.server_id.is_none()
            || m.body.is_notice()
            || matches!(m.body, MessageBody::Recalled)
            || msg_select::multi_active(ctx)
            || msg_select::text_mode(ctx).is_some()
        {
            return;
        }
        let landed = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                Event::Touch {
                    id,
                    phase: TouchPhase::Start,
                    pos,
                    ..
                } => Some((*id, *pos)),
                _ => None,
            })
        });
        let Some((finger, pos)) = landed else {
            return;
        };
        let screen = ctx.content_rect();
        if !rect.contains(pos)
            || !ui.clip_rect().contains(pos)
            || pos.x < screen.min.x + EDGE_GUARD
            || pos.x > screen.max.x - EDGE_GUARD
            || ctx.layer_id_at(pos) != Some(ui.layer_id())
        {
            return;
        }
        let now = ui.input(|i| i.time);
        self.drag = Some(Drag {
            finger,
            uid: m.uid,
            outgoing: m.outgoing,
            swipe: Swipe::new(pos, now),
            start: pos,
            started: now,
            offset,
            dead: false,
        });
    }

    /// How far row `uid` is drawn from its place, after painting the reply arrow it uncovers.
    pub(super) fn shift(&self, ui: &Ui, uid: u64, rect: Rect) -> f32 {
        let Some(d) = self.drag.as_ref().filter(|d| d.uid == uid) else {
            return 0.0;
        };
        let pull = d.pull();
        if pull <= 0.0 {
            return 0.0;
        }
        let side = if d.outgoing { -1.0 } else { 1.0 };
        let edge = if d.outgoing { rect.max.x } else { rect.min.x };
        let centre = Pos2::new(edge + side * (pull / 2.0 + 4.0), rect.center().y);
        let p = theme::palette(ui);
        let strength = (pull / ARM).min(1.0);
        let (fill, glyph) = if pull >= ARM {
            (p.primary_fill, p.on_primary)
        } else {
            (p.reaction_bg, p.text_secondary)
        };
        let painter = ui.painter();
        painter.circle_filled(centre, 15.0, p.bubble_halo.gamma_multiply(strength));
        painter.circle_filled(centre, 14.0, fill.gamma_multiply(strength));
        painter.text(
            centre,
            Align2::CENTER_CENTER,
            icons::ARROW_BEND_UP_LEFT,
            FontId::proportional(size::ICON),
            glyph.gamma_multiply(strength),
        );
        side * pull
    }
}
