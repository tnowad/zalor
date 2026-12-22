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

/// The cameras the system lists, as `(index, name)`. A camera that shows several device nodes
/// (V4L2 often adds a metadata node) is listed once, at its first index.
pub fn list_cameras() -> Vec<(u32, String)> {
    let found = nokhwa::query(nokhwa::utils::ApiBackend::Auto).unwrap_or_default();
    let mut out: Vec<(u32, String)> = Vec::new();
    for info in found {
        let CameraIndex::Index(i) = info.index().clone() else {
            continue;
        };
        let name = info.human_name();
        if !out.iter().any(|(_, n)| *n == name) {
            out.push((i, name));
        }
    }
    out
}

/// The index of the camera called `want`; the default camera (index 0) when it is not plugged in
/// or no name was chosen.
pub fn index_of(want: Option<&str>, cameras: &[(u32, String)]) -> u32 {
    want.and_then(|w| cameras.iter().find(|(_, n)| n == w))
        .map_or(0, |(i, _)| *i)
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
                .as_chunks::<3>()
                .0
                .iter()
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

#[cfg(test)]
mod tests {
    use super::index_of;

    #[test]
    fn a_camera_is_found_by_name_and_a_missing_one_falls_back_to_the_default() {
        let cams = vec![(0, "Integrated".to_owned()), (2, "USB cam".to_owned())];
        assert_eq!(index_of(Some("USB cam"), &cams), 2);
        assert_eq!(index_of(Some("Gone"), &cams), 0);
        assert_eq!(index_of(None, &cams), 0);
    }
}
