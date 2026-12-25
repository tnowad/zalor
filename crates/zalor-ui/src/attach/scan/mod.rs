//! The document scanner: a picture (from a file, a chat or the camera) of a sheet of paper,
//! its corners found and put right by hand, flattened, in colour, grey or black and white. Any
//! number of pages, sent as pictures or as one PDF.

mod camera;
mod corners;
pub mod detect;
pub mod filter;
pub mod pdf;
#[cfg(test)]
mod tests;
pub mod warp;

pub(crate) use camera::still_camera;
pub use camera::{CameraFeed, StillCamera, set_still_camera};

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use egui::{Context, RichText, TextureHandle, TextureOptions, Ui, vec2};
use image::{RgbaImage, imageops};

use self::detect::{INSET, Quad};
use self::filter::Look;
use super::pick::{self, PickKind};
use super::{capture, edit_ops};
use crate::components::button::Button;
use crate::components::dialog::{Choice, Footer};
use crate::components::radio::Radio;
use crate::i18n::{t, tf};
use crate::modal;
use crate::tokens::{pad, space, text};

/// What the user asked for when the dialog closed.
pub enum ScanOutcome {
    Open,
    Cancel,
    /// The pages as pictures, ready to send: `(file name, PNG bytes, dimensions)`.
    Pictures(Vec<(String, Vec<u8>, (u32, u32))>),
    /// All pages in one PDF.
    Pdf(Vec<u8>),
}

/// A photo waiting for its corners.
struct Shot {
    image: RgbaImage,
    corners: Quad,
    /// Whether the corners were found, or are only the whole picture.
    found: bool,
    texture: Option<TextureHandle>,
}

impl Shot {
    fn new(image: RgbaImage) -> Self {
        let image = edit_ops::working_copy(image);
        let found = detect::find_corners(&image);
        Self {
            corners: found.unwrap_or(INSET),
            found: found.is_some(),
            image,
            texture: None,
        }
    }
}

/// A flattened page, before its look.
struct Page {
    flat: RgbaImage,
    /// The look applied, and the small picture of it.
    preview: Option<(Look, TextureHandle)>,
}

type Loaded = Result<Box<Shot>, String>;

type Made = Result<ScanOutcome, String>;

/// A photo back from being flattened, with the page unless its corners made none.
type Flat = (Box<Shot>, Option<RgbaImage>);

#[derive(Default)]
pub struct ScanDialog {
    pages: Vec<Page>,
    look: Look,
    /// Picked files still to read.
    queue: VecDeque<PathBuf>,
    loading: Option<Receiver<Loaded>>,
    picking: Option<Receiver<Vec<PathBuf>>>,
    shot: Option<Box<Shot>>,
    /// The photo being flattened into a page.
    flattening: Option<Receiver<Flat>>,
    camera: Option<Box<dyn CameraFeed>>,
    /// The pictures or the PDF being made.
    making: Option<Receiver<Made>>,
    /// The last camera frame.
    frame: Option<(RgbaImage, TextureHandle)>,
    error: Option<String>,
}

/// A texture of `image`, its long side at most `long`.
fn texture(ctx: &Context, name: &str, image: &RgbaImage, long: u32) -> Option<TextureHandle> {
    let (w, h) = image.dimensions();
    let small;
    let image = if w.max(h) > long {
        let side = |s: u32| (s * long / w.max(h)).max(1);
        small = imageops::thumbnail(image, side(w), side(h));
        &small
    } else {
        image
    };
    let size = [image.width() as usize, image.height() as usize];
    crate::texture::load(
        ctx,
        name,
        egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
        TextureOptions::LINEAR,
    )
}

impl ScanDialog {
    /// A scanner that starts with the picture at `path`.
    pub fn with_file(path: PathBuf) -> Self {
        let mut d = Self::default();
        d.queue.push_back(path);
        d.next();
        d
    }

    /// Reads the next picked file, if nothing is being looked at.
    fn next(&mut self) {
        if self.shot.is_some() || self.loading.is_some() || self.flattening.is_some() {
            return;
        }
        let Some(path) = self.queue.pop_front() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let read = move || {
            let shot = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| edit_ops::decode(&bytes))
                .map(|image| Box::new(Shot::new(image)));
            let _ = tx.send(shot);
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new()
            .name("zalor-scan-read".into())
            .spawn(read)
        {
            log::warn!("cannot read the photo: {e}");
        }
        #[cfg(target_arch = "wasm32")]
        read();
        self.loading = Some(rx);
    }

    fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.picking {
            match rx.try_recv() {
                Ok(paths) => {
                    self.queue.extend(paths);
                    self.picking = None;
                }
                Err(TryRecvError::Disconnected) => self.picking = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        self.flattened(ctx);
        self.next();
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(Ok(shot)) => {
                    self.shot = Some(shot);
                    self.loading = None;
                    self.error = None;
                }
                Ok(Err(e)) => {
                    self.error = Some(tf("editor.err_open", &[("e", e.as_str())]));
                    self.loading = None;
                }
                Err(TryRecvError::Disconnected) => self.loading = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(50)),
            }
        }
        if let Some(feed) = &mut self.camera {
            match feed.frame() {
                Some(Ok(image)) => {
                    if let Some(tex) = texture(ctx, "zalor-scan-camera", &image, 1280) {
                        self.frame = Some((image, tex));
                    }
                }
                Some(Err(e)) => {
                    self.error = Some(tf("scan.err_camera", &[("e", e.as_str())]));
                    self.close_camera();
                }
                None => {}
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    fn open_camera(&mut self) {
        let Some(camera) = camera::still_camera() else {
            return;
        };
        match camera.open() {
            Ok(feed) => {
                self.camera = Some(feed);
                self.error = None;
            }
            Err(e) => self.error = Some(tf("scan.err_camera", &[("e", e.as_str())])),
        }
    }

    /// Stops the camera, if it runs.
    pub(crate) fn close_camera(&mut self) {
        self.camera = None;
        self.frame = None;
    }

    fn take_photo(&mut self) {
        if let Some((image, _)) = self.frame.take() {
            self.shot = Some(Box::new(Shot::new(image)));
            self.close_camera();
        }
    }

    /// Flattens the photo between its corners, off the UI thread.
    fn add_page(&mut self) {
        let Some(shot) = self.shot.take() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let work = move || {
            let flat = warp::flatten(&shot.image, &shot.corners);
            let _ = tx.send((shot, flat));
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new()
            .name("zalor-scan-flatten".into())
            .spawn(work)
        {
            log::warn!("cannot flatten the page: {e}");
        }
        #[cfg(target_arch = "wasm32")]
        work();
        self.flattening = Some(rx);
    }

    /// Keeps the page once it is flat; a photo that made none comes back to have its corners
    /// put right.
    fn flattened(&mut self, ctx: &Context) {
        let Some(rx) = &self.flattening else {
            return;
        };
        match rx.try_recv() {
            Ok((_, Some(flat))) => {
                self.pages.push(Page {
                    flat,
                    preview: None,
                });
                self.error = None;
            }
            Ok((shot, None)) => {
                self.shot = Some(shot);
                self.error = Some(t("scan.err_corners").to_owned());
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(30));
                return;
            }
            Err(TryRecvError::Disconnected) => {}
        }
        self.flattening = None;
    }

    /// Applies the look to every page and encodes them, off the UI thread.
    fn make(&mut self, pdf: bool) {
        let pages: Vec<RgbaImage> = self.pages.iter().map(|p| p.flat.clone()).collect();
        let look = self.look;
        let (tx, rx) = mpsc::channel();
        let work = move || {
            let _ = tx.send(encode(&pages, look, pdf));
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = std::thread::Builder::new()
            .name("zalor-scan-write".into())
            .spawn(work)
        {
            log::warn!("cannot write the pages: {e}");
        }
        #[cfg(target_arch = "wasm32")]
        work();
        self.making = Some(rx);
    }

    /// The pages, once they are written.
    fn made(&mut self, ctx: &Context) -> Option<ScanOutcome> {
        let error = match self.making.as_ref()?.try_recv() {
            Ok(Ok(outcome)) => return Some(outcome),
            Ok(Err(e)) => e,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
                return None;
            }
            Err(TryRecvError::Disconnected) => "stopped".to_owned(),
        };
        self.error = Some(tf("editor.err_open", &[("e", error.as_str())]));
        self.making = None;
        None
    }

    pub fn show(&mut self, ctx: &Context) -> ScanOutcome {
        self.poll(ctx);
        if let Some(done) = self.made(ctx) {
            return done;
        }
        let screen = ctx.content_rect().size();
        let width = modal::fit_width((screen.x * 0.9).clamp(320.0, 900.0), screen.x);
        let inner = (width - 32.0).max(64.0);
        let mut choice = None;
        let mut more = None;
        let pages = self.pages.len();
        let step = Step::of(self);
        let has_frame = self.frame.is_some();
        let ((), closed) = modal::show_pinned(
            ctx,
            "zalor-scanner",
            t("scan.title"),
            width,
            true,
            |ui, room| {
                ui.add_space(space::M);
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(pad::XL, 0))
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        if let Some(error) = &self.error {
                            let red = crate::theme::palette(ui).error;
                            ui.label(RichText::new(error).color(red));
                        }
                        match step {
                            Step::Corners => self.corners_step(ui, inner, room),
                            Step::Camera => self.camera_step(ui, inner, room),
                            Step::Loading => {
                                ui.vertical_centered(egui::Ui::spinner);
                            }
                            Step::Pages => self.pages_step(ui, inner),
                        }
                    });
            },
            |ui| match step {
                Step::Corners => choice = Footer::new(t("scan.add_page")).show(ui),
                Step::Camera => {
                    choice = Footer::new(t("scan.capture")).enabled(has_frame).show(ui);
                }
                Step::Loading => choice = Footer::new(t("scan.add_page")).enabled(false).show(ui),
                Step::Pages => {
                    let labels = [t("scan.send_pictures")];
                    (choice, more) = Footer::new(t("scan.send_pdf"))
                        .enabled(pages > 0)
                        .more(if pages > 0 { &labels } else { &[] })
                        .show_more(ui);
                }
            },
        );
        if more.is_some() {
            self.make(false);
        }
        match (step, choice) {
            (Step::Corners, Some(Choice::Confirm)) => self.add_page(),
            (Step::Corners, Some(Choice::Cancel)) => {
                self.shot = None;
                self.next();
                // Giving up the only photo gives up the dialog.
                if self.pages.is_empty() && self.loading.is_none() {
                    return ScanOutcome::Cancel;
                }
            }
            (Step::Camera, Some(Choice::Confirm)) => self.take_photo(),
            (Step::Camera, Some(Choice::Cancel)) => self.close_camera(),
            (Step::Pages, Some(Choice::Confirm)) => self.make(true),
            (_, Some(Choice::Cancel)) => return ScanOutcome::Cancel,
            _ => {}
        }
        if closed {
            ScanOutcome::Cancel
        } else {
            ScanOutcome::Open
        }
    }

    fn corners_step(&mut self, ui: &mut Ui, width: f32, room: f32) {
        if modal::is_low(room, width) {
            // On a phone held sideways the tools would leave the photo a stamp, and its
            // corners on top of each other: they go beside it.
            ui.horizontal_top(|ui| {
                let side = modal::side_column(width);
                ui.vertical(|ui| {
                    ui.set_width(side);
                    self.corner_tools(ui);
                });
                let rest = ui.available_width();
                self.photo(ui, vec2(rest, (room - space::XL).max(160.0)));
            });
        } else {
            self.corner_tools(ui);
            let used = 90.0 + crate::input_mode::target(ui.ctx(), 28.0);
            self.photo(ui, vec2(width, (room - used).max(160.0)));
        }
    }

    fn corner_tools(&mut self, ui: &mut Ui) {
        let Some(shot) = &mut self.shot else {
            return;
        };
        let p = crate::theme::palette(ui);
        let hint = if shot.found {
            t("scan.drag_corners")
        } else {
            t("scan.not_found")
        };
        ui.label(
            RichText::new(hint)
                .font(crate::theme::regular(text::SMALL))
                .color(p.text_secondary),
        );
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("editor.rotate_left"))
                .show(ui)
                .clicked()
            {
                shot.image = imageops::rotate270(&shot.image);
                shot.corners = corners::rotated_left(shot.corners);
                shot.texture = None;
            }
            if Button::secondary(t("editor.rotate_right"))
                .show(ui)
                .clicked()
            {
                shot.image = imageops::rotate90(&shot.image);
                shot.corners = corners::rotated_right(shot.corners);
                shot.texture = None;
            }
            if Button::secondary(t("scan.whole")).show(ui).clicked() {
                shot.corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
            }
        });
    }

    fn photo(&mut self, ui: &mut Ui, max: egui::Vec2) {
        let Some(shot) = &mut self.shot else {
            return;
        };
        if shot.texture.is_none() {
            shot.texture = texture(ui.ctx(), "zalor-scan-photo", &shot.image, 1600);
        }
        let Some(tex) = &shot.texture else {
            return;
        };
        corners::show(ui, tex, max, &mut shot.corners);
    }

    fn camera_step(&mut self, ui: &mut Ui, width: f32, room: f32) {
        match &self.frame {
            Some((_, tex)) => {
                let size = tex.size_vec2();
                let scale = (width / size.x).min((room - 40.0).max(160.0) / size.y);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new((tex.id(), size * scale)));
                });
            }
            None => {
                ui.vertical_centered(egui::Ui::spinner);
            }
        }
    }

    /// "Copy text": of every page, as it looks now.
    fn copy_text_button(&self, ui: &mut Ui) {
        if self.pages.is_empty() || crate::ocr::engine(ui.ctx()).is_none() {
            return;
        }
        if Button::secondary(t("ocr.copy_text")).show(ui).clicked() {
            let pages: Vec<RgbaImage> = self.pages.iter().map(|p| p.flat.clone()).collect();
            let look = self.look;
            crate::ocr::dialog::open(ui.ctx(), move || {
                pages.iter().map(|p| look.apply(p)).collect()
            });
        }
    }

    fn pages_step(&mut self, ui: &mut Ui, width: f32) {
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("scan.from_file")).show(ui).clicked() && self.picking.is_none() {
                self.picking = Some(pick::spawn_dialog(PickKind::Photos));
            }
            if camera::still_camera().is_some()
                && Button::secondary(t("scan.from_camera")).show(ui).clicked()
            {
                self.open_camera();
            }
            self.copy_text_button(ui);
        });
        if self.pages.is_empty() {
            ui.add_space(space::M);
            ui.label(t("scan.empty"));
            ui.add_space(space::M);
            return;
        }
        ui.add_space(space::S);
        ui.horizontal_wrapped(|ui| {
            for look in Look::ALL {
                let id = egui::Id::unique(("scan-look", look.key()));
                if Radio::new(id, self.look == look, t(look.key()))
                    .show(ui)
                    .clicked()
                {
                    self.look = look;
                }
            }
        });
        ui.add_space(space::S);
        let column = ((width - space::M) / 2.0).clamp(96.0, 220.0);
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            let look = self.look;
            for (i, page) in self.pages.iter_mut().enumerate() {
                if page.preview.as_ref().is_none_or(|(l, _)| *l != look) {
                    let small = {
                        let (w, h) = page.flat.dimensions();
                        let side = |s: u32| (s * 440 / w.max(h)).max(1);
                        imageops::thumbnail(&page.flat, side(w), side(h))
                    };
                    let name = format!("zalor-scan-page-{i}");
                    page.preview =
                        texture(ui.ctx(), &name, &look.apply(&small), 440).map(|t| (look, t));
                }
                let Some((_, tex)) = &page.preview else {
                    continue;
                };
                ui.vertical(|ui| {
                    ui.set_width(column);
                    let size = tex.size_vec2();
                    let scale = (column / size.x).min(column * 1.4 / size.y);
                    ui.add(egui::Image::new((tex.id(), size * scale)))
                        .on_hover_text(tf("scan.page_n", &[("n", &(i + 1).to_string())]));
                    let label = tf("scan.remove_page", &[("n", &(i + 1).to_string())]);
                    if Button::text(&label).show(ui).clicked() {
                        remove = Some(i);
                    }
                });
            }
        });
        if let Some(i) = remove {
            self.pages.remove(i);
            // The later pages' textures are under their old numbers.
            for page in &mut self.pages {
                page.preview = None;
            }
        }
    }
}

/// The pages in `look`, as PNG pictures or as one PDF.
fn encode(pages: &[RgbaImage], look: Look, pdf: bool) -> Made {
    let finished: Vec<RgbaImage> = pages.iter().map(|p| look.apply(p)).collect();
    if pdf {
        return pdf::pdf(&finished).map(ScanOutcome::Pdf);
    }
    let mut out = Vec::new();
    for (i, page) in finished.iter().enumerate() {
        let png = capture::crop_png(page, None)?;
        out.push((format!("scan-{}.png", i + 1), png, page.dimensions()));
    }
    Ok(ScanOutcome::Pictures(out))
}

/// What the dialog is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Pages,
    Loading,
    Camera,
    Corners,
}

impl Step {
    fn of(d: &ScanDialog) -> Self {
        if d.shot.is_some() {
            Self::Corners
        } else if d.camera.is_some() {
            Self::Camera
        } else if d.loading.is_some() || d.flattening.is_some() || d.making.is_some() {
            Self::Loading
        } else {
            Self::Pages
        }
    }
}
