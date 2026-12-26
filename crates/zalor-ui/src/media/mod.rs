//! Pictures from the network (avatars, photos, video posters, stickers) as egui textures.
//!
//! The UI does no network I/O. Drawing code asks
//! [`texture`] (or [`full_texture`] for the image viewer) for a URL; if the model has no bytes
//! for it yet, the URL is noted, and after the frame [`after_frame`] turns the noted URLs into
//! [`zalor_model::Command::FetchMedia`]. When the bytes arrive
//! ([`zalor_model::ClientEvent::MediaLoaded`]), the next [`texture`] hands them to a decoder
//! thread and notes the URL so [`after_frame`] drops the bytes from the model. Decoding
//! (JPEG, PNG, WebP, GIF first frame) and scaling never run on the UI thread; the decoder asks
//! for a repaint when a picture is ready, and the UI uploads it. Textures are kept in a bounded
//! least-recently-used cache in the egui context.

pub(crate) mod autoplay;
pub(crate) mod avatar;
pub(crate) mod image_viewer;
pub(crate) mod qr;
pub(crate) mod qr_scan;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod video_viewer;
pub(crate) mod voice;
pub(crate) mod voice_rec;
#[cfg(any(target_os = "android", test))]
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "read by the Android app only")
)]
pub mod voice_remote;
pub(crate) mod voice_text_ui;

use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use egui::{ColorImage, Context, Id, TextureHandle, TextureOptions, Ui};
use zalor_model::{Command, Media, State};

use crate::picture;
use crate::platform::budget;

/// Inline pictures (avatars, chat photos, posters, stickers) fit this many pixels on their longer
/// side. Chat pictures and avatars are drawn well under 512 logical pixels, so this keeps them
/// sharp at their on-screen size while making each texture at most 1 MB instead of 4 MB. Zooming
/// the image viewer uses [`budget::full_side`] instead.
const MAX_SIDE: u32 = 512;
const MAX_THUMB_SIDE: u32 = 256;

/// How large a texture of a URL is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Size {
    Inline,
    Full,
    /// A gallery tile: a screenful of them fits the cache.
    Thumb,
    /// A sticker's sprite sheet: a strip that is very wide and not tall, so it is bounded by the
    /// GPU's texture side and its bytes ([`decode_sheet`]), not by [`Size::max_side`] of a photo.
    Sheet,
}

impl Size {
    fn max_side(self) -> u32 {
        match self {
            Self::Inline => MAX_SIDE,
            Self::Full => budget::full_side(),
            Self::Thumb => MAX_THUMB_SIDE,
            Self::Sheet => picture::MAX_SIDE,
        }
    }
}

type Key = (String, Size);

enum Entry {
    /// Handed to a decoder.
    Decoding,
    Ready {
        texture: TextureHandle,
        used: u64,
    },
    /// The bytes were not a picture `image` can decode.
    Broken,
    /// The picture declares a size past [`crate::picture`]'s limits.
    TooLarge(u32, u32),
}

impl Entry {
    /// Approximate bytes this entry retains; only `Ready` entries own a texture.
    fn bytes(&self) -> usize {
        match self {
            Self::Ready { texture, .. } => texture_bytes(texture),
            Self::Decoding | Self::Broken | Self::TooLarge(..) => 0,
        }
    }
}

/// Approximate bytes an uploaded texture retains on the CPU and on the GPU. Every upload here is
/// RGBA8, so this is `width * height * 4`.
fn texture_bytes(texture: &TextureHandle) -> usize {
    let [w, h] = texture.size();
    w.saturating_mul(h).saturating_mul(4)
}

#[cfg(not(target_arch = "wasm32"))]
struct Job {
    key: Key,
    bytes: Arc<[u8]>,
    /// Also look for QR codes (the viewer's pictures, when the preference is on).
    qr: bool,
    /// The picture is there already: only the frames of the animation are wanted.
    frames_only: bool,
}

#[cfg(not(target_arch = "wasm32"))]
type Done = Arc<Mutex<Vec<(Key, Result<ColorImage, picture::Error>)>>>;

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    /// Sum of [`Entry::bytes`] over `entries`; kept in sync by [`Cache::insert`] and [`evict`].
    bytes: usize,
    frame: u64,
    /// URLs to fetch.
    wanted: Vec<String>,
    /// Pictures from outside Zalo wait for a press ([`held`]), and those pressed.
    gate: bool,
    allowed: std::collections::HashSet<String>,
    /// [`State::moved`] as of the last frame: Zalo addresses that lead elsewhere.
    moved: std::collections::HashMap<String, String>,
    /// URLs whose bytes went to a decoder and can leave the model.
    taken: Vec<String>,
    /// The encoded bytes of the last full-size pictures, newest last: reading their text
    /// ([`full_bytes`]) needs no second fetch.
    full: Vec<(String, Arc<[u8]>)>,
    #[cfg(not(target_arch = "wasm32"))]
    jobs: Option<Sender<Job>>,
    #[cfg(not(target_arch = "wasm32"))]
    done: Done,
}

/// How many full-size pictures' bytes are kept, and how much they may take together.
const KEPT_FULL: usize = 3;
const KEPT_FULL_BYTES: usize = 24 * 1024 * 1024;

impl Cache {
    fn keep_full(&mut self, url: &str, bytes: &Arc<[u8]>) {
        self.full.retain(|(u, _)| u != url);
        self.full.push((url.to_owned(), bytes.clone()));
        while self.full.len() > 1
            && (self.full.len() > KEPT_FULL
                || self.full.iter().map(|(_, b)| b.len()).sum::<usize>() > KEPT_FULL_BYTES)
        {
            self.full.remove(0);
        }
    }

    fn holds(&self, url: &str) -> bool {
        let web = url.split_once("://").is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
        });
        let elsewhere = !zalor_model::links::is_zalo_media(url) || self.moved.contains_key(url);
        self.gate && web && elsewhere && !self.allowed.contains(url)
    }

    /// Inserts `entry`, keeping the byte total accurate when it replaces an older entry.
    fn insert(&mut self, key: Key, entry: Entry) {
        let bytes = entry.bytes();
        if let Some(old) = self.entries.insert(key, entry) {
            self.bytes -= old.bytes();
        }
        self.bytes += bytes;
    }
}

type Shared = Arc<Mutex<Cache>>;

fn shared(ctx: &Context) -> Shared {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Shared>(Id::unique("zalor-media"))
            .clone()
    })
}

/// Decodes `bytes` into an image no larger than `max_side` on its longer side.
pub fn decode_max(bytes: &[u8], max_side: u32) -> Result<ColorImage, picture::Error> {
    let image = picture::decode(bytes)?;
    let image = if image.width() > max_side || image.height() > max_side {
        image.thumbnail(max_side, max_side)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// Decodes `bytes` into an inline-sized image.
pub fn decode(bytes: &[u8]) -> Result<ColorImage, picture::Error> {
    decode_max(bytes, MAX_SIDE)
}

/// Decodes a sprite sheet, shrunk only as far as the GPU (`max_width`) and `max_bytes` ask:
/// every pixel taken off its width comes off each of its frames.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "picture sides are small and the scale is in 0..1"
)]
fn decode_sheet(
    bytes: &[u8],
    max_width: usize,
    max_bytes: usize,
) -> Result<ColorImage, picture::Error> {
    let image = picture::decode(bytes)?;
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    let scale = (max_width as f64 / w.max(h))
        .min((max_bytes as f64 / (w * h * 4.0)).sqrt())
        .min(1.0);
    let image = if scale < 1.0 {
        let side = |v: f64| ((v * scale) as u32).max(1);
        image.resize_exact(side(w), side(h), image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// Decodes `bytes` for a texture of `size`.
fn decode_for(ctx: &Context, size: Size, bytes: &[u8]) -> Result<ColorImage, picture::Error> {
    if size == Size::Sheet {
        let max_width = ctx.input(|i| i.max_texture_side);
        return decode_sheet(bytes, max_width, budget::sheet_bytes());
    }
    decode_max(bytes, size.max_side())
}

/// Starts the decoder threads. They end when the cache (and so the sender) is dropped.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_decoders(ctx: &Context, done: &Done) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for i in 0..budget::decoders() {
        let (rx, done, ctx) = (rx.clone(), done.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("zalor-decode-{i}"))
            .spawn(move || decoder(&rx, &done, &ctx));
        if let Err(e) = spawned {
            log::warn!("cannot start a picture decoder: {e}");
        }
    }
    tx
}

#[cfg(not(target_arch = "wasm32"))]
fn decoder(rx: &Mutex<Receiver<Job>>, done: &Done, ctx: &Context) {
    loop {
        let job = rx.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(Job {
            key,
            bytes,
            qr,
            frames_only,
        }) = job
        else {
            return;
        };
        if frames_only {
            crate::gif_anim::decode_into(ctx, &key.0, &bytes);
            continue;
        }
        let result = decode_for(ctx, key.1, &bytes);
        if key.1 == Size::Inline && crate::gif_anim::is_gif(&bytes) {
            // An animated GIF also keeps all its frames for the chat log.
            crate::gif_anim::decode_into(ctx, &key.0, &bytes);
        }
        let url = qr.then(|| key.0.clone());
        done.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((key, result));
        ctx.request_repaint();
        // After the picture is handed over, so the search does not delay it.
        if let Some(url) = url {
            crate::qr_scan::detect(ctx, &url, &bytes);
        }
    }
}

/// Uploads the pictures the decoders finished.
#[cfg(not(target_arch = "wasm32"))]
fn collect(ctx: &Context, cache: &mut Cache) {
    let finished = std::mem::take(&mut *cache.done.lock().unwrap_or_else(PoisonError::into_inner));
    let frame = cache.frame;
    for (key, result) in finished {
        let entry = uploaded(ctx, &key, result, frame);
        cache.insert(key, entry);
    }
}

/// The cache entry for a decode's result, uploading the picture.
fn uploaded(
    ctx: &Context,
    key: &Key,
    result: Result<ColorImage, picture::Error>,
    frame: u64,
) -> Entry {
    let image = match result {
        Ok(image) => image,
        Err(e) => {
            log::debug!("cannot decode a picture: {e}");
            return match e {
                picture::Error::TooLarge { width, height } => Entry::TooLarge(width, height),
                picture::Error::Bad(_) => Entry::Broken,
            };
        }
    };
    let name = format!("media:{:?}:{}", key.1, key.0);
    match crate::texture::load(ctx, name, image, TextureOptions::LINEAR) {
        Some(texture) => Entry::Ready {
            texture,
            used: frame,
        },
        None => Entry::Broken,
    }
}

/// Whether pictures from outside Zalo wait for a press. A message names their address, and
/// fetching one tells that site the reader's IP address and when the chat was open.
pub fn set_hold_foreign(ctx: &Context, hold: bool) {
    let shared = shared(ctx);
    shared.lock().unwrap_or_else(PoisonError::into_inner).gate = hold;
}

/// Whether the picture at `url` waits for the user ([`allow`]).
pub fn held(ctx: &Context, url: &str) -> bool {
    let shared = shared(ctx);
    let cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    cache.holds(url)
}

/// The user asked to see the picture at `url`.
pub fn allow(ctx: &Context, url: &str) {
    let shared = shared(ctx);
    let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    cache.allowed.insert(url.to_owned());
    ctx.request_repaint();
}

/// The host that the Zalo address `url` sent its download on to, while it waits for a press.
pub fn moved_to(ctx: &Context, url: &str) -> Option<String> {
    let shared = shared(ctx);
    let cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    cache.moved.get(url).cloned()
}

/// The host shown before a press loads from it: `moved`, else that of `url`. A very long name
/// keeps its end, which is the part that says whose it is.
pub fn shown_host(moved: Option<&str>, url: &str) -> String {
    let host = moved
        .map(str::to_owned)
        .or_else(|| zalor_model::links::plain_host(url));
    host.map_or_else(|| "?".to_owned(), |h| keep_end(&h, 60))
}

/// The last `max` characters of `host`, marked with an ellipsis where something went.
fn keep_end(host: &str, max: usize) -> String {
    let n = host.chars().count();
    if n <= max {
        return host.to_owned();
    }
    let tail: String = host.chars().skip(n + 1 - max).collect();
    format!("\u{2026}{tail}")
}

/// `words` about `host`, laid out in at most `rows` lines of `width`: the host loses its start
/// until they fit, so that the end of the label never cuts it.
pub fn host_label(
    painter: &egui::Painter,
    words: &'static str,
    host: &str,
    font: &egui::FontId,
    color: egui::Color32,
    width: f32,
    rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut max = host.chars().count();
    loop {
        let text = crate::i18n::tf(words, &[("host", &keep_end(host, max))]);
        let galley = painter.layout(text, font.clone(), color, width);
        if galley.rows.len() <= rows.max(1) || max <= 8 {
            return galley;
        }
        max -= 1;
    }
}

/// The place of a held picture: says where it comes from, and loads it when pressed. `true`
/// when `url` is held.
pub fn held_tile(ui: &Ui, url: &str, rect: egui::Rect, radius: u8) -> bool {
    if !held(ui.ctx(), url) {
        return false;
    }
    let id = ui
        .scope_id()
        .with(("held-picture", url, rect.min.y.to_bits()));
    let response = ui
        .interact(rect, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let host = {
        let shared = shared(ui.ctx());
        let cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
        shown_host(cache.moved.get(url).map(String::as_str), url)
    };
    let text = crate::i18n::tf("widget.picture_from", &[("host", &host)]);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
    let p = crate::theme::palette(ui);
    // Outlined: its fill is that of the chat behind it in the light theme.
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(radius),
        p.input_bg,
        egui::Stroke::new(1.0, p.divider),
        egui::StrokeKind::Inside,
    );
    let icon = ui.painter().layout_no_wrap(
        crate::icons::IMAGE.to_owned(),
        crate::theme::regular(crate::tokens::text::HERO),
        p.text_secondary,
    );
    let font = crate::theme::regular(crate::tokens::text::CAPTION);
    let line = ui.fonts_mut(|f| f.row_height(&font));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rows =
        ((rect.height() - icon.size().y - crate::tokens::space::XS) / line).max(1.0) as usize;
    let galley = host_label(
        ui.painter(),
        "widget.picture_from",
        &host,
        &font,
        p.text,
        (rect.width() - 2.0 * crate::tokens::space::S).max(20.0),
        rows,
    );
    // The words under the icon; where they do not fit (a small thumbnail), the icon alone,
    // with the words on hover.
    let block = icon.size().y + crate::tokens::space::XS + galley.size().y;
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    // (A very narrow picture would break them a few letters to a line.)
    if block <= rect.height() && rect.width() >= 96.0 && galley.size().x <= rect.width() {
        let top = rect.center().y - block / 2.0;
        let icon_at = egui::pos2(rect.center().x - icon.size().x / 2.0, top);
        let text_at = egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            top + icon.size().y + crate::tokens::space::XS,
        );
        painter.galley(icon_at, icon, p.text_secondary);
        painter.galley(text_at, galley, p.text);
    } else {
        painter.galley(rect.center() - icon.size() / 2.0, icon, p.text_secondary);
    }
    let response = response.on_hover_text(text);
    if response.clicked() {
        allow(ui.ctx(), url);
    }
    true
}

/// The inline texture for `url`, if it is loaded. Otherwise notes that it is wanted.
pub fn texture(ui: &Ui, state: &State, url: &str) -> Option<TextureHandle> {
    lookup(ui.ctx(), state, url, Size::Inline)
}

/// The gallery tile's texture for `url`.
pub(crate) fn thumb_texture(ui: &Ui, state: &State, url: &str) -> Option<TextureHandle> {
    lookup(ui.ctx(), state, url, Size::Thumb)
}

/// The full-size texture for `url` (the image viewer).
pub fn full_texture(ctx: &Context, state: &State, url: &str) -> Option<TextureHandle> {
    lookup(ctx, state, url, Size::Full)
}

/// The texture of the sprite sheet at `url`.
pub(crate) fn sheet_texture(ctx: &Context, state: &State, url: &str) -> Option<TextureHandle> {
    lookup(ctx, state, url, Size::Sheet)
}

/// The encoded bytes of the picture at `url` that the viewer shows. `None` while they are
/// fetched again (they are not kept for good), or for a picture that waits for a press.
pub(crate) fn full_bytes(ctx: &Context, state: &State, url: &str) -> Option<Arc<[u8]>> {
    let shared = shared(ctx);
    let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.holds(url) {
        return None;
    }
    if let Some((_, bytes)) = cache.full.iter().find(|(u, _)| u == url) {
        return Some(bytes.clone());
    }
    match state.media(url) {
        Some(Media::Loaded(bytes)) => {
            cache.keep_full(url, bytes);
            cache.taken.push(url.to_owned());
            Some(bytes.clone())
        }
        None => {
            if !cache.wanted.iter().any(|u| u == url) {
                cache.wanted.push(url.to_owned());
            }
            None
        }
        Some(Media::Pending | Media::Failed) => None,
    }
}

/// Drops the kept bytes: behind the lock, or signed out.
pub(crate) fn forget_full(ctx: &Context) {
    let shared = shared(ctx);
    let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    cache.full.clear();
}

/// Whether the picture at `url` failed to load or decode.
pub fn failed(ctx: &Context, state: &State, url: &str) -> bool {
    if matches!(state.media(url), Some(Media::Failed)) {
        return true;
    }
    let shared = shared(ctx);
    let cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let sizes = [Size::Inline, Size::Full, Size::Thumb, Size::Sheet];
    sizes.iter().any(|s| {
        matches!(
            cache.entries.get(&(url.to_owned(), *s)),
            Some(Entry::Broken | Entry::TooLarge(..))
        )
    })
}

/// The declared size of the picture at `url`, if it was not shown for being too large.
pub fn oversized(ctx: &Context, url: &str) -> Option<(u32, u32)> {
    let shared = shared(ctx);
    let cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    [Size::Inline, Size::Full]
        .iter()
        .find_map(|s| match cache.entries.get(&(url.to_owned(), *s)) {
            Some(Entry::TooLarge(w, h)) => Some((*w, *h)),
            _ => None,
        })
}

fn lookup(ctx: &Context, state: &State, url: &str, size: Size) -> Option<TextureHandle> {
    if url.is_empty() {
        return None;
    }
    let shared = shared(ctx);
    let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    #[cfg(not(target_arch = "wasm32"))]
    collect(ctx, &mut cache);
    if cache.holds(url) {
        return None;
    }
    let frame = cache.frame;
    let key = (url.to_owned(), size);
    match cache.entries.get_mut(&key) {
        Some(Entry::Ready { texture, used }) => {
            *used = frame;
            return Some(texture.clone());
        }
        Some(Entry::Broken | Entry::TooLarge(..) | Entry::Decoding) => return None,
        None => {}
    }
    match state.media(url) {
        None => {
            if !cache.wanted.iter().any(|u| u == url) {
                cache.wanted.push(url.to_owned());
            }
            None
        }
        Some(Media::Pending | Media::Failed) => None,
        Some(Media::Loaded(bytes)) => {
            let bytes = bytes.clone();
            if size == Size::Full {
                cache.keep_full(url, &bytes);
            }
            crate::ocr::index::seen(ctx, url, &bytes);
            #[cfg(not(target_arch = "wasm32"))]
            {
                let done = cache.done.clone();
                let jobs = cache
                    .jobs
                    .get_or_insert_with(|| spawn_decoders(ctx, &done))
                    .clone();
                cache.insert(key.clone(), Entry::Decoding);
                cache.taken.push(url.to_owned());
                if jobs
                    .send(Job {
                        key: key.clone(),
                        bytes,
                        qr: size == Size::Full && crate::chat_prefs::get(ctx).detect_qr,
                        frames_only: false,
                    })
                    .is_err()
                {
                    cache.insert(key, Entry::Broken);
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                // There are no worker threads on the web, so the picture is decoded inline. Chat
                // pictures are small and capped at MAX_SIDE/the viewer's side, so this stays a short,
                // one-frame hitch rather than a frozen tab.
                cache.insert(key.clone(), Entry::Decoding);
                cache.taken.push(url.to_owned());
                let result = decode_for(ctx, key.1, &bytes);
                let entry = uploaded(ctx, &key, result, frame);
                cache.insert(key, entry);
            }
            None
        }
    }
}

/// Call after drawing a frame: returns the fetch commands for the pictures the frame wanted,
/// drops handed-off bytes from the model and evicts old textures.
pub fn after_frame(ctx: &Context, state: &mut State) -> Vec<Command> {
    let shared = shared(ctx);
    let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.moved != *state.moved() {
        cache.moved.clone_from(state.moved());
        ctx.request_repaint();
    }
    // A press, or the setting that loads other sites' pictures by itself, lets one go on.
    let go_on: Vec<String> = cache
        .moved
        .keys()
        .filter(|url| !cache.gate || cache.allowed.contains(*url))
        .cloned()
        .collect();
    let mut commands: Vec<Command> = Vec::new();
    for url in go_on {
        cache.moved.remove(&url);
        commands.extend(state.follow_redirect(&url));
    }
    commands.extend(
        cache
            .wanted
            .drain(..)
            .filter_map(|url| state.request_media(&url)),
    );
    for url in cache.taken.drain(..) {
        state.take_media(&url);
    }
    cache.frame += 1;
    evict(&mut cache);
    crate::gif_anim::after_frame(ctx);
    #[cfg(not(target_arch = "wasm32"))]
    commands.extend(animate_again(ctx, &mut cache, state));
    commands
}

/// Starts decoding the animations that fit again, fetching their bytes first where needed.
#[cfg(not(target_arch = "wasm32"))]
fn animate_again(ctx: &Context, cache: &mut Cache, state: &mut State) -> Vec<Command> {
    let mut commands = Vec::new();
    for url in crate::gif_anim::wanted_again(ctx) {
        match state.media(&url) {
            None => commands.extend(state.request_media(&url)),
            Some(Media::Pending) => {}
            Some(Media::Failed) => crate::gif_anim::decoding(ctx, &url, true),
            Some(Media::Loaded(_)) => {
                let Some(bytes) = state.take_media(&url) else {
                    continue;
                };
                let done = cache.done.clone();
                let jobs = cache.jobs.get_or_insert_with(|| spawn_decoders(ctx, &done));
                let job = Job {
                    key: (url.clone(), Size::Inline),
                    bytes,
                    qr: false,
                    frames_only: true,
                };
                let lost = jobs.send(job).is_err();
                crate::gif_anim::decoding(ctx, &url, lost);
            }
        }
    }
    commands
}

/// The system is short of memory: every texture and animation the last frame did not show goes,
/// to be fetched from the disk cache and decoded again when it is wanted. Any thread.
#[cfg(target_os = "android")]
pub(crate) fn trim(ctx: &Context) {
    {
        let shared = shared(ctx);
        let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
        evict_to(&mut cache, 0, 0);
    }
    crate::gif_anim::trim(ctx);
    ctx.request_repaint();
}

/// Evicts least-recently-used `Ready` textures until the cache is under both limits of
/// [`budget::textures`]. `Broken` entries cost no texture and `Decoding` ones are transient.
fn evict(cache: &mut Cache) {
    let (bytes, textures) = budget::textures();
    evict_to(cache, bytes, textures);
}

/// [`evict`] with explicit limits, so tests need not allocate megabytes.
fn evict_to(cache: &mut Cache, max_bytes: usize, max_textures: usize) {
    if cache.bytes <= max_bytes && cache.entries.len() <= max_textures {
        return;
    }
    let mut ready: Vec<(u64, Key)> = cache
        .entries
        .iter()
        .filter_map(|(key, e)| match e {
            // What the frame just drawn shows stays: throwing it out would only fetch and
            // decode it again for the next one, for as long as it is on screen.
            Entry::Ready { used, .. } if *used + 1 < cache.frame => Some((*used, key.clone())),
            Entry::Ready { .. } | Entry::Broken | Entry::TooLarge(..) | Entry::Decoding => None,
        })
        .collect();
    ready.sort_unstable_by_key(|(used, _)| *used);
    for (_, key) in ready {
        if cache.bytes <= max_bytes && cache.entries.len() <= max_textures {
            break;
        }
        // Dropping the `Ready` entry drops the last `TextureHandle`, which frees egui's texture;
        // `lookup` only hands out clones for the duration of a frame.
        if let Some(entry) = cache.entries.remove(&key) {
            cache.bytes -= entry.bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use zalor_model::{Account, ClientEvent, UserId};

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    /// A very long host keeps its end, which says whose it is, in the label and however
    /// narrow the place.
    #[test]
    fn a_long_host_is_cut_at_its_front() {
        let host = format!("{}.evil.example", "zalo.me.".repeat(12));
        let url = format!("https://{host}/a.jpg");
        let shown = shown_host(None, &url);
        assert!(shown.starts_with('\u{2026}') && shown.ends_with(".evil.example"));
        assert_eq!(shown.chars().count(), 60);
        assert_eq!(shown_host(Some("b.test"), &url), "b.test");

        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for width in [120.0, 200.0, 320.0] {
                let galley = host_label(
                    ui.painter(),
                    "widget.load_from",
                    &shown,
                    &egui::FontId::proportional(13.0),
                    egui::Color32::WHITE,
                    width,
                    2,
                );
                assert!(galley.rows.len() <= 2, "{width}");
                assert!(galley.job.text.ends_with(".example"), "{}", galley.job.text);
            }
        });
        out.textures_delta.clear();
    }

    /// A Zalo picture sent on to another site waits like one kept there, and the press asks
    /// for the redirect to be followed before the picture is asked for again.
    #[test]
    fn a_moved_picture_is_held_until_pressed() {
        use zalor_model::Command;
        let url = "https://f.zadn.vn/a.jpg";
        let ctx = Context::default();
        set_hold_foreign(&ctx, true);
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        assert!(state.request_media(url).is_some());
        state.apply(ClientEvent::MediaMoved {
            url: url.into(),
            host: "other.test".into(),
        });
        state.apply(ClientEvent::MediaFailed {
            url: url.into(),
            reason: String::new(),
        });
        assert!(after_frame(&ctx, &mut state).is_empty());
        assert!(held(&ctx, url));
        allow(&ctx, url);
        let commands = after_frame(&ctx, &mut state);
        assert_eq!(commands, [Command::FollowRedirect { url: url.into() }]);
        assert!(!held(&ctx, url));
        assert!(state.request_media(url).is_some());
    }

    #[test]
    fn large_pictures_are_scaled_down() {
        let image = decode(&png(2048, 512)).unwrap();
        assert_eq!(image.size, [512, 128]);
        assert_eq!(
            decode_max(&png(4096, 512), budget::full_side())
                .unwrap()
                .size,
            [2048, 256]
        );
        assert!(decode(b"not a picture").is_err());
    }

    #[test]
    fn a_sprite_sheet_keeps_its_frames_as_far_as_the_limits_allow() {
        let sheet = png(2880, 360);
        let size = |width, bytes| decode_sheet(&sheet, width, bytes).unwrap().size;
        assert_eq!(
            size(16_384, 8 << 20),
            [2880, 360],
            "not cut to a photo's 2048"
        );
        assert_eq!(size(1440, 8 << 20), [1440, 180]);
        assert_eq!(size(16_384, 1440 * 180 * 4), [1440, 180]);
    }

    /// A `Ready` entry with a fresh `w`x`h` texture, as if `collect` had just uploaded it.
    fn ready(ctx: &Context, name: &str, w: usize, h: usize, used: u64) -> (Entry, usize) {
        let image = ColorImage::filled([w, h], egui::Color32::RED);
        let texture = crate::texture::load(ctx, name, image, TextureOptions::LINEAR).unwrap();
        let bytes = texture_bytes(&texture);
        (Entry::Ready { texture, used }, bytes)
    }

    /// The cache stays under the byte cap by evicting the least recently used textures, and
    /// dropping them actually frees egui's textures (no other handle survives).
    #[test]
    fn byte_cap_evicts_least_recently_used_and_frees_textures() {
        let ctx = Context::default();
        // Nothing is from the frame just drawn.
        let mut cache = Cache {
            frame: 100,
            ..Cache::default()
        };
        let before = ctx.tex_manager().read().num_allocated();
        let (entry, per_texture) = ready(&ctx, "t0", 4, 4, 0);
        cache.insert(("u0".to_owned(), Size::Inline), entry);
        for i in 1..4u64 {
            let (entry, bytes) = ready(&ctx, &format!("t{i}"), 4, 4, i);
            assert_eq!(bytes, per_texture);
            cache.insert((format!("u{i}"), Size::Inline), entry);
        }
        assert_eq!(per_texture, 4 * 4 * 4);
        assert_eq!(cache.bytes, 4 * per_texture);
        assert_eq!(ctx.tex_manager().read().num_allocated(), before + 4);

        // Cap at two textures' worth: the two least recently used go.
        evict_to(&mut cache, 2 * per_texture, 100);
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.bytes, 2 * per_texture);
        assert_eq!(ctx.tex_manager().read().num_allocated(), before + 2);
        for i in [0, 1] {
            assert!(!cache.entries.contains_key(&(format!("u{i}"), Size::Inline)));
        }
        for i in [2, 3] {
            assert!(matches!(
                cache.entries.get(&(format!("u{i}"), Size::Inline)),
                Some(Entry::Ready { .. })
            ));
        }
    }

    /// The count ceiling still applies on its own, and replacing an entry keeps the byte total
    /// exact.
    #[test]
    fn count_cap_and_replacement_keep_accounting_exact() {
        let ctx = Context::default();
        // Nothing is from the frame just drawn.
        let mut cache = Cache {
            frame: 100,
            ..Cache::default()
        };
        for i in 0..3u64 {
            let (entry, _) = ready(&ctx, &format!("t{i}"), 4, 4, i);
            cache.insert((format!("u{i}"), Size::Inline), entry);
        }
        evict_to(&mut cache, usize::MAX, 2);
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.bytes, 2 * 4 * 4 * 4);

        // Replacing a key at a different size subtracts the old bytes first.
        let (entry, _) = ready(&ctx, "big", 8, 8, 9);
        cache.insert(("u2".to_owned(), Size::Inline), entry);
        assert_eq!(cache.bytes, 4 * 4 * 4 + 8 * 8 * 4);
    }

    /// The same URL at `Inline` and `Full` is two textures, each counted.
    /// However many large pictures are on screen, none is thrown out to be fetched again.
    #[test]
    fn pictures_of_the_frame_just_drawn_stay() {
        let ctx = Context::default();
        let mut cache = Cache {
            frame: 8,
            ..Cache::default()
        };
        for (i, used) in [(0, 1), (1, 7), (2, 7), (3, 8)] {
            let (entry, _) = ready(&ctx, &format!("t{i}"), 4, 4, used);
            cache.insert((format!("u{i}"), Size::Inline), entry);
        }
        evict_to(&mut cache, 1, 1);
        assert_eq!(cache.entries.len(), 3);
        assert!(!cache.entries.contains_key(&("u0".to_owned(), Size::Inline)));
    }

    #[test]
    fn inline_and_full_entries_are_counted_separately() {
        let ctx = Context::default();
        // Nothing is from the frame just drawn.
        let mut cache = Cache {
            frame: 100,
            ..Cache::default()
        };
        let url = "https://p.test/x.png".to_owned();
        let (inline, inline_bytes) = ready(&ctx, "inline", 4, 4, 0);
        let (full, full_bytes) = ready(&ctx, "full", 8, 8, 1);
        cache.insert((url.clone(), Size::Inline), inline);
        cache.insert((url.clone(), Size::Full), full);
        assert_eq!(cache.bytes, inline_bytes + full_bytes);
        assert_eq!(cache.entries.len(), 2);
        // Evicting the older inline picture leaves the full-size one.
        evict_to(&mut cache, full_bytes, 100);
        assert!(cache.entries.contains_key(&(url.clone(), Size::Full)));
        assert!(!cache.entries.contains_key(&(url, Size::Inline)));
        assert_eq!(cache.bytes, full_bytes);
    }

    fn signed_in() -> State {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        state
    }

    /// Runs frames until `f` returns `Some` (the decoder threads finish), at most 5 s.
    fn frames_until<T>(
        ctx: &Context,
        state: &mut State,
        mut f: impl FnMut(&Ui, &State) -> Option<T>,
    ) -> (Option<T>, Vec<Command>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut commands = Vec::new();
        loop {
            let mut got = None;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| got = f(ui, state));
            out.textures_delta.clear();
            commands.extend(after_frame(ctx, state));
            if got.is_some() || Instant::now() > deadline {
                return (got, commands);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A URL goes from wanted, to a fetch command, to a decoder thread, to a texture, and its
    /// bytes leave the model.
    #[test]
    fn a_code_in_a_viewed_photo_is_noticed() {
        let code = qrcode::QrCode::new("https://zalo.me/x").unwrap();
        let width = code.width();
        let colors = code.to_colors();
        let side = u32::try_from((width + 8) * 6).unwrap();
        let picture = image::GrayImage::from_fn(side, side, |x, y| {
            let cell = |v: u32| (v as usize / 6).checked_sub(4).filter(|c| *c < width);
            let dark = cell(x)
                .zip(cell(y))
                .is_some_and(|(x, y)| colors[y * width + x] == qrcode::Color::Dark);
            image::Luma([if dark { 0 } else { 255 }])
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let ctx = Context::default();
        crate::qr_scan::detect(&ctx, "u", bytes.get_ref());
        crate::qr_scan::detect(&ctx, "v", &png(16, 16));
        assert_eq!(crate::qr_scan::found(&ctx, "u"), ["https://zalo.me/x"]);
        assert!(crate::qr_scan::found(&ctx, "v").is_empty());
    }

    #[test]
    fn fetch_decode_and_release() {
        let mut state = signed_in();
        let ctx = Context::default();
        let url = "https://ava.test/me.png";
        let frame = |state: &mut State| {
            let mut got = None;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                got = texture(ui, state, url).map(|t| t.size());
            });
            out.textures_delta.clear();
            (got, after_frame(&ctx, state))
        };
        let (got, commands) = frame(&mut state);
        assert_eq!(got, None);
        assert_eq!(commands, vec![Command::FetchMedia { url: url.into() }]);
        // Pending: nothing new is asked for.
        assert_eq!(frame(&mut state), (None, vec![]));
        state.apply(ClientEvent::MediaLoaded {
            url: url.into(),
            bytes: png(8, 4),
        });
        let (got, commands) = frames_until(&ctx, &mut state, |ui, s| {
            texture(ui, s, url).map(|t| t.size())
        });
        assert_eq!(got, Some([8, 4]));
        assert_eq!(commands, Vec::<Command>::new());
        assert_eq!(state.media(url), None, "the bytes left the model");
        assert_eq!(frame(&mut state).0, Some([8, 4]), "served from the cache");
    }

    /// Bytes that are not a picture end as broken, without another fetch.
    #[test]
    fn broken_pictures_are_not_fetched_again() {
        let mut state = signed_in();
        let ctx = Context::default();
        let url = "https://p.test/x.jxl";
        let (_, commands) = frames_until(&ctx, &mut state, |ui, s| {
            texture(ui, s, url);
            Some(())
        });
        assert_eq!(commands, vec![Command::FetchMedia { url: url.into() }]);
        state.apply(ClientEvent::MediaLoaded {
            url: url.into(),
            bytes: vec![0xff, 0x0a, 1, 2],
        });
        let (broken, commands) = frames_until(&ctx, &mut state, |ui, s| {
            texture(ui, s, url);
            failed(ui.ctx(), s, url).then_some(())
        });
        assert_eq!(broken, Some(()));
        assert_eq!(commands, Vec::<Command>::new());
    }
}
