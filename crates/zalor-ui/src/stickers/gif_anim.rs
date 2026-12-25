//! Animated GIFs in the chat log and the GIF picker.
//!
//! The official client shows a GIF message as a plain `<img src=oriUrl>` (`we.render`, case
//! `MSG_GIF`, compact-app-pc.js @993890): the browser plays it at once and forever, over the still
//! `thumbUrl` that is shown while the file loads (`gif-preload`, @994120). There is no click
//! action, pause or play button. In the picker a tile starts as `preview.url` (a still) and is
//! swapped for `normal.url` once that has loaded (`Oe._doWork` / `Ce._progress`, @13149000).
//!
//! zalor decodes every frame on the media decoder threads ([`crate::media`] calls [`decode_into`]
//! after it decoded the first frame) and keeps them on the CPU, one egui texture per GIF that is
//! updated when the frame changes. The frames are scaled to at most [`MAX_SIDE`] pixels and a GIF
//! keeps at most [`MAX_BYTES`] of them (a longer one plays its first part again), so a chat full
//! of GIFs stays bounded; how many are kept is in [`crate::platform::budget`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use egui::{ColorImage, Context, Id, Rect, TextureHandle, TextureOptions, Ui};
#[cfg(any(not(target_arch = "wasm32"), test))]
use image::{AnimationDecoder, DynamicImage};

#[cfg(any(not(target_arch = "wasm32"), test))]
/// Frames are scaled to fit this many pixels on their longer side (the bubble is at most 368 pt).
pub const MAX_SIDE: u32 = 400;
#[cfg(any(not(target_arch = "wasm32"), test))]
/// Frame bytes kept per GIF (RGBA).
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
/// The largest side of an animation's canvas; a larger GIF stays a still. Every frame is
/// composed at this size before it is scaled down.
#[cfg(any(not(target_arch = "wasm32"), test))]
const MAX_CANVAS_SIDE: u32 = 4096;
/// The longest one animation is worked on. Every frame is composed at the canvas size, so a
/// small file can cost many seconds, and it holds one of the few decoder threads; past this it
/// plays the frames read so far.
#[cfg(any(not(target_arch = "wasm32"), test))]
const TIME_BUDGET: Duration = Duration::from_secs(2);
/// Frames read from one GIF, however small they are.
#[cfg(any(not(target_arch = "wasm32"), test))]
const MAX_FRAMES: usize = 1000;
#[cfg(any(not(target_arch = "wasm32"), test))]
/// A delay of this many ms or less plays as [`SLOW`]: what browsers do with `0` and `1` cs.
const MIN_DELAY_MS: u32 = 10;
const SLOW_DELAY_MS: u32 = 100;

/// The size of a GIF message's bubble: PC's `_estimateSize` for `MSG_GIF` (compact-app-pc.js
/// @21899188): at least 160x110, at most 368 high and `container` wide (at most 798), with the
/// picture's aspect ratio kept. No size known: 368x368.
#[expect(
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::manual_clamp,
    reason = "PC's formula, kept letter for letter; picture sides are far below 2^23"
)]
pub fn bubble_size(width: u32, height: u32, container: f32) -> egui::Vec2 {
    const MIN_W: f32 = 160.0;
    const MIN_H: f32 = 110.0;
    const MAX_H: f32 = 368.0;
    if width == 0 || height == 0 {
        return egui::vec2(MAX_H, MAX_H);
    }
    let (n, a) = (width as f32, height as f32);
    let o = container.clamp(MIN_W, 798.0);
    let (mut d, mut u) = (n, a);
    if n < MIN_W && a < MIN_H {
        (d, u) = (MIN_W, MIN_H);
    } else if n > o && a > MAX_H {
        u = MAX_H;
        d = (n * MAX_H / a).round();
        if d > o {
            u = (u * o / d).round().max(MIN_H);
            d = o;
        }
        d = d.max(MIN_W);
    } else if a > MAX_H {
        u = MAX_H;
        d = (n * MAX_H / a).round().max(MIN_W);
    } else if (MIN_H..=MAX_H).contains(&a) {
        if n > o {
            d = o;
            u = (a * o / n).round().max(MIN_H);
        } else if n < MIN_W {
            d = MIN_W;
            u = (a * MIN_W / n).round().max(MIN_H).min(MAX_H);
        }
    } else {
        // a < MIN_H
        u = MIN_H;
        d = if n > o {
            o
        } else {
            (MIN_H / a * n).round().clamp(MIN_W, o)
        };
    }
    egui::vec2(d, u)
}

#[cfg(any(not(target_arch = "wasm32"), test))]
/// Whether `bytes` start like a GIF file.
pub fn is_gif(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

/// The decoded frames of a GIF: the pictures and how long each shows, in ms.
pub struct Frames {
    pub images: Vec<ColorImage>,
    pub delays: Vec<u32>,
}

impl Frames {
    /// The memory the frames take.
    pub fn bytes(&self) -> usize {
        self.images.iter().map(|i| i.pixels.len() * 4).sum()
    }

    /// Total play time in ms.
    pub fn duration(&self) -> u64 {
        self.delays.iter().map(|d| u64::from(*d)).sum()
    }

    /// The frame showing `t` ms after the start of a loop that never ends.
    pub fn index_at(&self, t: u64) -> usize {
        let total = self.duration().max(1);
        let mut at = t % total;
        for (i, d) in self.delays.iter().enumerate() {
            if at < u64::from(*d) {
                return i;
            }
            at -= u64::from(*d);
        }
        0
    }

    /// Ms until the frame after `t`'s one shows.
    pub fn until_next(&self, t: u64) -> u64 {
        let total = self.duration().max(1);
        let mut at = t % total;
        for d in &self.delays {
            if at < u64::from(*d) {
                return u64::from(*d) - at;
            }
            at -= u64::from(*d);
        }
        SLOW_DELAY_MS.into()
    }
}

#[cfg(any(not(target_arch = "wasm32"), test))]
/// A browser's delay for a GIF frame of `cs` hundredths of a second.
fn delay_ms(numer: u32, denom: u32) -> u32 {
    let ms = numer.checked_div(denom).unwrap_or(0);
    if ms <= MIN_DELAY_MS {
        SLOW_DELAY_MS
    } else {
        ms
    }
}

#[cfg(any(not(target_arch = "wasm32"), test))]
/// Decodes every frame of the GIF in `bytes`, scaled to `max_side`, up to [`MAX_BYTES`]. `None`
/// for a picture that is not a GIF or has a single frame (nothing to play).
pub fn decode(bytes: &[u8], max_side: u32) -> Option<Frames> {
    let started = std::time::Instant::now();
    decode_until(bytes, max_side, |_| started.elapsed() >= TIME_BUDGET)
}

/// [`decode`], stopping when `over` says so of the number of frames read.
#[cfg(any(not(target_arch = "wasm32"), test))]
fn decode_until(
    bytes: &[u8],
    max_side: u32,
    mut over: impl FnMut(usize) -> bool,
) -> Option<Frames> {
    if !is_gif(bytes) {
        return None;
    }
    let decoder = crate::picture::gif(bytes, MAX_CANVAS_SIDE).ok()?;
    let mut frames = Frames {
        images: Vec::new(),
        delays: Vec::new(),
    };
    let mut total = 0usize;
    for (read, frame) in decoder.into_frames().take(MAX_FRAMES).enumerate() {
        if over(read) {
            break;
        }
        let Ok(frame) = frame else { break };
        let (numer, denom) = frame.delay().numer_denom_ms();
        let delay = delay_ms(numer, denom);
        let rgba = DynamicImage::ImageRgba8(frame.into_buffer());
        let rgba = if rgba.width() > max_side || rgba.height() > max_side {
            rgba.thumbnail(max_side, max_side)
        } else {
            rgba
        }
        .to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        total += size[0] * size[1] * 4;
        if total > MAX_BYTES && !frames.images.is_empty() {
            break;
        }
        frames
            .images
            .push(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()));
        frames.delays.push(delay);
    }
    (frames.images.len() > 1).then_some(frames)
}

struct Anim {
    frames: Arc<Frames>,
    texture: Option<TextureHandle>,
    shown: usize,
    /// Egui time the loop started at.
    started: f64,
    used: u64,
    /// How far from the middle of the view it was painted.
    off: f32,
}

#[derive(Default)]
struct Store {
    anims: HashMap<String, Anim>,
    /// Decoded by a worker, not yet in `anims`.
    arrived: Vec<(String, Frames)>,
    #[cfg(any(not(target_arch = "wasm32"), test))]
    /// URLs that decoded to a single frame or failed: not asked again.
    still: std::collections::HashSet<String>,
    frame: u64,
    /// Those that stand still for want of room, or were thrown out.
    dropped: HashMap<String, Dropped>,
    /// Those of `dropped` that fit again, and whether their decoding has been started.
    again: HashMap<String, bool>,
}

impl Store {
    /// Takes in what the decoders finished.
    fn take_arrived(&mut self, now: f64) {
        for (url, frames) in std::mem::take(&mut self.arrived) {
            let off = self.dropped.remove(&url).map_or(f32::MAX, |d| d.off);
            self.again.remove(&url);
            self.anims.insert(
                url,
                Anim {
                    frames: Arc::new(frames),
                    texture: None,
                    shown: usize::MAX,
                    started: now,
                    used: self.frame,
                    off,
                },
            );
        }
    }
}

type Shared = Arc<Mutex<Store>>;

fn shared(ctx: &Context) -> Shared {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Shared>(Id::unique("zalor-gif-anim"))
            .clone()
    })
}

#[cfg(any(not(target_arch = "wasm32"), test))]
/// Called on a decoder thread with the bytes of `url`: decodes the animation, if it is one, and
/// hands it to the UI.
pub fn decode_into(ctx: &Context, url: &str, bytes: &[u8]) {
    let frames = decode(bytes, MAX_SIDE);
    let shared = shared(ctx);
    let mut store = shared.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(f) = frames {
        store.arrived.push((url.to_owned(), f));
    } else {
        store.still.insert(url.to_owned());
        store.dropped.remove(url);
        store.again.remove(url);
    }
    drop(store);
    ctx.request_repaint();
}

/// The part of a `picture`-sized texture that covers `target` (CSS `background-size: cover`,
/// centred), as a uv rect.
pub fn cover_uv(picture: egui::Vec2, target: egui::Vec2) -> Rect {
    if picture.x <= 0.0 || picture.y <= 0.0 || target.x <= 0.0 || target.y <= 0.0 {
        return Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    }
    let (pa, ta) = (picture.x / picture.y, target.x / target.y);
    let (fx, fy) = if pa > ta {
        (ta / pa, 1.0)
    } else {
        (1.0, pa / ta)
    };
    Rect::from_min_max(
        egui::pos2((1.0 - fx) / 2.0, (1.0 - fy) / 2.0),
        egui::pos2(f32::midpoint(1.0, fx), f32::midpoint(1.0, fy)),
    )
}

/// The "pause animations" choice as last read from the model (`None`: follow "reduce motion").
#[derive(Clone, Copy)]
struct Pause(Option<bool>);

fn pause_id() -> Id {
    Id::unique("zalor-motion-pause")
}

/// Sets the person's choice, every frame.
pub(crate) fn set_pause(ctx: &Context, choice: Option<bool>) {
    ctx.data_mut(|d| d.insert_temp(pause_id(), Pause(choice)));
}

/// Whether GIFs and stickers stay still until pointed at: the person's choice, else "reduce
/// motion".
pub(crate) fn paused(ctx: &Context) -> bool {
    // A battery or data saver stills them whatever was chosen: every frame costs.
    if crate::media::autoplay::restricted() {
        return true;
    }
    ctx.data(|d| d.get_temp::<Pause>(pause_id()))
        .and_then(|p| p.0)
        .unwrap_or_else(|| crate::look::reduced_motion(ctx))
}

/// Whether anything of the window can be seen: nothing is redrawn for animation otherwise.
pub(crate) fn window_shown(ctx: &Context) -> bool {
    ctx.input(|i| i.viewport().visible()) != Some(false)
}

/// Draws the animation of `url` into `rect` (rounded by `radius`) at the current time; `cover`
/// crops it to fill `rect` instead of stretching it. Returns `false` when it is not ready (not
/// downloaded, still decoding, or a one-frame GIF): the caller draws its still then.
pub fn paint(ui: &Ui, url: &str, rect: Rect, radius: egui::CornerRadius, cover: bool) -> bool {
    let ctx = ui.ctx();
    crate::sticker_view::want_kept(ctx);
    let shared = shared(ctx);
    let mut store = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let store = &mut *store;
    let now = ctx.input(|i| i.time);
    store.take_arrived(now);
    let off = rect.center().distance(ui.clip_rect().center());
    let Some(anim) = store.anims.get_mut(url) else {
        if let Some(dropped) = store.dropped.get_mut(url) {
            dropped.used = store.frame;
            dropped.off = off;
        }
        return false;
    };
    anim.used = store.frame;
    anim.off = off;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped at 0"
    )]
    let elapsed = ((now - anim.started).max(0.0) * 1000.0) as u64;
    // Paused, a GIF is its first frame unless pointed at.
    let still = paused(ctx) && !ui.rect_contains_pointer(rect);
    let elapsed = if still { 0 } else { elapsed };
    let index = anim.frames.index_at(elapsed);
    if anim.texture.is_none() || anim.shown != index {
        let image = anim.frames.images[index].clone();
        match &mut anim.texture {
            Some(t) => t.set(image, TextureOptions::LINEAR),
            None => {
                anim.texture =
                    crate::texture::load(ctx, format!("gif:{url}"), image, TextureOptions::LINEAR);
            }
        }
        anim.shown = index;
    }
    let Some(texture) = &anim.texture else {
        return false;
    };
    let uv = if cover {
        cover_uv(texture.size_vec2(), rect.size())
    } else {
        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0))
    };
    egui::Image::new(texture)
        .uv(uv)
        .corner_radius(radius)
        .paint_at(ui, rect);
    let wait = anim.frames.until_next(elapsed);
    if !still && ui.is_rect_visible(rect) && window_shown(ctx) {
        ctx.request_repaint_after(Duration::from_millis(wait));
    }
    true
}

/// Call after a frame: counts the frame and decides which animations have frames.
pub fn after_frame(ctx: &Context) {
    let shared = shared(ctx);
    let mut store = shared.lock().unwrap_or_else(PoisonError::into_inner);
    store.take_arrived(ctx.input(|i| i.time));
    store.frame += 1;
    let (bytes, most) = crate::platform::budget::animations();
    share_room(&mut store, bytes, most);
}

/// Drops every animation that has no place on screen.
#[cfg(target_os = "android")]
pub(crate) fn trim(ctx: &Context) {
    let shared = shared(ctx);
    let mut store = shared.lock().unwrap_or_else(PoisonError::into_inner);
    share_room(&mut store, 0, 0);
}

/// [`after_frame`] with explicit limits.
fn share_room(store: &mut Store, max_bytes: usize, max_count: usize) {
    let candidate = |url: &String, bytes, used, off, held| Candidate {
        url: url.clone(),
        bytes,
        used,
        off,
        held,
    };
    let all: Vec<Candidate> = store
        .anims
        .iter()
        .map(|(u, a)| candidate(u, a.frames.bytes(), a.used, a.off, true))
        .chain(
            store
                .dropped
                .iter()
                .map(|(u, d)| candidate(u, d.bytes, d.used, d.off, false)),
        )
        .collect();
    let kept = gif_budget::choose(all, store.frame, max_bytes, max_count);
    let dropped = &mut store.dropped;
    store.anims.retain(|url, a| {
        let keep = kept.contains(url);
        if !keep {
            let gone = Dropped {
                bytes: a.frames.bytes(),
                used: a.used,
                off: a.off,
            };
            dropped.insert(url.clone(), gone);
        }
        keep
    });
    store.again.retain(|url, _| kept.contains(url));
    for url in kept {
        if !store.anims.contains_key(&url) {
            store.again.entry(url).or_insert(false);
        }
    }
    gif_budget::bound(&mut store.dropped, store.frame);
}

/// The animations to decode again, not yet started.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn wanted_again(ctx: &Context) -> Vec<String> {
    let shared = shared(ctx);
    let store = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let waiting = store.again.iter().filter(|(_, started)| !**started);
    waiting.map(|(url, _)| url.clone()).collect()
}

/// The decoding of `url` has been started, or `gave_up`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn decoding(ctx: &Context, url: &str, gave_up: bool) {
    let shared = shared(ctx);
    let mut store = shared.lock().unwrap_or_else(PoisonError::into_inner);
    if gave_up {
        store.again.remove(url);
        store.dropped.remove(url);
    } else if let Some(started) = store.again.get_mut(url) {
        *started = true;
    }
}

#[path = "gif_budget.rs"]
mod gif_budget;
use gif_budget::{Candidate, Dropped};

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, RgbaImage};

    #[test]
    fn an_animation_that_takes_too_long_plays_what_was_read() {
        let gif = gif(&[(1, 100), (2, 100), (3, 100)]);
        let frames = |f: Option<Frames>| f.map(|f| f.images.len());
        assert_eq!(frames(decode_until(&gif, MAX_SIDE, |_| false)), Some(3));
        assert_eq!(frames(decode_until(&gif, MAX_SIDE, |n| n == 2)), Some(2));
        assert_eq!(frames(decode_until(&gif, MAX_SIDE, |_| true)), None);
    }

    /// Received from somebody else, these aborted the app: nothing limited what the animation
    /// decoder allocated (17 GB for 35 bytes).
    #[test]
    fn a_tiny_file_that_claims_a_huge_canvas_or_frame_is_not_allocated() {
        for bytes in [
            crate::picture::tests::gif(u16::MAX, 1),
            crate::picture::tests::gif(4097, 1),
            crate::picture::tests::gif(8, u16::MAX),
        ] {
            assert!(decode(&bytes, MAX_SIDE).is_none());
        }
    }

    fn gif(frames: &[(u8, u32)]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut out);
            for (shade, ms) in frames {
                let img = RgbaImage::from_pixel(8, 6, image::Rgba([*shade, 0, 0, 255]));
                let delay = Delay::from_numer_denom_ms(*ms, 1);
                enc.encode_frame(Frame::from_parts(img, 0, 0, delay))
                    .unwrap();
            }
        }
        out
    }

    #[test]
    fn frames_and_delays_are_read() {
        let f = decode(&gif(&[(10, 100), (200, 300)]), MAX_SIDE).unwrap();
        assert_eq!(f.images.len(), 2);
        assert_eq!(f.images[0].size, [8, 6]);
        assert_eq!(f.delays, vec![100, 300]);
        assert_eq!(f.duration(), 400);
    }

    #[test]
    fn a_single_frame_or_a_non_gif_has_no_animation() {
        assert!(decode(&gif(&[(10, 100)]), MAX_SIDE).is_none());
        assert!(decode(b"not a gif at all", MAX_SIDE).is_none());
        assert!(!is_gif(b"\x89PNG"));
        assert!(is_gif(b"GIF89a.."));
    }

    #[test]
    fn bubble_sizes_follow_estimate_size() {
        // Small: the 160x110 minimum box.
        assert_eq!(bubble_size(100, 80, 500.0), egui::vec2(160.0, 110.0));
        // Fits as it is.
        assert_eq!(bubble_size(300, 200, 500.0), egui::vec2(300.0, 200.0));
        // Too tall: 368 high.
        assert_eq!(bubble_size(400, 736, 500.0), egui::vec2(200.0, 368.0));
        // Too wide for the container.
        assert_eq!(bubble_size(800, 400, 500.0), egui::vec2(500.0, 250.0));
        // Wide and tall: the height cap first, then the width cap.
        assert_eq!(bubble_size(1000, 800, 300.0), egui::vec2(300.0, 240.0));
        // Narrow but tall enough: widened to 160.
        assert_eq!(bubble_size(80, 200, 500.0), egui::vec2(160.0, 368.0));
        // Wide and flat.
        assert_eq!(bubble_size(500, 50, 400.0), egui::vec2(400.0, 110.0));
        // Unknown.
        assert_eq!(bubble_size(0, 0, 400.0), egui::vec2(368.0, 368.0));
    }

    #[test]
    fn cover_crops_the_longer_side() {
        // A 2:1 picture in a square tile shows its middle half.
        let uv = cover_uv(egui::vec2(200.0, 100.0), egui::vec2(50.0, 50.0));
        assert_eq!(
            (uv.min.x, uv.max.x, uv.min.y, uv.max.y),
            (0.25, 0.75, 0.0, 1.0)
        );
        let uv = cover_uv(egui::vec2(100.0, 200.0), egui::vec2(50.0, 50.0));
        assert_eq!(
            (uv.min.x, uv.max.x, uv.min.y, uv.max.y),
            (0.0, 1.0, 0.25, 0.75)
        );
    }

    #[test]
    fn short_delays_play_like_a_browser() {
        assert_eq!(delay_ms(0, 1), SLOW_DELAY_MS);
        assert_eq!(delay_ms(10, 1), SLOW_DELAY_MS);
        assert_eq!(delay_ms(20, 1), 20);
    }

    /// Thrown out for room, an animation is asked to be decoded again once it fits.
    #[test]
    fn one_that_stood_still_moves_again() {
        let mut store = Store::default();
        let frames = || decode(&gif(&[(1, 50), (2, 50)]), MAX_SIDE).unwrap();
        let size = frames().bytes();
        for url in ["near", "far"] {
            store.arrived.push((url.to_owned(), frames()));
        }
        store.take_arrived(0.0);
        let paint = |store: &mut Store, url: &str, off| {
            if let Some(a) = store.anims.get_mut(url) {
                (a.used, a.off) = (store.frame, off);
            } else if let Some(d) = store.dropped.get_mut(url) {
                (d.used, d.off) = (store.frame, off);
            }
        };
        let step = |store: &mut Store, on_screen: &[(&str, f32)]| {
            for (url, off) in on_screen {
                paint(store, url, *off);
            }
            store.frame += 1;
            share_room(store, size, 24);
        };
        step(&mut store, &[("near", 0.0), ("far", 500.0)]);
        assert!(store.anims.contains_key("near") && !store.anims.contains_key("far"));
        assert!(store.again.is_empty());
        // Scrolled: the other is in the middle now.
        step(&mut store, &[("near", 500.0), ("far", 0.0)]);
        assert!(!store.anims.contains_key("near"));
        assert_eq!(store.again.get("far"), Some(&false));
        store.arrived.push(("far".to_owned(), frames()));
        store.take_arrived(1.0);
        step(&mut store, &[("near", 500.0), ("far", 0.0)]);
        assert!(store.anims.contains_key("far") && store.again.is_empty());
    }

    #[test]
    fn the_loop_never_ends() {
        let f = Frames {
            images: vec![ColorImage::filled([1, 1], egui::Color32::RED); 3],
            delays: vec![100, 200, 100],
        };
        assert_eq!(f.index_at(0), 0);
        assert_eq!(f.index_at(99), 0);
        assert_eq!(f.index_at(100), 1);
        assert_eq!(f.index_at(299), 1);
        assert_eq!(f.index_at(300), 2);
        assert_eq!(f.index_at(400), 0, "wraps");
        assert_eq!(f.index_at(1_000_050), 0);
        assert_eq!(f.until_next(50), 50);
        assert_eq!(f.until_next(100), 200);
    }

    #[test]
    fn big_frames_are_scaled_and_capped() {
        let f = decode(&gif(&[(1, 50), (2, 50)]), 4).unwrap();
        assert_eq!(f.images[0].size, [4, 3]);
    }
}
