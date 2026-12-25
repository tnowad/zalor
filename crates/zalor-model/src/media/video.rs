//! The pictures of a video call, from the media threads to the UI.
//!
//! Video frames do not go through [`crate::ClientEvent`]: at 15-24 pictures a second they would
//! flood the model thread. Instead the media side [`VideoFeed::publish`]es the latest RGBA
//! picture of each source (already converted, off the UI thread), and the UI reads the latest one
//! when it draws ([`VideoFeed::latest`]), uploading it as a texture only when its generation
//! changed. Older pictures are simply replaced.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Whose picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoSource {
    /// The peer's camera (1-1 calls).
    Remote,
    /// Our camera or shared screen (the preview).
    Local,
    /// A member of a group call, by media UID.
    Member(u32),
}

/// One RGBA picture (4 bytes per pixel, rows top to bottom).
#[derive(Clone, PartialEq, Eq)]
pub struct VideoImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl VideoImage {
    /// `None` when `rgba` does not hold `width * height` pixels.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        (rgba.len() == width as usize * height as usize * 4 && width > 0 && height > 0).then(|| {
            Self {
                width,
                height,
                rgba: rgba.into(),
            }
        })
    }
}

impl std::fmt::Debug for VideoImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VideoImage({}x{})", self.width, self.height)
    }
}

/// The latest picture of one source and its generation.
#[derive(Default)]
struct Slot {
    image: Option<VideoImage>,
    /// Bumped on every change.
    generation: u64,
}

#[derive(Default)]
struct Slots(std::collections::HashMap<VideoSource, Slot>);

#[derive(Default)]
struct Inner {
    slots: Mutex<Slots>,
    notify: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Nobody can see the pictures (window closed, minimized, app locked).
    unseen: std::sync::atomic::AtomicBool,
}

/// The latest picture of each [`VideoSource`], shared by the media threads and the UI.
#[derive(Clone, Default)]
pub struct VideoFeed(Arc<Inner>);

impl std::fmt::Debug for VideoFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let mut d = f.debug_map();
        for (k, v) in &s.0 {
            d.entry(k, &v.image);
        }
        d.finish()
    }
}

impl VideoFeed {
    pub fn new() -> Self {
        Self::default()
    }

    /// Called after every change (the app wakes the UI with it). Only the first call counts.
    pub fn set_notify(&self, notify: impl Fn() + Send + Sync + 'static) {
        let _ = self.0.notify.set(Box::new(notify));
    }

    fn changed(&self) {
        if let Some(n) = self.0.notify.get() {
            n();
        }
    }

    /// Says whether anyone can see the pictures; while nobody can, none is decoded.
    pub fn set_unseen(&self, unseen: bool) {
        self.0.unseen.store(unseen, Ordering::Relaxed);
    }

    pub fn unseen(&self) -> bool {
        self.0.unseen.load(Ordering::Relaxed)
    }

    /// The newest picture of `source`; replaces the previous one.
    pub fn publish(&self, source: VideoSource, image: VideoImage) {
        {
            let mut s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = s.0.entry(source).or_default();
            slot.image = Some(image);
            slot.generation += 1;
        }
        self.changed();
    }

    /// Removes the picture of `source` (camera off, member gone, call over).
    pub fn clear(&self, source: VideoSource) {
        {
            let mut s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
            match s.0.get_mut(&source) {
                Some(slot) if slot.image.is_some() => {
                    slot.image = None;
                    slot.generation += 1;
                }
                _ => return,
            }
        }
        self.changed();
    }

    /// Removes every picture.
    pub fn clear_all(&self) {
        let sources: Vec<VideoSource> = {
            let s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
            s.0.keys().copied().collect()
        };
        for source in sources {
            self.clear(source);
        }
    }

    /// The generation of `source` (changes on every publish and clear) and its picture.
    pub fn latest(&self, source: VideoSource) -> (u64, Option<VideoImage>) {
        let s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
        s.0.get(&source)
            .map_or((0, None), |slot| (slot.generation, slot.image.clone()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn latest_picture_wins_and_wakes() {
        let feed = VideoFeed::new();
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        feed.set_notify(move || {
            w.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(feed.latest(VideoSource::Remote), (0, None));
        let img = |v| VideoImage::new(1, 1, vec![v; 4]).unwrap();
        feed.publish(VideoSource::Remote, img(1));
        feed.publish(VideoSource::Remote, img(2));
        let (generation, latest) = feed.latest(VideoSource::Remote);
        assert_eq!(generation, 2);
        assert_eq!(latest.unwrap().rgba[0], 2);
        assert_eq!(feed.latest(VideoSource::Local), (0, None));
        feed.clear_all();
        feed.clear_all();
        assert_eq!(feed.latest(VideoSource::Remote), (3, None));
        assert_eq!(woken.load(Ordering::Relaxed), 3);
        assert!(VideoImage::new(2, 2, vec![0; 4]).is_none());
    }
}
