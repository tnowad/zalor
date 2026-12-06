//! Pictures from the network (avatars, image thumbnails, stickers) as egui textures.
//!
//! The UI does no network I/O (docs/ui-reference.md §5 step 10). Drawing code asks
//! [`texture`] for a URL; if the model has no bytes for it yet, the URL is noted, and after the
//! frame [`after_frame`] turns the noted URLs into [`zalor_model::Command::FetchMedia`]. When the
//! bytes arrive ([`zalor_model::ClientEvent::MediaLoaded`]), the next [`texture`] hands them to a
//! decoder thread (a few at a time) and notes the URL so [`after_frame`] drops the bytes from the
//! model. Decoding a large JPEG takes tens of milliseconds, so it never runs on the UI thread; the
//! decoder wakes the UI when it is done and the next [`texture`] uploads the result. Textures are
//! kept in a bounded least-recently-used cache in the egui context.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use egui::{ColorImage, Context, Id, TextureHandle, TextureOptions, Ui};
use zalor_model::{Command, Media, State};

/// Textures kept at most; the least recently used go first.
const MAX_TEXTURES: usize = 300;
/// Pictures being decoded at once, each on its own short-lived thread.
const MAX_DECODING: usize = 2;
/// Pictures are scaled down to fit this many pixels on their longer side.
const MAX_SIDE: u32 = 1024;

enum Entry {
    Ready {
        texture: TextureHandle,
        used: u64,
    },
    /// The bytes were not a picture `image` can decode.
    Broken,
}

/// Decoded pictures waiting for upload, filled by the decoder threads.
type Done = Arc<Mutex<Vec<(String, Result<ColorImage, String>)>>>;

#[derive(Default)]
struct Cache {
    entries: HashMap<String, Entry>,
    frame: u64,
    /// URLs on a decoder thread.
    decoding: HashSet<String>,
    done: Done,
    /// URLs to fetch.
    wanted: Vec<String>,
    /// URLs whose bytes were decoded and can leave the model.
    taken: Vec<String>,
}

type Shared = Arc<Mutex<Cache>>;

fn shared(ctx: &Context) -> Shared {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Shared>(Id::unique("zalor-media"))
            .clone()
    })
}

/// Decodes `bytes` into an image no larger than [`MAX_SIDE`].
pub fn decode(bytes: &[u8]) -> Result<ColorImage, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let image = if image.width() > MAX_SIDE || image.height() > MAX_SIDE {
        image.thumbnail(MAX_SIDE, MAX_SIDE)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// The texture for `url`, if it is loaded. Otherwise notes that it is wanted, or starts decoding
/// it once the model has its bytes.
pub fn texture(ui: &Ui, state: &State, url: &str) -> Option<TextureHandle> {
    if url.is_empty() {
        return None;
    }
    let shared = shared(ui.ctx());
    let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    upload_decoded(ui.ctx(), &mut cache);
    let frame = cache.frame;
    match cache.entries.get_mut(url) {
        Some(Entry::Ready { texture, used }) => {
            *used = frame;
            return Some(texture.clone());
        }
        Some(Entry::Broken) => return None,
        None => {}
    }
    if cache.decoding.contains(url) {
        return None;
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
            // A finishing decode wakes the UI, and that frame starts the next one.
            if cache.decoding.len() < MAX_DECODING {
                cache.decoding.insert(url.to_owned());
                cache.taken.push(url.to_owned());
                spawn_decode(ui.ctx(), &cache.done, url.to_owned(), bytes.clone());
            }
            None
        }
    }
}

/// Decodes `bytes` on a thread of its own, then wakes the UI.
fn spawn_decode(ctx: &Context, done: &Done, url: String, bytes: Arc<[u8]>) {
    let job = {
        let (ctx, done) = (ctx.clone(), done.clone());
        move |url: String| {
            let image = decode(&bytes);
            done.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((url, image));
            ctx.request_repaint();
        }
    };
    let spawned = std::thread::Builder::new()
        .name("zalor-decode".into())
        .spawn({
            let job = job.clone();
            let url = url.clone();
            move || job(url)
        });
    if let Err(e) = spawned {
        log::warn!("cannot start a decoder thread ({e}); decoding on the UI thread");
        job(url);
    }
}

/// Uploads what the decoder threads finished.
fn upload_decoded(ctx: &Context, cache: &mut Cache) {
    let done = std::mem::take(&mut *cache.done.lock().unwrap_or_else(PoisonError::into_inner));
    let frame = cache.frame;
    for (url, image) in done {
        cache.decoding.remove(&url);
        let entry = match image {
            Ok(image) => Entry::Ready {
                texture: ctx.load_texture(format!("media:{url}"), image, TextureOptions::LINEAR),
                used: frame,
            },
            Err(e) => {
                log::debug!("cannot decode {url}: {e}");
                Entry::Broken
            }
        };
        cache.entries.insert(url, entry);
    }
}

/// Call after drawing a frame: returns the fetch commands for the pictures the frame wanted,
/// drops decoded bytes from the model and evicts old textures.
pub fn after_frame(ctx: &Context, state: &mut State) -> Vec<Command> {
    let shared = shared(ctx);
    let mut cache = shared.lock().unwrap_or_else(PoisonError::into_inner);
    let commands = cache
        .wanted
        .drain(..)
        .filter_map(|url| state.request_media(&url))
        .collect();
    for url in cache.taken.drain(..) {
        state.take_media(&url);
    }
    cache.frame += 1;
    if cache.entries.len() > MAX_TEXTURES {
        let mut ready: Vec<(u64, String)> = cache
            .entries
            .iter()
            .filter_map(|(url, e)| match e {
                Entry::Ready { used, .. } => Some((*used, url.clone())),
                Entry::Broken => None,
            })
            .collect();
        ready.sort_unstable();
        let excess = cache.entries.len() - MAX_TEXTURES;
        for (_, url) in ready.into_iter().take(excess) {
            cache.entries.remove(&url);
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, UserId};

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn large_pictures_are_scaled_down() {
        let image = decode(&png(2048, 512)).unwrap();
        assert_eq!(image.size, [1024, 256]);
        assert!(decode(b"not a picture").is_err());
    }

    /// A URL goes from wanted, to a fetch command, to a texture, and its bytes leave the model.
    #[test]
    fn fetch_decode_and_release() {
        let mut state = State::new();
        state.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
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
        // The first frame hands the bytes to a decoder thread; a later one uploads the result.
        let (got, commands) = frame(&mut state);
        assert_eq!(got, None);
        assert!(commands.is_empty());
        assert_eq!(state.media(url), None, "the bytes left the model");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let got = loop {
            let (got, commands) = frame(&mut state);
            assert!(
                commands.is_empty(),
                "decoding pictures are not fetched again"
            );
            if got.is_some() || std::time::Instant::now() > deadline {
                break got;
            }
            std::thread::yield_now();
        };
        assert_eq!(got, Some([8, 4]));
        assert_eq!(frame(&mut state).0, Some([8, 4]), "served from the cache");
    }
}
