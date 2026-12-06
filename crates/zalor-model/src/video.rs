//! The pictures of a video call, from the media threads to the UI.
//!
//! Video frames do not go through [`crate::ClientEvent`]: at 15-24 pictures a second they would
//! flood the model thread. Instead the media side [`VideoFeed::publish`]es the latest RGBA
//! picture of each source (already converted, off the UI thread), and the UI reads the latest one
//! when it draws ([`VideoFeed::latest`]), uploading it as a texture only when its generation
//! changed. Older pictures are simply replaced.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Whose picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoSource {
    /// The peer's camera.
    Remote,
    /// Our camera (the preview).
    Local,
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

#[derive(Default)]
struct Slots {
    remote: Option<VideoImage>,
    local: Option<VideoImage>,
    /// Bumped on every change, per slot.
    remote_gen: u64,
    local_gen: u64,
}

#[derive(Default)]
struct Inner {
    slots: Mutex<Slots>,
    notify: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

/// The latest picture of each [`VideoSource`], shared by the media threads and the UI.
#[derive(Clone, Default)]
pub struct VideoFeed(Arc<Inner>);

impl std::fmt::Debug for VideoFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("VideoFeed")
            .field("remote", &s.remote)
            .field("local", &s.local)
            .finish()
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

    /// The newest picture of `source`; replaces the previous one.
    pub fn publish(&self, source: VideoSource, image: VideoImage) {
        {
            let mut s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
            match source {
                VideoSource::Remote => {
                    s.remote = Some(image);
                    s.remote_gen += 1;
                }
                VideoSource::Local => {
                    s.local = Some(image);
                    s.local_gen += 1;
                }
            }
        }
        self.changed();
    }

    /// Removes the picture of `source` (camera off, call over).
    pub fn clear(&self, source: VideoSource) {
        {
            let mut s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
            match source {
                VideoSource::Remote if s.remote.is_some() => {
                    s.remote = None;
                    s.remote_gen += 1;
                }
                VideoSource::Local if s.local.is_some() => {
                    s.local = None;
                    s.local_gen += 1;
                }
                _ => return,
            }
        }
        self.changed();
    }

    /// Removes both pictures.
    pub fn clear_all(&self) {
        self.clear(VideoSource::Remote);
        self.clear(VideoSource::Local);
    }

    /// The generation of `source` (changes on every publish and clear) and its picture.
    pub fn latest(&self, source: VideoSource) -> (u64, Option<VideoImage>) {
        let s = self.0.slots.lock().unwrap_or_else(PoisonError::into_inner);
        match source {
            VideoSource::Remote => (s.remote_gen, s.remote.clone()),
            VideoSource::Local => (s.local_gen, s.local.clone()),
        }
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
