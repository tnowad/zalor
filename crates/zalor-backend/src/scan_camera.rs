//! The camera of the document scanner and of "Move to another device": the one picked in
//! Settings > Calls, opened only while its picture is shown.

use std::sync::{Arc, Mutex, PoisonError};

use crate::video::{CameraIo as _, CaptureGuard, SystemCamera};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use zalor_ui::attach::scan::{CameraFeed, StillCamera};

type Latest = Arc<Mutex<Option<image::RgbaImage>>>;

/// Says why the camera may not be opened yet (Android's permission).
type Gate = fn() -> Result<(), String>;

struct Camera(Gate);

struct Feed {
    latest: Latest,
    errors: UnboundedReceiver<String>,
    /// Stops the camera when the feed is dropped.
    _capture: Box<dyn CaptureGuard>,
}

impl StillCamera for Camera {
    fn open(&self) -> Result<Box<dyn CameraFeed>, String> {
        (self.0)()?;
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
            let refused = error == crate::platform_media::CAMERA_DENIED;
            return Some(Err(if refused {
                zalor_ui::i18n::t("sec_fp.camera_denied").to_owned()
            } else {
                error
            }));
        }
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .map(Ok)
    }
}

/// Offers the scanner the system's camera.
pub fn register(gate: fn() -> Result<(), String>) {
    zalor_ui::attach::scan::set_still_camera(Arc::new(Camera(gate)));
}
