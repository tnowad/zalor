//! Reading QR codes from a chat picture, from a phone's camera or from the screen (`rqrr`, pure Rust). Nothing is
//! opened by itself: the dialog shows what each code says, and the user chooses. A `zalo.me`
//! link opened from it is handled like one clicked in a chat.

use crate::tokens::{pad, space};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use egui::{Context, Id, TextureHandle, ViewportCommand};
use image::GrayImage;

use crate::attach::scan::CameraFeed;
use crate::components::button::Button;
use crate::i18n::t;
use crate::modal;

const BUS: &str = "zalor-qr-scan";
/// Longer pictures are scaled down first: enough for a code on a 4K screen, and quick.
const MAX_SIDE: u32 = 2400;
/// How long the window stays out of the way before the screen is captured.
const HIDE_DELAY: Duration = Duration::from_millis(600);

/// Every code `rqrr` can read in `img`.
pub(crate) fn decode(img: &image::DynamicImage) -> Vec<String> {
    let img = if img.width().max(img.height()) > MAX_SIDE {
        img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let gray: GrayImage = img.to_luma8();
    let (w, h) = (gray.width() as usize, gray.height() as usize);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
        // Both are below the dimensions, which are `u32`.
        #[allow(clippy::cast_possible_truncation)]
        let p = gray.get_pixel(x as u32, y as u32);
        p.0[0]
    });
    let mut found: Vec<String> = Vec::new();
    for grid in prepared.detect_grids() {
        if let Ok((_, content)) = grid.decode()
            && !content.is_empty()
            && !found.contains(&content)
        {
            found.push(content);
        }
    }
    found
}

/// Where the codes found in the viewer's picture of `url` are kept.
#[cfg(not(target_arch = "wasm32"))]
fn found_id(url: &str) -> Id {
    Id::unique(("zalor-qr-found", url))
}

/// Looks for codes in the bytes of the picture at `url` (on a decoder thread) and remembers
/// them for [`found`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn detect(ctx: &Context, url: &str, bytes: &[u8]) {
    // A picture is someone else's data: a failure inside the reader only loses this search.
    let codes = zalo_redact::catching(|| crate::picture::decode(bytes).map(|img| decode(&img)));
    if let Ok(Ok(codes)) = codes
        && !codes.is_empty()
    {
        ctx.data_mut(|d| d.insert_temp(found_id(url), codes));
        ctx.request_repaint();
    }
}

/// The codes [`detect`] read in the picture at `url`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn found(ctx: &Context, url: &str) -> Vec<String> {
    ctx.data(|d| d.get_temp(found_id(url))).unwrap_or_default()
}

/// What the dialog shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScanResult {
    Codes(Vec<String>),
    Failed(String),
}

impl ScanResult {
    /// The codes of a decoded picture file.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn of_file(path: &std::path::Path) -> Self {
        match std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| crate::picture::decode(&b).map_err(|e| e.to_string()))
        {
            Ok(img) => Self::Codes(decode(&img)),
            Err(e) => Self::Failed(e),
        }
    }
}

/// Shows `result` in the dialog.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn report(ctx: &Context, result: ScanResult) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(BUS), Some(result)));
    ctx.request_repaint();
}

/// Asks for the screen to be captured and searched.
pub(crate) fn request_screen(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(BUS).with("screen"), true));
    ctx.request_repaint();
}

/// Asks for the camera to be opened and watched for a code.
pub(crate) fn request_camera(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with(BUS).with("camera"), true));
    ctx.request_repaint();
}

/// Whether there is a camera to point at a code: a phone's. The PC has no scanner of its own.
pub(crate) fn has_camera() -> bool {
    cfg!(not(target_arch = "wasm32"))
        && crate::platform::get().is_some()
        && crate::attach::scan::still_camera().is_some()
}

/// How often a camera picture is searched.
const EVERY: f64 = 0.15;

struct Live {
    feed: Box<dyn CameraFeed>,
    frame: Option<TextureHandle>,
    torch: bool,
    /// When a picture was last searched.
    looked: f64,
}

/// Whether this build can capture the screen.
pub(crate) const SCREEN: bool = cfg!(all(
    feature = "screenshot",
    not(any(target_arch = "wasm32", target_os = "android"))
));

fn openable(code: &str) -> bool {
    code.starts_with("https://") || code.starts_with("http://")
}

#[derive(Default)]
pub(crate) struct QrScan {
    capturing: Option<Receiver<ScanResult>>,
    result: Option<ScanResult>,
    live: Option<Live>,
}

impl QrScan {
    /// Releases the camera: the app locked or the account left.
    pub(crate) fn close_camera(&mut self) {
        self.live = None;
    }

    fn open_camera(&mut self) {
        let Some(camera) = crate::attach::scan::still_camera() else {
            return;
        };
        match camera.open_back() {
            Ok(feed) => {
                self.result = None;
                self.live = Some(Live {
                    feed,
                    frame: None,
                    torch: false,
                    looked: f64::NEG_INFINITY,
                });
            }
            Err(e) => self.result = Some(ScanResult::Failed(e)),
        }
    }

    /// Takes the newest picture and, now and then, reads it. The first code ends the scan.
    fn watch(&mut self, ctx: &Context) {
        let Some(live) = &mut self.live else {
            return;
        };
        match live.feed.frame() {
            Some(Ok(image)) => {
                let size = [image.width() as usize, image.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                live.frame = crate::texture::load(
                    ctx,
                    "zalor-qr-camera",
                    color,
                    egui::TextureOptions::default(),
                );
                let now = ctx.input(|i| i.time);
                if now - live.looked >= EVERY {
                    live.looked = now;
                    let codes = decode(&image.into());
                    if !codes.is_empty() {
                        self.live = None;
                        self.result = Some(ScanResult::Codes(codes));
                        return;
                    }
                }
            }
            Some(Err(e)) => {
                self.live = None;
                self.result = Some(ScanResult::Failed(e));
                return;
            }
            None => {}
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    fn camera_dialog(&mut self, ctx: &Context) {
        let Some(live) = &mut self.live else {
            return;
        };
        let room = (ctx.content_rect().height() - 200.0).max(120.0);
        let ((), closed) = modal::show(ctx, "qr-camera", t("qr.scan"), 420.0, true, |ui| {
            egui::Frame::new().inner_margin(pad::XL).show(ui, |ui| {
                match &live.frame {
                    Some(frame) => {
                        let size = frame.size_vec2();
                        let scale = (ui.available_width() / size.x).min(room / size.y);
                        ui.vertical_centered(|ui| {
                            ui.add(egui::Image::new((frame.id(), size * scale)));
                        });
                    }
                    None => {
                        ui.vertical_centered(egui::Ui::spinner);
                    }
                }
                ui.add_space(space::M);
                crate::components::note::muted(ui, t("qr.aim"));
                if live.feed.has_torch() {
                    let label = if live.torch {
                        t("qr.torch_off")
                    } else {
                        t("qr.torch_on")
                    };
                    if Button::secondary(label).show(ui).clicked() {
                        live.torch = !live.torch;
                        live.feed.set_torch(live.torch);
                    }
                }
            });
        });
        if closed {
            self.live = None;
        }
    }

    /// Call every frame.
    pub(crate) fn show(&mut self, ctx: &Context) {
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(Id::NULL.with(BUS).with("camera")))
            .is_some()
        {
            self.open_camera();
        }
        self.watch(ctx);
        self.camera_dialog(ctx);
        let asked = ctx
            .data_mut(|d| d.remove_temp::<bool>(Id::NULL.with(BUS).with("screen")))
            .is_some();
        if asked && self.capturing.is_none() {
            self.capture(ctx);
        }
        if let Some(rx) = &self.capturing {
            match rx.try_recv() {
                Ok(result) => {
                    self.result = Some(result);
                    self.capturing = None;
                }
                Err(TryRecvError::Disconnected) => self.capturing = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if let Some(result) = ctx
            .data_mut(|d| d.remove_temp::<Option<ScanResult>>(Id::NULL.with(BUS)))
            .flatten()
        {
            self.result = Some(result);
        }
        self.dialog(ctx);
    }

    /// Minimises the window, captures every monitor on a thread and searches the picture.
    fn capture(&mut self, ctx: &Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-qr-scan".into())
            .spawn(move || {
                let capture = crate::attach::capture::default_capture();
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                ctx.request_repaint();
                std::thread::sleep(HIDE_DELAY);
                let shot = capture.capture();
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                let result = match shot {
                    Ok(img) => ScanResult::Codes(decode(&img.into())),
                    Err(e) => ScanResult::Failed(e),
                };
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => self.capturing = Some(rx),
            Err(e) => self.result = Some(ScanResult::Failed(e.to_string())),
        }
    }

    fn dialog(&mut self, ctx: &Context) {
        let Some(result) = &self.result else {
            return;
        };
        let mut done = false;
        let ((), closed) = modal::show(ctx, "qr-scan", t("qr.title"), 420.0, true, |ui| {
            egui::Frame::new()
                .inner_margin(pad::XL)
                .show(ui, |ui| match result {
                    ScanResult::Failed(e) => {
                        ui.label(e);
                    }
                    ScanResult::Codes(codes) if codes.is_empty() => {
                        ui.label(t("qr.none"));
                    }
                    ScanResult::Codes(codes) => {
                        for (i, code) in codes.iter().enumerate() {
                            if i > 0 {
                                ui.separator();
                            }
                            ui.add(egui::Label::new(code).wrap().selectable(true));
                            ui.add_space(space::M);
                            ui.horizontal(|ui| {
                                if openable(code)
                                    && Button::primary(t("card.open")).show(ui).clicked()
                                {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(code));
                                    done = true;
                                }
                                if Button::secondary(t("qr.copy")).show(ui).clicked() {
                                    ui.ctx().copy_text(code.clone());
                                }
                            });
                        }
                    }
                });
        });
        if done || closed {
            self.result = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A code drawn by `qrcode`, as a picture.
    fn picture(text: &str) -> image::DynamicImage {
        let code = qrcode::QrCode::new(text).unwrap();
        let width = code.width();
        let colors = code.to_colors();
        let (scale, quiet) = (6, 4);
        let side = u32::try_from((width + 2 * quiet) * scale).unwrap();
        image::GrayImage::from_fn(side, side, |x, y| {
            let cell = |v: u32| {
                (v as usize / scale)
                    .checked_sub(quiet)
                    .filter(|c| *c < width)
            };
            let dark = cell(x)
                .zip(cell(y))
                .is_some_and(|(x, y)| colors[y * width + x] == qrcode::Color::Dark);
            image::Luma([if dark { 0 } else { 255 }])
        })
        .into()
    }

    #[test]
    fn reads_a_code_and_finds_none_in_a_blank_picture() {
        assert_eq!(
            decode(&picture("https://zalo.me/tiki.vn")),
            ["https://zalo.me/tiki.vn"]
        );
        assert!(decode(&image::GrayImage::new(64, 64).into()).is_empty());
    }

    #[test]
    fn only_web_links_can_be_opened() {
        assert!(openable("https://a.vn"));
        assert!(!openable("file:///etc/passwd"));
        assert!(!openable("WIFI:S:x;;"));
    }
}

#[cfg(test)]
mod camera_tests {
    use super::*;

    struct Once(Option<image::RgbaImage>);

    impl CameraFeed for Once {
        fn frame(&mut self) -> Option<Result<image::RgbaImage, String>> {
            self.0.take().map(Ok)
        }
    }

    #[test]
    fn a_code_the_camera_sees_is_shown_and_the_camera_closed() {
        let code = qrcode::QrCode::new("https://zalo.me/x").unwrap();
        let width = code.width();
        let colors = code.to_colors();
        let side = u32::try_from((width + 8) * 6).unwrap();
        let picture = image::RgbaImage::from_fn(side, side, |x, y| {
            let cell = |v: u32| (v as usize / 6).checked_sub(4).filter(|c| *c < width);
            let dark = cell(x)
                .zip(cell(y))
                .is_some_and(|(x, y)| colors[y * width + x] == qrcode::Color::Dark);
            let shade = if dark { 0 } else { 255 };
            image::Rgba([shade, shade, shade, 255])
        });
        let mut scan = QrScan {
            live: Some(Live {
                feed: Box::new(Once(Some(picture))),
                frame: None,
                torch: false,
                looked: f64::NEG_INFINITY,
            }),
            ..QrScan::default()
        };
        let ctx = Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| scan.watch(ui.ctx()));
        out.textures_delta.clear();
        assert!(scan.live.is_none());
        assert_eq!(
            scan.result,
            Some(ScanResult::Codes(vec!["https://zalo.me/x".to_owned()]))
        );
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_camera_dialog_fits() {
        struct Nothing;
        impl CameraFeed for Nothing {
            fn frame(&mut self) -> Option<Result<image::RgbaImage, String>> {
                None
            }
            fn has_torch(&self) -> bool {
                true
            }
        }
        let mut scan = QrScan {
            live: Some(Live {
                feed: Box::new(Nothing),
                frame: None,
                torch: false,
                looked: f64::NEG_INFINITY,
            }),
            ..QrScan::default()
        };
        fits_a_finger("qr-camera", |ui| {
            scan.camera_dialog(ui.ctx());
        });
    }

    #[test]
    fn the_found_codes_fit() {
        let mut scan = QrScan {
            result: Some(ScanResult::Codes(vec![
                "https://example.com/a-very-long-address-without-a-break-in-it".into(),
                "Xin chào".into(),
            ])),
            ..QrScan::default()
        };
        fits_a_finger("qr-scan", |ui| {
            scan.dialog(ui.ctx());
        });
    }
}
