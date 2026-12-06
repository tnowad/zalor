//! Camera capture through nokhwa (V4L2 on Linux, Media Foundation on Windows, `AVFoundation` on
//! macOS), on a thread of its own. Only built with the `camera` feature; nothing here runs in
//! tests.
//!
//! The camera is asked for the format closest to 640x480 at 30 fps. Frames arrive as YUYV, NV12,
//! MJPEG (decoded with `image`), RGB or grey, and leave as [`I420Frame`]s.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use nokhwa::Camera;
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{
    CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution,
};

use super::codec::VideoError;
use super::frame::I420Frame;

/// Which camera, and the size to ask it for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraChoice {
    /// Index in the system's camera list (0 is the default camera).
    pub index: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Default for CameraChoice {
    fn default() -> Self {
        Self {
            index: 0,
            width: 640,
            height: 480,
            fps: 30,
        }
    }
}

/// A running capture; dropping it stops the camera (and joins its thread).
pub struct CameraCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for CameraCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CameraCapture").finish_non_exhaustive()
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Converts one captured buffer.
pub fn to_i420(format: FrameFormat, width: u32, height: u32, data: &[u8]) -> Option<I420Frame> {
    match format {
        FrameFormat::YUYV => I420Frame::from_yuyv(width, height, data),
        FrameFormat::NV12 => I420Frame::from_nv12(width, height, data),
        FrameFormat::RAWRGB => I420Frame::from_rgb(width, height, data),
        FrameFormat::RAWBGR => {
            let rgb: Vec<u8> = data
                .chunks_exact(3)
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect();
            I420Frame::from_rgb(width, height, &rgb)
        }
        FrameFormat::GRAY => {
            let n = (width * height) as usize;
            let y = data
                .get(..n)?
                .iter()
                .map(|&l| 16 + (u16::from(l) * 219 / 255) as u8);
            let mut f = I420Frame::new(width, height);
            f.planes_mut().0.iter_mut().zip(y).for_each(|(d, s)| *d = s);
            Some(f)
        }
        FrameFormat::MJPEG => {
            let img = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg).ok()?;
            let rgb = img.to_rgb8();
            I420Frame::from_rgb(rgb.width(), rgb.height(), rgb.as_raw())
        }
    }
}

impl CameraCapture {
    /// Opens the camera and calls `on_frame` with every picture until dropped. `on_error` gets
    /// the reason when the camera cannot be opened or stops; the thread then ends.
    pub fn start(
        choice: &CameraChoice,
        mut on_frame: impl FnMut(I420Frame) + Send + 'static,
        on_error: impl Fn(VideoError) + Send + 'static,
    ) -> Result<Self, VideoError> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let choice = choice.clone();
        let thread = std::thread::Builder::new()
            .name("zalor-camera".into())
            .spawn(move || {
                let wanted = CameraFormat::new(
                    Resolution::new(choice.width, choice.height),
                    FrameFormat::YUYV,
                    choice.fps,
                );
                let request =
                    RequestedFormat::new::<RgbFormat>(RequestedFormatType::Closest(wanted));
                let mut camera = match Camera::new(CameraIndex::Index(choice.index), request)
                    .and_then(|mut c| c.open_stream().map(|()| c))
                {
                    Ok(c) => c,
                    Err(e) => {
                        on_error(VideoError::Camera(e.to_string()));
                        return;
                    }
                };
                let mut bad = 0u32;
                while !flag.load(Ordering::Relaxed) {
                    let buffer = match camera.frame() {
                        Ok(b) => b,
                        Err(e) => {
                            on_error(VideoError::Camera(e.to_string()));
                            break;
                        }
                    };
                    let res = buffer.resolution();
                    if let Some(f) = to_i420(
                        buffer.source_frame_format(),
                        res.width(),
                        res.height(),
                        buffer.buffer(),
                    ) {
                        bad = 0;
                        on_frame(f);
                    } else {
                        bad += 1;
                        if bad == 30 {
                            on_error(VideoError::Camera(format!(
                                "cannot read {} frames",
                                buffer.source_frame_format()
                            )));
                        }
                    }
                }
                let _ = camera.stop_stream();
            })
            .map_err(|e| VideoError::Camera(e.to_string()))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}
