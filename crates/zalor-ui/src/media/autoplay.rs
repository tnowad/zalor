//! Videos in the chat that play by themselves, without sound (Settings, off by default). Only
//! videos on screen, only those already on the device, or small and of a kind the download
//! settings fetch by themselves ("Videos too", off by default), at most [`MAX_PLAYING`] decoders at once, and none while the window
//! is not in front, a dialog, a viewer or a call is over the chat, or the system asks to save
//! power or data ([`set_autoplay_restriction`]).
//!
//! The message log calls [`tile`] for each video it paints; [`sweep`], once a frame after the
//! log, starts and stops the players to match.

use std::cell::RefCell;
use std::sync::OnceLock;

use egui::{Rect, TextureId, Ui};

/// How many videos play at once.
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_PLAYING: usize = 2;
/// A video larger than this is not fetched just to play by itself.
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_FETCH: u64 = 5 * 1024 * 1024;

static RESTRICTED: OnceLock<fn() -> bool> = OnceLock::new();

/// Tells the player when to hold back: `restricted` returns `true` on a battery saver or a
/// metered connection. Called once by the app; without it, neither is known.
pub fn set_autoplay_restriction(restricted: fn() -> bool) {
    let _ = RESTRICTED.set(restricted);
}

/// Whether background work should hold back: a battery saver or a metered connection.
pub(crate) fn restricted() -> bool {
    RESTRICTED.get().is_some_and(|f| f())
}

/// A video the log painted in this frame.
#[derive(Clone, PartialEq, Eq)]
struct Wanted {
    url: String,
    size: u64,
}

thread_local! {
    static WANTED: RefCell<Vec<Wanted>> = const { RefCell::new(Vec::new()) };
}

/// The log painted the video at `url` (`size` bytes, 0 unknown) in `rect`: remembers that it is
/// on screen, and returns its moving picture if it is playing.
pub(crate) fn tile(ui: &Ui, url: &str, size: u64, rect: Rect) -> Option<TextureId> {
    if !crate::chat_prefs::get(ui.ctx()).autoplay_videos || crate::look::reduced_motion(ui.ctx()) {
        return None;
    }
    // At least half of it must show.
    let shown = rect.intersect(ui.clip_rect());
    if !ui.is_visible() || shown.height() < rect.height() / 2.0 || shown.width() <= 0.0 {
        return None;
    }
    // A video from another site is fetched when it is pressed, not by being on screen.
    if super::held(ui.ctx(), url) {
        return None;
    }
    WANTED.with(|w| {
        w.borrow_mut().push(Wanted {
            url: url.to_owned(),
            size,
        });
    });
    player::picture(url)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use player::sweep;

/// For a surface, which starts no players: lets go of what [`tile`] noted on this thread.
pub(crate) fn discard_wanted() {
    WANTED.with(|w| w.borrow_mut().clear());
}

#[cfg(target_arch = "wasm32")]
mod player {
    pub(super) fn picture(_url: &str) -> Option<egui::TextureId> {
        super::WANTED.with(|w| w.borrow_mut().clear());
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod player {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};
    use zalor_model::storage::FilePrefs;
    use zalor_model::{AttachmentKind, Command, State, VideoLoad};
    use zalor_video::{Opening, VideoPlayer};

    use super::{MAX_FETCH, MAX_PLAYING, RESTRICTED, WANTED, Wanted};

    /// Videos fetched for autoplay that are kept on disk for another look.
    const KEPT: usize = 6;

    struct Slot {
        url: String,
        /// The file's header being read, before the player.
        opening: Option<Opening>,
        /// `None` while it is read, and once it could not be opened: not tried again while it
        /// stays on screen.
        player: Option<VideoPlayer>,
        texture: Option<TextureHandle>,
        generation: u64,
    }

    #[derive(Default)]
    pub(super) struct Autoplay {
        slots: Vec<Slot>,
        /// The videos this module asked the client to fetch, oldest first.
        fetched: VecDeque<String>,
    }

    thread_local! {
        pub(super) static PLAYING: RefCell<Autoplay> = RefCell::new(Autoplay::default());
    }

    pub(super) fn picture(url: &str) -> Option<TextureId> {
        PLAYING.with(|p| {
            p.borrow()
                .slots
                .iter()
                .find(|s| s.url == url)
                .and_then(|s| s.texture.as_ref().map(TextureHandle::id))
        })
    }

    /// Starts and stops players to match what the log showed this frame. Returns the downloads
    /// to ask for.
    pub(crate) fn sweep(
        ctx: &Context,
        state: &mut State,
        downloads: Option<&FilePrefs>,
    ) -> Vec<Command> {
        let wanted = WANTED.with(|w| std::mem::take(&mut *w.borrow_mut()));
        PLAYING.with(|p| p.borrow_mut().sweep(ctx, state, wanted, downloads))
    }

    impl Autoplay {
        fn sweep(
            &mut self,
            ctx: &Context,
            state: &mut State,
            wanted: Vec<Wanted>,
            downloads: Option<&FilePrefs>,
        ) -> Vec<Command> {
            let off = !crate::chat_prefs::get(ctx).autoplay_videos
                || crate::look::reduced_motion(ctx)
                || RESTRICTED.get().is_some_and(|f| f())
                || state.account().is_none();
            if off {
                self.slots.clear();
                while let Some(url) = self.fetched.pop_front() {
                    drop_file(state, &url);
                }
                return Vec::new();
            }
            let behind = ctx.input(|i| i.viewport().focused == Some(false));
            let covered = crate::video_viewer::is_open()
                || crate::image_viewer::is_open(ctx)
                || ctx.memory(egui::Memory::top_modal_layer).is_some()
                || state.call().is_some();
            if behind || covered {
                self.slots.clear();
                return Vec::new();
            }
            // The log paints from the top: the lowest (newest) videos are preferred.
            let mut chosen: Vec<Wanted> = Vec::new();
            for w in wanted.into_iter().rev() {
                if chosen.len() < MAX_PLAYING && !chosen.iter().any(|c| c.url == w.url) {
                    chosen.push(w);
                }
            }
            self.slots.retain(|s| chosen.iter().any(|c| c.url == s.url));
            let mut commands = Vec::new();
            for w in &chosen {
                if !self.slots.iter().any(|s| s.url == w.url) {
                    self.start(ctx, state, w, downloads, &mut commands);
                }
            }
            for slot in &mut self.slots {
                advance(ctx, slot);
            }
            self.trim(state);
            commands
        }

        fn start(
            &mut self,
            ctx: &Context,
            state: &mut State,
            w: &Wanted,
            downloads: Option<&FilePrefs>,
            commands: &mut Vec<Command>,
        ) {
            let on_disk = |p: &str| Path::new(p).is_file().then(|| PathBuf::from(p));
            let path = state.downloaded_path(&w.url).and_then(on_disk).or_else(|| {
                match state.video(&w.url) {
                    Some(VideoLoad::Ready(p)) => on_disk(p),
                    _ => None,
                }
            });
            let Some(path) = path else {
                // A failed one is left to the full player, which the user asks.
                if downloads.is_some_and(|d| may_fetch(d, w.size))
                    && state.video(&w.url).is_none()
                    && let Some(command) = state.request_video(&w.url)
                {
                    self.fetched.retain(|u| u != &w.url);
                    self.fetched.push_back(w.url.clone());
                    commands.push(command);
                }
                return;
            };
            let waker = ctx.clone();
            let opening = Opening::start(&path, Arc::new(move || waker.request_repaint()));
            self.slots.push(Slot {
                url: w.url.clone(),
                opening: Some(opening),
                player: None,
                texture: None,
                generation: 0,
            });
        }

        /// Deletes the oldest fetched videos beyond [`KEPT`] that are not playing.
        fn trim(&mut self, state: &mut State) {
            let mut extra = self.fetched.len().saturating_sub(KEPT);
            self.fetched.retain(|url| {
                let drop = extra > 0 && !self.slots.iter().any(|s| &s.url == url);
                if drop {
                    extra -= 1;
                    drop_file(state, url);
                }
                !drop
            });
        }
    }

    /// Whether the download settings let a video of `size` bytes be fetched unasked.
    fn may_fetch(downloads: &FilePrefs, size: u64) -> bool {
        let video = AttachmentKind::Video {
            width: 0,
            height: 0,
        };
        size <= MAX_FETCH && downloads.should_auto_download(&video, "", size)
    }

    fn drop_file(state: &mut State, url: &str) {
        if let Some(path) = state.forget_video(url) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Uploads the newest picture and starts again at the end.
    fn advance(ctx: &Context, slot: &mut Slot) {
        if let Some(opening) = &mut slot.opening {
            let Some(clip) = opening.take() else {
                ctx.request_repaint_after(Duration::from_millis(30));
                return;
            };
            slot.opening = None;
            let waker = ctx.clone();
            slot.player = clip
                .and_then(|c| {
                    VideoPlayer::from_clip_silent(c, Arc::new(move || waker.request_repaint()))
                })
                .inspect_err(|e| log::debug!("video autoplay: {e}"))
                .ok()
                .map(|mut player| {
                    player.play();
                    player
                });
        }
        let Some(player) = &mut slot.player else {
            return;
        };
        player.poll();
        if player.ended() {
            player.play();
        }
        if player.generation() == slot.generation {
            return;
        }
        let Some(frame) = player.frame() else {
            return;
        };
        slot.generation = frame.generation;
        let size = [frame.width as usize, frame.height as usize];
        if frame.rgba.len() != size[0] * size[1] * 4 {
            return;
        }
        let image = ColorImage::from_rgba_unmultiplied(size, &frame.rgba);
        match &mut slot.texture {
            Some(h) if h.size() == image.size => h.set(image, TextureOptions::LINEAR),
            _ => {
                slot.texture =
                    crate::texture::load(ctx, "video-autoplay", image, TextureOptions::LINEAR);
            }
        }
    }

    /// How many videos have a decoder, and how many were fetched.
    #[cfg(test)]
    pub(crate) fn counts() -> (usize, usize) {
        PLAYING.with(|p| {
            let p = p.borrow();
            (
                p.slots.iter().filter(|s| s.player.is_some()).count(),
                p.fetched.len(),
            )
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use player::counts;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
