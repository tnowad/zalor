//! Drawing a sticker as the official client does (`StickerAnimation`, compact-app-pc.js
//! @728500 .. @736500): the still picture (`stickerWebpUrl ?? stickerUrl`), or, when the sticker
//! has a sprite sheet of two or more frames, the sheet cut into frames that follow each other
//! every `duration` milliseconds, five rounds, then rest on the `fkey` frame.
//!
//! - In a conversation ([`Play::Auto`]) a sticker plays as soon as it is on screen
//!   (`autoPlay: true, interation: 5`) and again from the start when the pointer enters it
//!   after it came to rest (`_playWhenMouseOver`).
//! - In the sticker panel ([`Play::Hover`], `autoPlay: false`) it shows the still picture and
//!   plays only while the pointer is over it.
//! - With animations paused (the person's choice, else "reduce motion") every sticker behaves
//!   as in the panel. Nothing is redrawn for a sticker off screen or in a hidden window.
//!
//! The frame maths is [`zalor_model::sticker::Sprite`]. This module only keeps when each
//! animation started (in the egui context, so it survives the row being scrolled away briefly)
//! and notes the stickers whose detail a message still lacks, for [`after_frame`].

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel and frame counts are small"
)]

use crate::tokens::radius;
use std::time::Duration;

use egui::{Context, Id, Rect, Sense, Ui, Vec2, pos2, vec2};
use zalor_model::sticker::{LOOPS, Sprite};
use zalor_model::{Command, State, StickerInfo};

use crate::media;

/// The side of a sticker in a conversation (`thumbSize: 130`).
pub const MESSAGE_SIDE: f32 = 130.0;
/// The side of a sticker in the panel (`thumbSize: 65`).
pub const PANEL_SIDE: f32 = 65.0;

/// Stickers per row (`getStickerPerRow`, 4 in the popup).
pub const COLUMNS: usize = 4;
/// A row: the sticker plus 8 px above and below (`getItemHeight` 81).
pub const ROW: f32 = 81.0;

/// When a sticker's animation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Play {
    /// From the moment it is shown, and again on a pointer enter once at rest.
    Auto,
    /// Only while the pointer is over it.
    Hover,
}

/// The animation of one drawn sticker.
#[derive(Clone, Copy, Debug, Default)]
struct Run {
    /// When it started (`ctx.input time`), if running or finished.
    started: Option<f64>,
    /// The last pass it was drawn in, to start again after it was off screen.
    seen: u64,
    /// The pointer was over it the last time.
    over: bool,
}

/// A sticker not drawn for more than this many passes plays again when it comes back (PC
/// mounts the component again). Passes, not time: an idle window draws nothing for long.
const REMOUNT_PASSES: u64 = 2;
/// Animations start on a shared beat, so that many of them change in the same frames.
const BEAT: f64 = 0.04;

/// Wanted stickers: `(cate_id, id)` of messages whose detail is not known yet.
#[derive(Clone, Debug, Default)]
struct Wanted(Vec<(u64, u64)>);

/// Draws `sticker` inside `rect` (aspect kept). `key` tells apart the places the same sticker
/// is drawn at; `over` is whether the pointer is over it. Returns whether it is animating.
pub fn paint(
    ui: &Ui,
    state: &State,
    rect: Rect,
    sticker: &StickerInfo,
    key: Id,
    play: Play,
    over: bool,
) -> bool {
    want_kept(ui.ctx());
    let sprite = Sprite::of(sticker).filter(|_| ui.is_rect_visible(rect));
    let now = ui.input(|i| i.time);
    let beat = (now / BEAT).floor() * BEAT;
    let pass = ui.ctx().cumulative_pass_nr();
    let play = if crate::gif_anim::paused(ui.ctx()) {
        Play::Hover
    } else {
        play
    };
    let mut frame = None;
    let mut running = false;
    if let Some(sprite) = sprite {
        let id = key.with(("sticker-run", sticker.id));
        let mut run: Run = ui.ctx().data_mut(|d| d.get_temp(id).unwrap_or_default());
        let want = match play {
            Play::Auto => {
                let away = pass.saturating_sub(run.seen) > REMOUNT_PASSES;
                let finished = run
                    .started
                    .is_some_and(|s| !sprite.frame_at(elapsed_ms(now, s), LOOPS).1);
                if run.started.is_none() || away || (over && !run.over && finished) {
                    run.started = Some(beat);
                }
                true
            }
            Play::Hover => {
                if over && (!run.over || run.started.is_none()) {
                    run.started = Some(beat);
                }
                if !over {
                    run.started = None;
                }
                over
            }
        };
        run.over = over;
        run.seen = pass;
        if want
            && let Some(url) = sticker.sprite_url.as_deref()
            && let Some(sheet) = media::full_texture(ui.ctx(), state, url)
            && let Some(started) = run.started
        {
            let elapsed = elapsed_ms(now, started);
            let (index, playing) = sprite.frame_at(elapsed, LOOPS);
            if playing {
                running = true;
                if crate::gif_anim::window_shown(ui.ctx()) {
                    ui.ctx().request_repaint_after(Duration::from_millis(
                        sprite.next_change_ms(elapsed).max(1),
                    ));
                }
            }
            frame = Some((sheet, sprite.uv_x(index)));
        }
        ui.ctx().data_mut(|d| d.insert_temp(id, run));
    }
    match frame {
        Some((sheet, (u0, u1))) => {
            let [w, h] = sheet.size();
            let frame_aspect = (w as f32 / sprite.map_or(1, |s| s.frames) as f32) / h.max(1) as f32;
            let target = fit(rect, frame_aspect);
            egui::Image::new(&sheet)
                .uv(Rect::from_min_max(pos2(u0, 0.0), pos2(u1, 1.0)))
                .paint_at(ui, target);
        }
        None => {
            if let Some(texture) = sticker
                .url
                .as_deref()
                .and_then(|u| media::texture(ui, state, u))
            {
                let [w, h] = texture.size();
                let target = fit(rect, w as f32 / h.max(1) as f32);
                egui::Image::new(&texture).paint_at(ui, target);
            } else {
                paint_placeholder(ui, state, rect, sticker);
            }
        }
    }
    running
}

/// The sticker's place before its picture arrives: a faint rounded square, as the panel's
/// skeleton (`ZSkeleton`, 80 % of the cell).
pub fn paint_placeholder(ui: &Ui, state: &State, rect: Rect, sticker: &StickerInfo) {
    let p = crate::theme::palette(ui);
    let failed = sticker
        .url
        .as_deref()
        .is_some_and(|u| media::failed(ui.ctx(), state, u));
    let inner = Rect::from_center_size(rect.center(), rect.size() * 0.8);
    ui.painter().rect_filled(inner, radius::CARD, p.page_bg);
    if failed {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            crate::icons::WARNING_CIRCLE,
            egui::FontId::proportional(rect.width().min(rect.height()) * 0.3),
            p.text_secondary,
        );
    }
}

fn elapsed_ms(now: f64, started: f64) -> u64 {
    ((now - started).max(0.0) * 1000.0) as u64
}

/// The largest rect of `aspect` (width / height) centred in `rect`.
fn fit(rect: Rect, aspect: f32) -> Rect {
    if aspect <= 0.0 || !aspect.is_finite() {
        return rect;
    }
    let size: Vec2 = if rect.width() / rect.height() > aspect {
        Vec2::new(rect.height() * aspect, rect.height())
    } else {
        Vec2::new(rect.width(), rect.width() / aspect)
    };
    Rect::from_center_size(rect.center(), size)
}

/// Notes that a message shows sticker `id` of pack `cate_id` and needs its detail (the sprite
/// sheet), once it is not known.
pub fn want_detail(ctx: &Context, state: &State, cate_id: u64, id: u64) -> Option<StickerInfo> {
    if let Some(s) = state.composer().sticker(id) {
        return Some(s.clone());
    }
    let key = Id::unique("zalor-sticker-wanted");
    ctx.data_mut(|d| {
        let wanted = d.get_temp_mut_or_default::<Wanted>(key);
        if !wanted.0.contains(&(cate_id, id)) {
            wanted.0.push((cate_id, id));
        }
    });
    None
}

fn kept_id() -> Id {
    Id::unique("zalor-kept-wanted")
}

/// Notes that the frame shows something that depends on what is kept on this device (a sticker,
/// a GIF, a panel), so that it is read once.
pub(crate) fn want_kept(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(kept_id(), true));
}

/// Call after drawing a frame: the commands for the sticker details the frame wanted, and
/// (once per account) for what is kept on this device, when something of it was shown.
pub fn after_frame(ctx: &Context, state: &mut State) -> Vec<Command> {
    let kept = state.composer().my_stickers();
    crate::gif_anim::set_pause(ctx, kept.and_then(|k| k.pause_motion));
    crate::own_stickers::keep_only(ctx, kept.map_or(&[], |k| &k.own));
    let wanted_kept = ctx.data_mut(|d| d.remove_temp::<bool>(kept_id())) == Some(true);
    let load = wanted_kept.then(|| state.request_my_stickers()).flatten();
    let key = Id::unique("zalor-sticker-wanted");
    let wanted = ctx.data_mut(|d| std::mem::take(&mut d.get_temp_mut_or_default::<Wanted>(key).0));
    wanted
        .into_iter()
        .filter_map(|(cate, id)| state.request_sticker(cate, id))
        .chain(load)
        .collect()
}

/// The cell of sticker `i` in a section whose rows start `top` below `origin`.
pub(crate) fn cell_rect(origin: egui::Pos2, width: f32, i: usize, top: f32) -> Rect {
    // Narrower cells where four of them would not fit (a 320 point window).
    let cell = (width / COLUMNS as f32).min(ROW);
    let grid = cell * COLUMNS as f32;
    let left = origin.x + ((width - grid) / 2.0).max(0.0);
    let (row, col) = (i / COLUMNS, i % COLUMNS);
    Rect::from_min_size(
        pos2(left + col as f32 * cell, origin.y + top + row as f32 * ROW),
        vec2(cell, ROW),
    )
}

/// One sticker: the hover background, the picture (it plays on hover) and its click.
pub(crate) fn draw_cell(
    ui: &mut Ui,
    state: &State,
    cell: Rect,
    s: &StickerInfo,
    focused: bool,
    salt: &str,
) -> egui::Response {
    let id = ui.scope_id().with(("sticker-cell", salt, s.id));
    let r = ui
        .interact(cell, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    r.widget_info(|| {
        let name = if s.text.is_empty() {
            crate::i18n::t("preview.sticker")
        } else {
            &s.text
        };
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    let over = r.hovered() || r.has_focus() || focused;
    if over {
        ui.painter().rect_filled(
            cell.shrink(2.0),
            radius::CONTROL,
            crate::theme::palette(ui).row_hover,
        );
    }
    let picture = Rect::from_center_size(cell.center(), vec2(PANEL_SIDE, PANEL_SIDE));
    paint(ui, state, picture, s, id, Play::Hover, over);
    let primary = crate::theme::palette(ui).primary;
    crate::components::focus_ring(ui, &r, cell.shrink(2.0), radius::CONTROL, primary);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_frame_is_letterboxed_and_a_tall_one_pillarboxed() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(100.0));
        let wide = fit(r, 2.0);
        assert_eq!((wide.width(), wide.height()), (100.0, 50.0));
        assert_eq!(wide.center(), r.center());
        let tall = fit(r, 0.5);
        assert_eq!((tall.width(), tall.height()), (50.0, 100.0));
        assert_eq!(fit(r, 0.0), r);
    }

    #[test]
    fn elapsed_time_never_goes_negative() {
        assert_eq!(elapsed_ms(1.0, 2.0), 0);
        assert_eq!(elapsed_ms(2.5, 1.0), 1500);
    }
}
