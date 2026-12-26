//! The camera the scanner photographs with. The UI crate has no camera code of its own: the app
//! hands one in ([`set_still_camera`]), and without one the scanner offers files only.

use std::sync::{Arc, OnceLock};

use image::RgbaImage;

/// A camera that can be opened.
pub trait StillCamera: Send + Sync {
    /// Starts it. Frames arrive through the feed until it is dropped, which must release the
    /// camera.
    fn open(&self) -> Result<Box<dyn CameraFeed>, String>;
    /// The camera that looks away from the user, where the app can tell them apart: what
    /// reading a code wants.
    fn open_back(&self) -> Result<Box<dyn CameraFeed>, String> {
        self.open()
    }
}

/// An open camera.
pub trait CameraFeed: Send {
    /// The newest frame, if one arrived since the last call; an error ends the feed.
    fn frame(&mut self) -> Option<Result<RgbaImage, String>>;
    /// Whether there is a light to switch on. Known once pictures arrive.
    fn has_torch(&self) -> bool {
        false
    }
    fn set_torch(&mut self, _on: bool) {}
}

static CAMERA: OnceLock<Arc<dyn StillCamera>> = OnceLock::new();

/// Gives the scanner a camera. Called once by the app.
pub fn set_still_camera(camera: Arc<dyn StillCamera>) {
    let _ = CAMERA.set(camera);
}

pub(crate) fn still_camera() -> Option<Arc<dyn StillCamera>> {
    CAMERA.get().cloned()
}
