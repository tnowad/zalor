//! Playing the animation of a reaction being added (docs/re/reactions-and-pins.md §1.5): Zalo
//! PC's burst above the react button with a mouse, the Android app's under a finger (an
//! explosion from the bubble, or for a tap on the react button a counting bubble and a floating
//! icon). The timing and positions are [`zalor_model::reaction_burst`]'s.
//!
//! Only what happens in front of the reader is animated: a reaction to a message on screen, the
//! moment it arrives. Nothing is queued, so scrolling, history, opening a chat and coming back to
//! a hidden window never replay one, and nothing plays under "reduce motion". A window that is
//! visible but not focused animates.

use std::sync::Arc;

use egui::{Context, Id, LayerId, Order, Painter, Pos2, Rect, Ui, vec2};
use zalor_model::reaction_burst::{Sprite, touch};
use zalor_model::{BurstSource, ConvId, ReactionBurst, State};

use crate::tokens::{overlay, text};
use crate::{input_mode, look};

/// PC plays at most two bursts on one message; a third replaces the older.
const PC_PER_MESSAGE: usize = 2;
/// A burst first drawn longer than this after it arrived is past (milliseconds).
const MAX_AGE_MS: i64 = 1_000;
/// Floating icons of one counting bubble kept at once.
const MAX_RISES: usize = 24;
/// The chip's way out while the counting bubble is up, and back in.
const CHIP_SECS: f64 = 0.2;
/// PC's burst square stands this far above the react button's bottom edge.
const PC_LIFT: f32 = 25.0;

fn wanted_id() -> Id {
    Id::unique("zalor-burst-wanted")
}

fn anchors_id() -> Id {
    Id::unique("zalor-burst-anchors")
}

fn quick_id() -> Id {
    Id::unique("zalor-burst-quick")
}

fn chips_id() -> Id {
    Id::unique("zalor-burst-chips")
}

/// The react button of row `uid` was tapped (not the palette): under a finger its reaction is
/// counted above the button.
pub(crate) fn note_quick(ctx: &Context, uid: u64) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(quick_id(), (uid, frame)));
}

/// Where a row that may animate was painted: `bubble` and its react button.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Anchor {
    pub uid: u64,
    pub bubble: Rect,
    pub button: Rect,
}

/// Told by the log for each row painted; `uids` are the row's messages (several in an album).
pub(crate) fn note_row(ui: &Ui, uids: impl Iterator<Item = u64>, bubble: Rect, button: Rect) {
    let Some(wanted) = ui.data(|d| d.get_temp::<Arc<Vec<u64>>>(wanted_id())) else {
        return;
    };
    // Off screen is not observed.
    if wanted.is_empty() || !ui.clip_rect().intersects(bubble) {
        return;
    }
    for uid in uids.filter(|uid| wanted.contains(uid)) {
        ui.data_mut(|d| {
            d.get_temp_mut_or_default::<Vec<Anchor>>(anchors_id())
                .push(Anchor {
                    uid,
                    bubble,
                    button,
                });
        });
    }
}

/// The size, against its own, of row `uid`'s reaction chip: the Android app takes it away while
/// the counting bubble is up.
pub(crate) fn chip_scale(ctx: &Context, uid: u64) -> f32 {
    ctx.data(|d| d.get_temp::<(u64, f32)>(chips_id()))
        .filter(|(of, _)| *of == uid)
        .map_or(1.0, |(_, scale)| scale)
}

/// A reaction waiting to see whether its message is on screen this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    uid: u64,
    icon: String,
    /// Under a finger, from the react button.
    quick: bool,
}

/// One burst or explosion under way.
#[derive(Clone, Debug)]
struct Playing {
    uid: u64,
    icon: String,
    start: f64,
    seed: u64,
    /// PC's follows its message; Android's stays where it started.
    at: Pos2,
    finger: bool,
}

/// Android's counting bubble: one at a time.
#[derive(Clone, Debug)]
struct Counter {
    uid: u64,
    first: f64,
    last: f64,
    count: u32,
    /// The react button's centre when tapped.
    at: Pos2,
    /// The floating icons: picture, start, seed.
    rises: Vec<(String, f64, u64)>,
}

/// The log's animations.
#[derive(Default)]
pub(crate) struct Bursts {
    /// The model's bursts already looked at; `None` before the first frame.
    seen: Option<u64>,
    /// The last frame the log was drawn.
    frame: u64,
    conv: Option<ConvId>,
    pending: Vec<Pending>,
    playing: Vec<Playing>,
    counter: Option<Counter>,
    serial: u64,
}

impl Bursts {
    /// Before the rows are painted: takes the reactions added since the last frame.
    pub(crate) fn begin(&mut self, ui: &Ui, state: &State, conv: &ConvId) {
        let ctx = ui.ctx();
        let frame = ctx.cumulative_frame_nr();
        let total = state.reaction_burst_count();
        // Back after being away (another page, a minimized window): what happened then is past.
        let away = frame > self.frame + 1 || !crate::gif_anim::window_shown(ctx);
        let from = self.seen.filter(|&seen| !away && seen <= total);
        self.frame = frame;
        self.seen = Some(total);
        if self.conv.as_ref() != Some(conv) {
            self.conv = Some(conv.clone());
            self.playing.clear();
            self.counter = None;
        }
        let quick = ctx
            .data(|d| d.get_temp::<(u64, u64)>(quick_id()))
            .filter(|&(_, at)| frame <= at + 2)
            .map(|(uid, _)| uid);
        let new = from.map(|seen| state.reaction_bursts_since(seen));
        self.pending = match new {
            Some(new) if !look::reduced_motion(ctx) => {
                let finger = input_mode::is_touch(ctx);
                // No frame runs while the window is hidden or the app is in the background.
                let now = crate::time_fmt::now().millis();
                let new = new.filter(|b| b.at.is_none_or(|at| now - at.millis() <= MAX_AGE_MS));
                take(new, conv, finger, quick)
            }
            _ => Vec::new(),
        };
        if self.pending.iter().any(|p| p.quick) {
            ctx.data_mut(|d| d.remove::<(u64, u64)>(quick_id()));
        }
        if look::reduced_motion(ctx) {
            self.playing.clear();
            self.counter = None;
        }
        let wanted: Vec<u64> = self
            .pending
            .iter()
            .map(|p| p.uid)
            .chain(self.playing.iter().filter(|p| !p.finger).map(|p| p.uid))
            .collect();
        let chip = self.chip(ui.input(|i| i.time));
        ctx.data_mut(|d| {
            d.insert_temp(wanted_id(), Arc::new(wanted));
            d.remove::<Vec<Anchor>>(anchors_id());
            match chip {
                Some(chip) => {
                    d.insert_temp(chips_id(), chip);
                }
                None => {
                    d.remove::<(u64, f32)>(chips_id());
                }
            }
        });
    }

    /// The counting message's chip: shrinking as the bubble comes, growing back after it.
    fn chip(&self, now: f64) -> Option<(u64, f32)> {
        let c = self.counter.as_ref()?;
        let gone = c.last + touch::HOLD_SECS + CHIP_SECS;
        #[expect(clippy::cast_possible_truncation, reason = "0..=1")]
        let fraction = |t: f64| (t / CHIP_SECS).clamp(0.0, 1.0) as f32;
        let scale = if now < gone {
            let t = fraction(now - c.first);
            (1.0 - t * t * (1.1 * t - 0.1)).clamp(0.0, 1.0)
        } else {
            let t = fraction(now - gone) - 1.0;
            (t * t * (1.1 * t + 0.1) + 1.0).max(0.0)
        };
        Some((c.uid, scale))
    }

    /// Starts what is pending and was seen, at `now`.
    fn start(
        &mut self,
        anchors: &[Anchor],
        my_count: impl Fn(u64) -> u32,
        now: f64,
        finger: bool,
        size: f32,
    ) {
        for p in std::mem::take(&mut self.pending) {
            let Some(anchor) = anchors.iter().find(|a| a.uid == p.uid) else {
                continue;
            };
            self.serial += 1;
            let seed = p.uid.wrapping_mul(1_000_003).wrapping_add(self.serial);
            if p.quick {
                self.count(p, anchor.button.center(), my_count(anchor.uid), now, seed);
                continue;
            }
            let (at, cap, same) = if finger {
                (anchor.bubble.center(), touch::MAX_EXPLOSIONS, None)
            } else {
                (pc_origin(anchor.button, size), PC_PER_MESSAGE, Some(p.uid))
            };
            let counted = |x: &Playing| x.finger == finger && same.is_none_or(|u| x.uid == u);
            if self.playing.iter().filter(|x| counted(x)).count() >= cap
                && let Some(oldest) = self.playing.iter().position(counted)
            {
                self.playing.remove(oldest);
            }
            self.playing.push(Playing {
                uid: p.uid,
                icon: p.icon,
                start: now,
                seed,
                at,
                finger,
            });
        }
    }

    /// A tap on the react button: raises the bubble, or counts on in it.
    fn count(&mut self, p: Pending, at: Pos2, count: u32, now: f64, seed: u64) {
        let up = self
            .counter
            .take()
            .filter(|c| c.uid == p.uid && now - c.last < touch::HOLD_SECS);
        let mut counter = up.unwrap_or(Counter {
            uid: p.uid,
            first: now,
            last: now,
            count,
            at,
            rises: Vec::new(),
        });
        counter.last = now;
        counter.count = count;
        // The icon leaves with the flash, which on the first tap waits for the bubble to rise.
        let leaves = now.max(counter.first + 0.1);
        if counter.rises.len() >= MAX_RISES {
            counter.rises.remove(0);
        }
        counter.rises.push((p.icon, leaves, seed));
        self.counter = Some(counter);
    }

    /// After the rows: starts and draws the animations, asking for another frame while any runs.
    pub(crate) fn paint(&mut self, ui: &Ui, state: &State, conv: &ConvId) {
        let ctx = ui.ctx();
        let now = ui.input(|i| i.time);
        let anchors = ctx
            .data_mut(|d| d.remove_temp::<Vec<Anchor>>(anchors_id()))
            .unwrap_or_default();
        let me = state.account().map(|a| &a.user_id);
        let window = state.messages(conv);
        let my_count = |uid| {
            me.zip(window.and_then(|w| w.by_uid(uid)))
                .map_or(0, |(me, m)| {
                    m.reactions.of_user(me).iter().map(|(_, n)| n).sum()
                })
        };
        let art = crate::zalo_icons::burst(ctx);
        self.start(&anchors, my_count, now, input_mode::is_touch(ctx), art.size);
        if self.playing.is_empty() && self.counter.is_none() {
            return;
        }

        let screen = ctx.content_rect();
        // Android draws over everything; PC inside the message list.
        let over = ctx.layer_painter(LayerId::new(
            Order::Foreground,
            Id::unique("zalor-reaction-burst"),
        ));
        self.playing.retain_mut(|p| {
            let elapsed = now - p.start;
            if p.finger {
                for s in touch::explosion(p.seed, elapsed, screen.width()) {
                    sprite(&over, &p.icon, p.at, s);
                }
                elapsed < touch::EXPLOSION_SECS
            } else {
                // A message scrolled off keeps its burst running unseen.
                if let Some(anchor) = anchors.iter().find(|a| a.uid == p.uid) {
                    p.at = pc_origin(anchor.button, art.size);
                    for s in art.sprites(elapsed) {
                        sprite(ui.painter(), &p.icon, p.at, s);
                    }
                }
                elapsed < art.seconds()
            }
        });
        if let Some(c) = &mut self.counter {
            let foot = c.at - vec2(0.0, touch::COUNTER_LIFT);
            c.rises.retain(|(icon, start, seed)| {
                let elapsed = now - start;
                if elapsed < 0.0 {
                    return true;
                }
                let from_bottom = screen.max.y - foot.y;
                let at = touch::rise(*seed, elapsed, from_bottom, screen.width(), screen.height());
                if let Some(s) = at {
                    sprite(&over, icon, foot, s);
                }
                at.is_some()
            });
            paint_counter(&over, c, now);
            let done = now - c.last > touch::HOLD_SECS + 2.0 * CHIP_SECS + 0.05;
            if done && c.rises.is_empty() {
                self.counter = None;
            }
        }
        if !self.playing.is_empty() || self.counter.is_some() {
            ctx.request_repaint();
        }
    }

    #[cfg(test)]
    pub(crate) fn running(&self) -> (usize, Option<u32>) {
        (self.playing.len(), self.counter.as_ref().map(|c| c.count))
    }
}

/// The new bursts of `conv` to animate. With a mouse (PC): one per message, the latest icon.
/// Under a finger (Android): every one, except the account's own from another device; the one
/// made with the react button `quick` is counted instead of exploding.
fn take<'a>(
    new: impl Iterator<Item = &'a ReactionBurst>,
    conv: &ConvId,
    finger: bool,
    mut quick: Option<u64>,
) -> Vec<Pending> {
    let mut out: Vec<Pending> = Vec::new();
    for b in new.filter(|b| &b.conv == conv) {
        if finger && b.source == BurstSource::OwnElsewhere {
            continue;
        }
        let tapped = finger && b.source == BurstSource::Local && quick == Some(b.uid);
        if tapped {
            quick = None;
        }
        if !finger {
            out.retain(|p| p.uid != b.uid);
        }
        out.push(Pending {
            uid: b.uid,
            icon: b.icon.clone(),
            quick: tapped,
        });
    }
    out
}

/// The top left corner of PC's burst square of `size` points: centred on the react button, its
/// bottom [`PC_LIFT`] above the button's.
fn pc_origin(button: Rect, size: f32) -> Pos2 {
    Pos2::new(
        button.center().x - size / 2.0,
        button.max.y - PC_LIFT - size,
    )
}

/// One copy of `icon` at `s`, offset from `origin`.
fn sprite(painter: &Painter, icon: &str, origin: Pos2, s: Sprite) {
    let center = origin + vec2(s.center[0], s.center[1]);
    crate::emoji_art::reaction_picture(painter, icon, center, s.side, s.opacity);
}

/// The bubble with the count, and the ring of dots that flashes behind it.
fn paint_counter(painter: &Painter, c: &Counter, now: f64) {
    let Some(pose) = touch::counter(now - c.first, now - c.last) else {
        return;
    };
    let center = c.at - vec2(0.0, pose.lift);
    if pose.flash_opacity > 0.0 {
        let reach = touch::FLASH_SIDE * pose.flash_scale / 2.0;
        // A different turn for each tap.
        #[expect(clippy::cast_possible_truncation, reason = "an angle")]
        let turn = (c.last * 7.0).rem_euclid(std::f64::consts::TAU) as f32;
        for i in 0u8..12 {
            let angle = turn + f32::from(i) * std::f32::consts::TAU / 12.0;
            let (far, dot, color) = if i % 2 == 0 {
                (0.85, 0.045, overlay::FLASH_OUTER)
            } else {
                (0.62, 0.035, overlay::FLASH_INNER)
            };
            painter.circle_filled(
                center + vec2(angle.cos(), angle.sin()) * reach * far,
                reach * dot * 2.0,
                color.gamma_multiply(pose.flash_opacity),
            );
        }
    }
    let radius = touch::COUNTER_SIDE * pose.scale / 2.0;
    painter.circle_filled(
        center,
        radius,
        overlay::COUNTER.gamma_multiply(pose.opacity),
    );
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        crate::reactions::count_text(c.count),
        crate::theme::semibold(text::BODY),
        overlay::FG.gamma_multiply(pose.opacity),
    );
}

#[cfg(test)]
mod tests;
