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
//! The picture asked for suits the screen: PC always asks for 130 px, which is soft or blocky
//! when a point is two or more pixels, so [`sized_url`] asks Zalo's sticker service for a larger
//! one where that is drawn, and 130 stays the fallback. Only what is fetched to be drawn
//! changes; the sticker's own addresses (and what is sent) do not.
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

use egui::{Context, Id, Rect, Sense, TextureHandle, Ui, Vec2, pos2, vec2};
use zalor_model::sticker::{LOOPS, Sprite};
use zalor_model::{Command, State, StickerInfo};

use crate::media;
use crate::platform::budget;

/// The side of a sticker in a conversation (`thumbSize: 130`).
pub const MESSAGE_SIDE: f32 = 130.0;
/// The side of a sticker in the panel (`thumbSize: 65`).
pub const PANEL_SIDE: f32 = 65.0;

/// The sides Zalo's sticker service really has; another `size` answers the 240 one.
const SIDES: [u32; 3] = [130, 240, 360];
/// A picture is stretched this far before the next side is fetched.
const STRETCH: f32 = 1.15;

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
    let drawn = rect.width().min(rect.height()) * ui.ctx().pixels_per_point();
    let side = source_side(drawn, budget::low_memory());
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
            && let Some(sheet) = sheet_texture(ui.ctx(), state, url, sprite.frames, side)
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
                .and_then(|u| still_texture(ui, state, u, side))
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

/// The side to fetch for a sticker drawn `drawn` pixels wide. A device short of memory goes
/// no further than 240.
fn source_side(drawn: f32, low_memory: bool) -> u32 {
    let most = if low_memory { 240 } else { 360 };
    SIDES
        .into_iter()
        .find(|&s| drawn <= s as f32 * STRETCH)
        .unwrap_or(most)
        .min(most)
}

/// The frame side to fetch for a sheet of `frames`: `want`, or less where the strip would be
/// wider than the GPU takes or heavier than `max_bytes`.
fn sheet_side(want: u32, frames: u32, max_width: usize, max_bytes: usize) -> u32 {
    let fits = |side: u32| {
        let (side, frames) = (side as usize, frames as usize);
        let width = side.saturating_mul(frames);
        width <= max_width && width.saturating_mul(side * 4) <= max_bytes
    };
    SIDES
        .into_iter()
        .rev()
        .find(|&s| s <= want && fits(s))
        .unwrap_or(SIDES[0])
}

/// The address of the `side` px picture of the sticker picture at `url`, when `url` is a
/// 130 px one of Zalo's sticker service and `side` is larger. The size is part of the address,
/// so neither cache answers it with the 130 px file.
fn sized_url(url: &str, side: u32) -> Option<String> {
    if side <= SIDES[0] || !zalor_model::links::is_zalo_media(url) {
        return None;
    }
    let (base, query) = url.split_once('?')?;
    let service = ["/api/emoticon/sticker/webpc", "/api/emoticon/sprite"];
    if !service.iter().any(|path| base.ends_with(path))
        || !query.split('&').any(|p| p == "size=130")
    {
        return None;
    }
    let query: Vec<String> = query
        .split('&')
        .map(|p| {
            if p == "size=130" {
                format!("size={side}")
            } else {
                p.to_owned()
            }
        })
        .collect();
    Some(format!("{base}?{}", query.join("&")))
}

/// The larger picture at `larger` if it can be had, else the one at `url`: while the larger
/// one is on its way nothing is returned, and once it failed or `usable` turns it down, `url`
/// is asked for.
fn sharp_or(
    ctx: &Context,
    state: &State,
    url: &str,
    larger: Option<String>,
    load: impl Fn(&str) -> Option<TextureHandle>,
    usable: impl Fn(&TextureHandle) -> bool,
) -> Option<TextureHandle> {
    if let Some(larger) = larger {
        let texture = load(&larger);
        // Looked at after the load, which is what finds a picture that does not decode.
        if texture.is_none() && !media::failed(ctx, state, &larger) {
            return None;
        }
        if let Some(texture) = texture.filter(|t| usable(t)) {
            return Some(texture);
        }
    }
    load(url)
}

/// The still picture of the sticker at `url`, for a sticker drawn from a `side` px source.
fn still_texture(ui: &Ui, state: &State, url: &str, side: u32) -> Option<TextureHandle> {
    sharp_or(
        ui.ctx(),
        state,
        url,
        sized_url(url, side),
        |u| media::texture(ui, state, u),
        |_| true,
    )
}

/// The sprite sheet at `url` of `frames` pictures, from a source of at most `side` px a frame.
fn sheet_texture(
    ctx: &Context,
    state: &State,
    url: &str,
    frames: u32,
    side: u32,
) -> Option<TextureHandle> {
    let max_width = ctx.input(|i| i.max_texture_side);
    let side = sheet_side(side, frames, max_width, budget::sheet_bytes());
    sharp_or(
        ctx,
        state,
        url,
        sized_url(url, side),
        |u| media::sheet_texture(ctx, state, u),
        |sheet| is_strip(sheet.size(), frames),
    )
}

/// Whether a picture of this size is a strip of `frames` square pictures. The service answers a
/// still picture for some stickers, which must not be cut into frames.
fn is_strip([w, h]: [usize; 2], frames: u32) -> bool {
    (w as f32 / h.max(1) as f32 - frames as f32).abs() < 0.5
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
    crate::components::named(&r, || {
        let kind = crate::i18n::t("preview.sticker");
        if s.text.is_empty() { kind } else { &s.text }.to_owned()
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
    fn the_side_fetched_suits_the_pixels_drawn() {
        let side = |points: f32, ppp: f32| source_side(points * ppp, false);
        assert_eq!(side(MESSAGE_SIDE, 1.0), 130);
        assert_eq!(side(MESSAGE_SIDE, 1.5), 240);
        assert_eq!(side(MESSAGE_SIDE, 2.0), 240);
        assert_eq!(side(MESSAGE_SIDE, 2.125), 360);
        assert_eq!(side(MESSAGE_SIDE, 3.0), 360);
        // The panel's small cells stay small until the screen is very dense.
        assert_eq!(side(PANEL_SIDE, 2.125), 130);
        assert_eq!(side(PANEL_SIDE, 3.0), 240);
        assert_eq!(source_side(MESSAGE_SIDE * 3.0, true), 240);
    }

    #[test]
    fn a_long_sheet_takes_a_smaller_side() {
        let mib = 1024 * 1024;
        assert_eq!(sheet_side(360, 10, 16_384, 8 * mib), 360);
        assert_eq!(sheet_side(360, 24, 16_384, 8 * mib), 240);
        assert_eq!(sheet_side(360, 24, 4_096, 8 * mib), 130);
        assert_eq!(sheet_side(360, 200, 16_384, 8 * mib), 130);
        assert_eq!(sheet_side(240, 4, 16_384, 8 * mib), 240);
    }

    #[test]
    fn only_the_sticker_services_130_address_is_enlarged() {
        let still = "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=21979&size=130";
        let big = "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=21979&size=360";
        assert_eq!(sized_url(still, 360).as_deref(), Some(big));
        assert_eq!(
            sized_url(
                "https://zalo-api.zadn.vn/api/emoticon/sprite?size=130&eid=21979",
                240
            )
            .as_deref(),
            Some("https://zalo-api.zadn.vn/api/emoticon/sprite?size=240&eid=21979")
        );
        assert_eq!(sized_url(still, 130), None);
        assert_eq!(sized_url(big, 240), None);
        for other in [
            "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=1&size=1300",
            "https://zalo-api.zadn.vn/other?eid=1&size=130",
            "https://example.com/api/emoticon/sticker/webpc?eid=1&size=130",
        ] {
            assert_eq!(sized_url(other, 360), None, "{other}");
        }
    }

    #[test]
    fn a_still_picture_is_not_taken_for_a_sheet() {
        assert!(is_strip([2880, 360], 8));
        assert!(!is_strip([240, 240], 8));
    }

    #[test]
    fn the_130_picture_is_asked_for_when_the_larger_one_fails() {
        use zalor_model::{Account, ClientEvent, UserId};
        let url = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=1&size=130";
        let big = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=1&size=360";
        let ctx = Context::default();
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        let fetch = |url: &str| [Command::FetchMedia { url: url.into() }];

        assert!(sheet_texture(&ctx, &state, url, 4, 360).is_none());
        assert_eq!(media::after_frame(&ctx, &mut state), fetch(big));
        assert!(sheet_texture(&ctx, &state, url, 4, 360).is_none());
        assert!(
            media::after_frame(&ctx, &mut state).is_empty(),
            "the 130 one is not fetched beside it"
        );

        state.apply(ClientEvent::MediaFailed {
            url: big.into(),
            reason: String::new(),
        });
        assert!(sheet_texture(&ctx, &state, url, 4, 360).is_none());
        assert_eq!(media::after_frame(&ctx, &mut state), fetch(url));
    }

    #[test]
    fn elapsed_time_never_goes_negative() {
        assert_eq!(elapsed_ms(1.0, 2.0), 0);
        assert_eq!(elapsed_ms(2.5, 1.0), 1500);
    }
}
