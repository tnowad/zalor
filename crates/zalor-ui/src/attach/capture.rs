//! Screen capture for the screenshot tool.
//!
//! Zalo PC drives a native helper (`ZaloCap`, Windows and macOS only) that captures, lets the user
//! select a region and puts the result on the clipboard, which the app then sends as
//! `screenshot.png` (`docs/re/attachments.md` §7). zalor captures the whole desktop with `xcap`
//! (X11; Windows; macOS), then shows its own region selection (the crop dialog in
//! `attach/dialogs.rs`). On Wayland it asks the xdg-desktop-portal instead: the portal returns the
//! whole desktop, whereas xcap crops that same image at each monitor's absolute layout position,
//! which lands outside it whenever the layout's origin is not `(0, 0)` (a laptop panel below a
//! disconnected HDMI output, a monitor placed to the left) and fails with an empty monitor.

use std::io::Cursor;

use image::RgbaImage;

use crate::i18n::t;

/// Takes a picture of the screen. Called on a background thread.
pub trait ScreenCapture: Send + Sync {
    fn capture(&self) -> Result<RgbaImage, String>;
    /// Whether there is a screen to capture; where not, the screenshot actions are not offered.
    fn available(&self) -> bool {
        true
    }
}

/// All monitors through `xcap`, stitched at their desktop positions.
#[cfg(all(
    feature = "screenshot",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
#[derive(Debug, Default, Clone, Copy)]
pub struct XcapCapture;

#[cfg(all(
    feature = "screenshot",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
impl ScreenCapture for XcapCapture {
    fn capture(&self) -> Result<RgbaImage, String> {
        // Wayland first: the portal already returns the whole desktop, so its image needs no
        // per-monitor cropping (see the module docs). Fall back to xcap if it is unavailable.
        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            && let Ok(img) = portal_capture().and_then(non_empty)
        {
            return Ok(img);
        }

        let monitors = xcap::Monitor::all().map_err(|e| e.to_string())?;
        let mut shots = Vec::new();
        let mut last_err = None;
        for m in monitors {
            let pos = (m.x().unwrap_or(0), m.y().unwrap_or(0));
            match m.capture_image() {
                Ok(img) if img.width() > 0 && img.height() > 0 => shots.push((pos, img)),
                Ok(_) => last_err = Some("a monitor returned an empty image".into()),
                Err(e) => last_err = Some(e.to_string()),
            }
        }
        if shots.is_empty() {
            return Err(last_err.unwrap_or_else(|| "no monitor to capture".into()));
        }
        non_empty(stitch(shots))
    }
}

/// The whole desktop from the xdg-desktop-portal Screenshot API (GNOME, KDE, wlroots all
/// implement it; on wlroots it runs the compositor's screenshot tool). Its image already spans
/// every monitor, so it is returned as is rather than cropped per monitor.
#[cfg(all(feature = "screenshot", target_os = "linux"))]
fn portal_capture() -> Result<RgbaImage, String> {
    use ashpd::desktop::screenshot::Screenshot;

    let file = pollster::block_on(async {
        Screenshot::request()
            .interactive(false)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .response()
            .map_err(|e| e.to_string())
    })?;
    let url = url::Url::parse(file.uri().as_str()).map_err(|e| e.to_string())?;
    let path = url
        .to_file_path()
        .map_err(|()| "the portal answered with a non-file screenshot".to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&path);
    crate::picture::decode_own(&bytes)
        .map(|img| img.to_rgba8())
        .map_err(|e| e.to_string())
}

/// `img` if it has pixels. A portal that was cancelled or a monitor that answered with nothing
/// can give a 0×0 image; showing it would upload a texture with a zero side.
pub fn non_empty(img: RgbaImage) -> Result<RgbaImage, String> {
    if img.width() == 0 || img.height() == 0 {
        Err(t("attach.err_capture_empty").into())
    } else {
        Ok(img)
    }
}

/// No capture backend in this build.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoCapture;

impl ScreenCapture for NoCapture {
    fn available(&self) -> bool {
        false
    }

    fn capture(&self) -> Result<RgbaImage, String> {
        Err(t("attach.err_no_capture").into())
    }
}

/// The capture backend of this build.
pub fn default_capture() -> Box<dyn ScreenCapture> {
    #[cfg(all(
        feature = "screenshot",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    {
        Box::new(XcapCapture)
    }
    #[cfg(not(all(
        feature = "screenshot",
        not(any(target_arch = "wasm32", target_os = "android"))
    )))]
    {
        Box::new(NoCapture)
    }
}

/// Places each monitor image at its desktop position (which may be negative) on one canvas.
/// Monitors with a different scale are placed by their logical origin; the canvas grows to fit.
pub fn stitch(shots: Vec<((i32, i32), RgbaImage)>) -> RgbaImage {
    if shots.len() == 1 {
        return shots
            .into_iter()
            .next()
            .map(|(_, img)| img)
            .unwrap_or_default();
    }
    let min_x = shots.iter().map(|((x, _), _)| *x).min().unwrap_or(0);
    let min_y = shots.iter().map(|((_, y), _)| *y).min().unwrap_or(0);
    let offset = |v: i32, min: i32| u32::try_from(i64::from(v) - i64::from(min)).unwrap_or(0);
    let width = shots
        .iter()
        .map(|((x, _), img)| offset(*x, min_x) + img.width())
        .max()
        .unwrap_or(0);
    let height = shots
        .iter()
        .map(|((_, y), img)| offset(*y, min_y) + img.height())
        .max()
        .unwrap_or(0);
    let mut canvas = RgbaImage::new(width, height);
    for ((x, y), img) in &shots {
        image::imageops::replace(
            &mut canvas,
            img,
            i64::from(offset(*x, min_x)),
            i64::from(offset(*y, min_y)),
        );
    }
    canvas
}

/// A selection in image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The pixel rectangle between two points given as fractions (0..=1) of the image, clamped to it.
/// `None` when it is smaller than 4×4 pixels (a click, not a drag).
pub fn selection(a: (f32, f32), b: (f32, f32), size: (u32, u32)) -> Option<PixelRect> {
    let px = |f: f32, n: u32| -> u32 {
        let f = f.clamp(0.0, 1.0);
        // Pixel sizes are far below f32's exact-integer range.
        #[expect(clippy::cast_precision_loss, clippy::cast_sign_loss)]
        let v = (f * n as f32).round() as u32;
        v.min(n)
    };
    let (x0, x1) = (px(a.0.min(b.0), size.0), px(a.0.max(b.0), size.0));
    let (y0, y1) = (px(a.1.min(b.1), size.1), px(a.1.max(b.1), size.1));
    let (width, height) = (x1 - x0, y1 - y0);
    (width >= 4 && height >= 4).then_some(PixelRect {
        x: x0,
        y: y0,
        width,
        height,
    })
}

/// `img` cut to `rect` (the whole image for `None`), as PNG bytes.
pub fn crop_png(img: &RgbaImage, rect: Option<PixelRect>) -> Result<Vec<u8>, String> {
    if img.width() == 0 || img.height() == 0 {
        return Err(t("attach.err_capture_empty").into());
    }
    if rect.is_some_and(|r| r.width == 0 || r.height == 0) {
        return Err(crate::i18n::t("err.selection_empty").to_owned());
    }
    let view = match rect {
        Some(r) => image::imageops::crop_imm(img, r.x, r.y, r.width, r.height).to_image(),
        None => img.clone(),
    };
    let mut out = Vec::new();
    view.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake backend: a fixed picture, never the real screen.
    struct Fake(RgbaImage);

    impl ScreenCapture for Fake {
        fn capture(&self) -> Result<RgbaImage, String> {
            Ok(self.0.clone())
        }
    }

    /// The portal path is the one that works when the layout origin is not `(0, 0)`; only a real
    /// session can exercise it. Run with `cargo test -p zalor-ui portal_shot -- --ignored`.
    #[cfg(all(feature = "screenshot", target_os = "linux"))]
    #[test]
    #[ignore = "captures the real screen; needs a Wayland session with a screenshot portal"]
    fn portal_shot_is_the_whole_desktop() {
        let img = portal_capture().unwrap();
        assert!(img.width() > 0 && img.height() > 0);
    }

    #[test]
    fn fake_capture_then_crop_to_png() {
        let img = RgbaImage::from_fn(100, 50, |x, _| image::Rgba([x as u8, 0, 0, 255]));
        let shot = Fake(img).capture().unwrap();
        let rect = selection((0.5, 0.0), (0.1, 1.0), (100, 50)).unwrap();
        assert_eq!(
            rect,
            PixelRect {
                x: 10,
                y: 0,
                width: 40,
                height: 50
            }
        );
        let png = crop_png(&shot, Some(rect)).unwrap();
        let back = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (40, 50));
        assert_eq!(back.get_pixel(0, 0).0[0], 10);
        let full = image::load_from_memory(&crop_png(&shot, None).unwrap()).unwrap();
        assert_eq!((full.width(), full.height()), (100, 50));
    }

    #[test]
    fn clicks_are_not_selections_and_drags_are_clamped() {
        assert_eq!(selection((0.5, 0.5), (0.51, 0.51), (100, 100)), None);
        assert_eq!(
            selection((-1.0, -1.0), (2.0, 2.0), (30, 20)),
            Some(PixelRect {
                x: 0,
                y: 0,
                width: 30,
                height: 20
            })
        );
    }

    #[test]
    fn monitors_are_stitched_at_their_positions() {
        let left = RgbaImage::from_pixel(10, 8, image::Rgba([1, 0, 0, 255]));
        let right = RgbaImage::from_pixel(20, 5, image::Rgba([2, 0, 0, 255]));
        let out = stitch(vec![((-10, 0), left), ((0, 3), right)]);
        assert_eq!(out.dimensions(), (30, 8));
        assert_eq!(out.get_pixel(0, 0).0[0], 1);
        assert_eq!(out.get_pixel(15, 4).0[0], 2);
        assert_eq!(out.get_pixel(15, 0).0[3], 0);
        assert!(NoCapture.capture().is_err());
    }

    #[test]
    fn empty_captures_are_errors() {
        assert!(non_empty(RgbaImage::new(0, 0)).is_err());
        assert!(non_empty(RgbaImage::new(3, 0)).is_err());
        assert!(non_empty(RgbaImage::new(3, 2)).is_ok());
        assert!(crop_png(&RgbaImage::new(0, 4), None).is_err());
        let zero = PixelRect {
            x: 0,
            y: 0,
            width: 0,
            height: 2,
        };
        assert!(crop_png(&RgbaImage::new(4, 4), Some(zero)).is_err());
    }
}
