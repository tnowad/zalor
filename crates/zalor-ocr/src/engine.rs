//! The engine interface, the choice of engine and the limits every run has.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use image::{GrayImage, imageops};

use crate::page::Page;

/// What an engine is and can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// "Tesseract", "Windows", "Apple Vision".
    pub name: &'static str,
    /// Whether it reads Vietnamese with its marks. Without this the marks are lost or wrong,
    /// and the app says so.
    pub vietnamese: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    TimedOut,
    /// The picture is over [`Limits::max_input_pixels`] or has no pixels.
    BadPicture,
    /// The engine did not start or did not finish. The text names no picture content.
    Engine(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::TimedOut => f.write_str("timed out"),
            Self::BadPicture => f.write_str("the picture cannot be read"),
            Self::Engine(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Error {}

/// Says stop to a run; clones share it.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Runs that were given up and have not ended. More than these and no new one starts.
#[cfg(any(test, target_os = "macos", windows))]
const MOST_STUCK: usize = 2;

/// Runs `work`, which cannot be interrupted, on a thread of its own, and stops waiting for it
/// at `deadline` or when `cancel` says so.
#[cfg(any(test, target_os = "macos", windows))]
pub(crate) fn run_apart(
    cancel: &Cancel,
    deadline: Instant,
    work: impl FnOnce() -> Result<Page, Error> + Send + 'static,
) -> Result<Page, Error> {
    static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    // Counted down also when `work` panics, or when no thread takes it.
    struct Running;
    impl Drop for Running {
        fn drop(&mut self) {
            RUNNING.fetch_sub(1, Ordering::SeqCst);
        }
    }
    if RUNNING.fetch_add(1, Ordering::SeqCst) > MOST_STUCK {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        return Err(Error::Engine(
            "the system's recognition does not answer".into(),
        ));
    }
    let running = Running;
    let (send, done) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("zalor-ocr".into())
        .spawn(move || {
            let result = {
                let _running = running;
                work()
            };
            drop(send.send(result));
        })
        .map_err(|_| Error::Engine("no thread to read on".into()))?;
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        match done.recv_timeout(Duration::from_millis(20)) {
            Ok(result) => return result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Err(Error::TimedOut),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Engine("the recognition stopped".into()));
            }
        }
    }
}

/// How large a picture and how long a run may be.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Larger pictures are refused.
    pub max_input_pixels: u64,
    /// Larger ones are scaled down to this side before recognition.
    pub max_side: u32,
    /// And to this many pixels.
    pub max_pixels: u64,
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_pixels: 64_000_000,
            max_side: 6_000,
            max_pixels: 9_000_000,
            timeout: Duration::from_secs(45),
        }
    }
}

/// A picture as an engine takes it: greyscale, already within the limits.
pub struct Picture {
    pub grey: GrayImage,
}

pub trait Engine: Send + Sync {
    fn info(&self) -> Info;

    /// Reads `picture`. Blocks until done, `cancel` or `deadline`; never on the UI thread.
    fn read(&self, picture: &Picture, cancel: &Cancel, deadline: Instant) -> Result<Page, Error>;
}

/// The size a picture is recognised at: small ones are doubled (engines want letters some 20
/// pixels tall), large ones brought within the limits.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "picture sizes are small"
)]
fn working_size(w: u32, h: u32, limits: &Limits) -> (u32, u32) {
    let long = f64::from(w.max(h));
    let mut scale: f64 = if long < 1_600.0 { 2.0 } else { 1.0 };
    let pixels = f64::from(w) * f64::from(h);
    scale = scale
        .min(f64::from(limits.max_side) / long)
        .min((limits.max_pixels as f64 / pixels).sqrt());
    let side = |s: u32| ((f64::from(s) * scale) as u32).max(1);
    (side(w), side(h))
}

/// Reads the text in the RGBA pixels of a `width` x `height` picture with `engine`, within
/// `limits`. Transparent parts count as white.
pub fn recognise(
    engine: &dyn Engine,
    rgba: &[u8],
    width: u32,
    height: u32,
    limits: &Limits,
    cancel: &Cancel,
) -> Result<Page, Error> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > limits.max_input_pixels || rgba.len() as u64 != pixels * 4 {
        return Err(Error::BadPicture);
    }
    let deadline = Instant::now() + limits.timeout;
    let grey: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let luma =
                (u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000;
            let a = u32::from(p[3]);
            u8::try_from((luma * a + 255 * (255 - a)) / 255).unwrap_or(u8::MAX)
        })
        .collect();
    let mut grey = GrayImage::from_raw(width, height, grey).ok_or(Error::BadPicture)?;
    let (w, h) = working_size(width, height, limits);
    if (w, h) != (width, height) {
        grey = imageops::resize(&grey, w, h, imageops::FilterType::Triangle);
    }
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    engine.read(&Picture { grey }, cancel, deadline)
}

/// The engine of this system, or `None`: then the app shows nothing of this. An installed
/// Tesseract with Vietnamese comes first, then the system's own engine, then any Tesseract.
/// Takes a moment (it runs programs and asks the system): not on the UI thread.
pub fn detect() -> Option<Arc<dyn Engine>> {
    #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
    {
        None
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    {
        let tesseract = crate::tesseract::Tesseract::find();
        if let Some(t) = &tesseract
            && t.info().vietnamese
        {
            return tesseract.map(|t| Arc::new(t) as Arc<dyn Engine>);
        }
        if let Some(system) = system_engine() {
            return Some(system);
        }
        tesseract.map(|t| Arc::new(t) as Arc<dyn Engine>)
    }
}

/// The operating system's own engine (Apple Vision, Windows), whatever else is installed.
/// `None` elsewhere, and where the system has no language for it.
pub fn system_engine() -> Option<Arc<dyn Engine>> {
    #[cfg(target_os = "macos")]
    if let Some(apple) = crate::apple::Vision::find() {
        return Some(Arc::new(apple));
    }
    #[cfg(windows)]
    if let Some(windows) = crate::windows_ocr::Windows::find() {
        return Some(Arc::new(windows));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;

    impl Engine for Echo {
        fn info(&self) -> Info {
            Info {
                name: "echo",
                vietnamese: true,
            }
        }

        fn read(&self, p: &Picture, _: &Cancel, _: Instant) -> Result<Page, Error> {
            Err(Error::Engine(format!(
                "{}x{} {}",
                p.grey.width(),
                p.grey.height(),
                p.grey.get_pixel(0, 0).0[0]
            )))
        }
    }

    fn run(w: u32, h: u32, cancel: &Cancel) -> Error {
        let rgba = vec![0; w as usize * h as usize * 4];
        recognise(&Echo, &rgba, w, h, &Limits::default(), cancel).unwrap_err()
    }

    #[test]
    fn a_recognition_that_hangs_is_given_up() {
        let go = Cancel::default();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let soon = Instant::now() + Duration::from_millis(50);
        let got = run_apart(&go, soon, move || {
            let _ = held.recv();
            Ok(Page::default())
        });
        assert_eq!(got, Err(Error::TimedOut));
        drop(release);
        let later = Instant::now() + Duration::from_secs(20);
        // One that panics is not counted as stuck.
        for _ in 0..=MOST_STUCK + 1 {
            let got = run_apart(&go, later, || panic!("made up"));
            assert_eq!(got, Err(Error::Engine("the recognition stopped".into())));
        }
        assert_eq!(
            run_apart(&go, later, || Ok(Page::default())),
            Ok(Page::default())
        );
    }

    #[test]
    fn small_pictures_are_doubled_and_large_ones_shrunk() {
        let go = Cancel::default();
        // Clear pixels read as white.
        assert_eq!(run(100, 50, &go), Error::Engine("200x100 255".into()));
        assert_eq!(run(2000, 1000, &go), Error::Engine("2000x1000 255".into()));
        assert_eq!(run(4000, 4000, &go), Error::Engine("3000x3000 255".into()));
        assert_eq!(run(8000, 1000, &go), Error::Engine("6000x750 255".into()));
    }

    #[test]
    fn bad_pictures_and_cancelled_runs_do_not_reach_the_engine() {
        let go = Cancel::default();
        let limits = Limits::default();
        for (bytes, w, h) in [(0, 0, 0), (4, 2, 2), (16, 100_000, 100_000)] {
            let got = recognise(&Echo, &vec![0; bytes], w, h, &limits, &go);
            assert_eq!(got, Err(Error::BadPicture));
        }
        go.cancel();
        assert_eq!(run(10, 10, &go), Error::Cancelled);
    }
}
