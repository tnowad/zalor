//! The document scanner's camera: the one picked in Settings > Calls, opened only while the
//! scanner shows its picture.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use zalor_backend::video::{CameraIo as _, CaptureGuard, SystemCamera};
use zalor_ui::attach::scan::{CameraFeed, StillCamera};

type Latest = Arc<Mutex<Option<image::RgbaImage>>>;

struct Camera;

struct Feed {
    latest: Latest,
    errors: UnboundedReceiver<String>,
    /// Stops the camera when the feed is dropped.
    _capture: Box<dyn CaptureGuard>,
}

impl StillCamera for Camera {
    fn open(&self) -> Result<Box<dyn CameraFeed>, String> {
        if zalor_ui::desktop_facts::in_flatpak() {
            return Err(zalor_ui::i18n::t("sec_fp.camera").to_owned());
        }
        let latest = Latest::default();
        let slot = latest.clone();
        let (tx, errors) = unbounded_channel();
        let capture = SystemCamera.start(
            Box::new(move |frame| {
                let rgba = frame.to_rgba();
                *slot.lock().unwrap_or_else(PoisonError::into_inner) =
                    image::RgbaImage::from_raw(rgba.width, rgba.height, rgba.pixels);
            }),
            tx,
        );
        Ok(Box::new(Feed {
            latest,
            errors,
            _capture: capture,
        }))
    }
}

impl CameraFeed for Feed {
    fn frame(&mut self) -> Option<Result<image::RgbaImage, String>> {
        if let Ok(error) = self.errors.try_recv() {
            return Some(Err(error));
        }
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .map(Ok)
    }
}

/// Offers the scanner the system's camera.
pub(crate) fn register() {
    zalor_ui::attach::scan::set_still_camera(Arc::new(Camera));
}
