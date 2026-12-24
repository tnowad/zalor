//! "Make a sticker": a picture from a file, cropped, its background removed by colour or by
//! hand, with a white edge or without. What is made stays on this device ([`ops`] does the
//! pixel work). Zalo documents no form for one's own stickers, so it is sent as a picture.

#![allow(clippy::cast_precision_loss, reason = "sides of a small picture")]

mod ops;

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use egui::{
    ColorImage, Context, CornerRadius, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, pos2, vec2,
};
use image::{DynamicImage, ImageDecoder as _, RgbaImage};
use zalor_model::my_stickers::OwnSticker;

use crate::attach::pick::{PickKind, spawn_dialog};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, Footer};
use crate::components::{loading, tabs};
use crate::i18n::t;
use crate::tokens::{radius, space, text};
use crate::{modal, theme};
use ops::Crop;

/// A larger file is not opened.
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// Steps that can be undone.
const UNDO: usize = 12;
/// The preview of the result.
const PREVIEW: f32 = 96.0;
/// The side of a square of the pattern that shows what is clear.
const CHECK: f32 = 12.0;
/// What of the window's height is not the canvas's.
const CHROME: f32 = 300.0;
/// The same with the picture beside its tools: the title, the buttons and the margins.
const CHROME_BESIDE: f32 = 170.0;
/// The dialog's width, and with the picture beside its tools.
const WIDTH: f32 = 420.0;
const WIDE: f32 = 660.0;
/// A window lower than this and wide enough for [`WIDE`] shows the two side by side.
const LOW: f32 = 480.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tool {
    #[default]
    Crop,
    Colour,
    Erase,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent states of one picture"
)]
struct Editing {
    original: RgbaImage,
    image: RgbaImage,
    crop: Crop,
    undo: Vec<(RgbaImage, Crop)>,
    tool: Tool,
    tolerance: u8,
    brush: f32,
    outline: bool,
    canvas: Option<TextureHandle>,
    preview: Option<TextureHandle>,
    canvas_stale: bool,
    preview_stale: bool,
    /// Where the drag is, in fractions of the picture.
    drag: Option<(f32, f32)>,
    /// Nothing of the picture is left.
    empty: bool,
}

impl Editing {
    fn new(image: RgbaImage) -> Self {
        Self {
            original: image.clone(),
            image,
            crop: Crop::default(),
            undo: Vec::new(),
            tool: Tool::default(),
            tolerance: 32,
            brush: 24.0,
            outline: true,
            canvas: None,
            preview: None,
            canvas_stale: true,
            preview_stale: true,
            drag: None,
            empty: false,
        }
    }

    fn remember(&mut self) {
        if self.undo.len() == UNDO {
            self.undo.remove(0);
        }
        self.undo.push((self.image.clone(), self.crop));
    }

    fn undo(&mut self) {
        if let Some((image, crop)) = self.undo.pop() {
            (self.image, self.crop) = (image, crop);
            self.canvas_stale = true;
            self.preview_stale = true;
        }
    }

    fn start_over(&mut self) {
        self.remember();
        self.image = self.original.clone();
        self.crop = Crop::default();
        self.canvas_stale = true;
        self.preview_stale = true;
    }

    /// A press or drag on the picture, at `at` (fractions of its sides).
    fn pointer(&mut self, at: (f32, f32), started: bool) {
        let (w, h) = (self.image.width() as f32, self.image.height() as f32);
        let pixel = |p: (f32, f32)| (p.0 * w, p.1 * h);
        match self.tool {
            Tool::Crop => {
                if started {
                    self.remember();
                    self.drag = Some(at);
                } else if let Some(anchor) = self.drag {
                    self.crop = Crop::between(anchor, at);
                    self.preview_stale = true;
                }
            }
            Tool::Colour => {
                if started {
                    self.remember();
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a place inside the picture"
                    )]
                    let at = (pixel(at).0 as u32, pixel(at).1 as u32);
                    if ops::remove_colour(&mut self.image, at, self.tolerance) {
                        self.canvas_stale = true;
                        self.preview_stale = true;
                    }
                }
            }
            Tool::Erase => {
                if started {
                    self.remember();
                }
                let from = if started { at } else { self.drag.unwrap_or(at) };
                if ops::erase(&mut self.image, pixel(from), pixel(at), self.brush) {
                    self.canvas_stale = true;
                    self.preview_stale = true;
                }
                self.drag = Some(at);
            }
        }
    }

    fn released(&mut self) {
        if self.tool == Tool::Crop && !self.crop.usable() {
            self.crop = Crop::default();
            self.preview_stale = true;
        }
        self.drag = None;
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Start,
    Choosing(Receiver<Vec<PathBuf>>),
    Reading(Receiver<Option<RgbaImage>>),
    Failed,
    Editing(Box<Editing>),
}

/// The open dialog.
#[derive(Default)]
pub(crate) struct Maker {
    stage: Stage,
}

/// What the dialog wants this frame.
#[derive(Debug, Default)]
pub(crate) struct Output {
    pub closed: bool,
    pub made: Option<OwnSticker>,
}

/// The picture of a file, upright and at the working size.
fn open(path: &std::path::Path) -> Option<RgbaImage> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let mut decoder = crate::picture::decoder_within(&bytes, crate::picture::OWN).ok()?;
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        image.apply_orientation(o);
    }
    Some(ops::working(&image))
}

fn read(path: PathBuf, ctx: &Context) -> Receiver<Option<RgbaImage>> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("zalor-sticker-maker".into())
        .spawn(move || {
            let _ = tx.send(open(&path));
            ctx.request_repaint();
        });
    if let Err(e) = spawned {
        log::warn!("cannot read a picture for a sticker: {e}");
    }
    rx
}

impl Maker {
    #[cfg(test)]
    pub(crate) fn with_image(image: RgbaImage) -> Self {
        Self {
            stage: Stage::Editing(Box::new(Editing::new(image))),
        }
    }

    /// Takes what the file dialog and the reading thread have answered.
    fn poll(&mut self, ctx: &Context) {
        let wait = || ctx.request_repaint_after(Duration::from_millis(100));
        match &self.stage {
            Stage::Choosing(rx) => match rx.try_recv() {
                Ok(paths) => {
                    self.stage = match paths.into_iter().next() {
                        Some(path) => Stage::Reading(read(path, ctx)),
                        None => Stage::Start,
                    };
                }
                Err(TryRecvError::Disconnected) => self.stage = Stage::Start,
                Err(TryRecvError::Empty) => wait(),
            },
            Stage::Reading(rx) => match rx.try_recv() {
                Ok(Some(image)) => self.stage = Stage::Editing(Box::new(Editing::new(image))),
                Ok(None) | Err(TryRecvError::Disconnected) => self.stage = Stage::Failed,
                Err(TryRecvError::Empty) => wait(),
            },
            _ => {}
        }
    }

    pub fn show(&mut self, ctx: &Context) -> Output {
        self.poll(ctx);
        let mut out = Output::default();
        let window = ctx.content_rect().size();
        let beside = window.y < LOW && window.x >= WIDE;
        let (choice, closed) = modal::show_form(
            ctx,
            "zalor-sticker-maker",
            t("maker.title"),
            if beside { WIDE } else { WIDTH },
            true,
            self,
            |ui, me| me.body(ui, beside),
            |ui, me| {
                let ready = matches!(&me.stage, Stage::Editing(e) if !e.empty);
                Footer::new(t("maker.save")).enabled(ready).show(ui)
            },
        );
        out.closed = closed || choice == Some(Choice::Cancel);
        if choice == Some(Choice::Confirm)
            && let Stage::Editing(e) = &mut self.stage
        {
            match ops::encode(&e.image, e.crop, e.outline) {
                Some((png, width, height)) => {
                    let now = crate::time_fmt::now().0;
                    out.made = Some(OwnSticker {
                        id: u64::try_from(now).unwrap_or(0),
                        width,
                        height,
                        png: png.into(),
                    });
                    out.closed = true;
                }
                None => e.empty = true,
            }
        }
        out
    }

    fn body(&mut self, ui: &mut Ui, beside: bool) {
        let p = theme::palette(ui);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(crate::tokens::pad::XL, 0))
            .show(ui, |ui| {
                ui.add_space(space::L);
                match &mut self.stage {
                    Stage::Editing(e) => editor(ui, e, beside),
                    Stage::Reading(_) => loading::show(ui, Some(t("maker.loading"))),
                    stage => {
                        ui.vertical_centered(|ui| {
                            if matches!(stage, Stage::Failed) {
                                ui.label(RichText::new(t("maker.failed")).color(p.error));
                            }
                            ui.add(egui::Label::new(t("sticker.made_note")).wrap());
                            ui.add_space(space::M);
                            let busy = matches!(stage, Stage::Choosing(_));
                            if Button::primary(t("maker.choose"))
                                .enabled(!busy)
                                .show(ui)
                                .clicked()
                            {
                                *stage = Stage::Choosing(spawn_dialog(PickKind::Photos));
                            }
                        });
                    }
                }
                ui.add_space(space::L);
            });
    }
}

fn editor(ui: &mut Ui, e: &mut Editing, beside: bool) {
    if beside {
        ui.horizontal_top(|ui| {
            let half = (ui.available_width() - space::XL) / 2.0;
            ui.allocate_ui(vec2(half, 0.0), |ui| {
                ui.set_width(half);
                canvas(ui, e, CHROME_BESIDE);
            });
            ui.add_space(space::XL);
            ui.vertical(|ui| {
                chooser(ui, e);
                controls(ui, e);
            });
        });
    } else {
        chooser(ui, e);
        canvas(ui, e, CHROME);
        controls(ui, e);
    }
}

/// The tool, and what to do with it.
fn chooser(ui: &mut Ui, e: &mut Editing) {
    let p = theme::palette(ui);
    let tools = [
        (Tool::Crop, t("maker.crop")),
        (Tool::Colour, t("maker.by_color")),
        (Tool::Erase, t("maker.erase")),
    ];
    tabs::show_wrapped(ui, "sticker-maker-tool", &tools, &mut e.tool);
    ui.add_space(space::S);
    let hint = t(match e.tool {
        Tool::Crop => "maker.crop_hint",
        Tool::Colour => "maker.color_hint",
        Tool::Erase => "maker.erase_hint",
    });
    ui.add(
        egui::Label::new(
            RichText::new(hint)
                .size(text::SMALL)
                .color(p.text_secondary),
        )
        .wrap(),
    );
    ui.add_space(space::S);
}

fn controls(ui: &mut Ui, e: &mut Editing) {
    ui.add_space(space::M);
    match e.tool {
        Tool::Crop => {}
        Tool::Colour => {
            let label = ui.label(t("maker.tolerance"));
            ui.spacing_mut().slider_width = ui.available_width();
            ui.add(egui::Slider::new(&mut e.tolerance, 0..=128).show_value(false))
                .labelled_by(label.id);
        }
        Tool::Erase => {
            let label = ui.label(t("maker.brush"));
            ui.spacing_mut().slider_width = ui.available_width();
            ui.add(egui::Slider::new(&mut e.brush, 4.0..=64.0).show_value(false))
                .labelled_by(label.id);
        }
    }
    let outline = Checkbox::new(
        egui::Id::unique("sticker-maker-outline"),
        e.outline,
        t("maker.outline"),
    );
    if outline.show(ui).clicked() {
        e.outline = !e.outline;
        e.preview_stale = true;
    }
    ui.add_space(space::S);
    ui.horizontal_wrapped(|ui| {
        if Button::secondary(t("maker.undo"))
            .enabled(!e.undo.is_empty())
            .show(ui)
            .clicked()
        {
            e.undo();
        }
        if Button::secondary(t("maker.reset")).show(ui).clicked() {
            e.start_over();
        }
    });
    preview(ui, e);
}

fn color_image(image: &RgbaImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, image.as_raw())
}

fn upload(ctx: &Context, slot: &mut Option<TextureHandle>, name: &str, image: &RgbaImage) {
    match slot {
        Some(t) => t.set(color_image(image), TextureOptions::LINEAR),
        None => {
            *slot = crate::texture::load(ctx, name, color_image(image), TextureOptions::LINEAR);
        }
    }
}

/// The squares behind what is clear.
fn checks(ui: &Ui, rect: Rect) {
    let p = theme::palette(ui);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 0.0, p.page_bg);
    let mut y = rect.top();
    let mut odd = false;
    while y < rect.bottom() {
        let mut x = rect.left() + if odd { CHECK } else { 0.0 };
        while x < rect.right() {
            painter.rect_filled(
                Rect::from_min_size(pos2(x, y), vec2(CHECK, CHECK)),
                0.0,
                p.divider,
            );
            x += 2.0 * CHECK;
        }
        y += CHECK;
        odd = !odd;
    }
}

fn canvas(ui: &mut Ui, e: &mut Editing, chrome: f32) {
    if std::mem::take(&mut e.canvas_stale) {
        upload(ui.ctx(), &mut e.canvas, "sticker-maker", &e.image);
    }
    let (w, h) = (e.image.width() as f32, e.image.height() as f32);
    let room = (ui.ctx().content_rect().height() - chrome).max(140.0);
    let scale = (ui.available_width() / w).min(room / h);
    let size = vec2(w * scale, h * scale);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
    let rect = Rect::from_center_size(row.center(), size);
    let response = ui.interact(
        rect,
        egui::Id::unique("sticker-maker-canvas"),
        Sense::click_and_drag(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, t("maker.title")));
    let fraction = |at: egui::Pos2| {
        let v = (at - rect.min) / rect.size();
        (v.x.clamp(0.0, 1.0), v.y.clamp(0.0, 1.0))
    };
    let now = response.interact_pointer_pos().map(fraction);
    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).map(fraction);
        if let Some(at) = origin.or(now) {
            e.pointer(at, true);
        }
        if let Some(at) = now {
            e.pointer(at, false);
        }
    } else if response.dragged() {
        if let Some(at) = now {
            e.pointer(at, false);
        }
    } else if response.clicked()
        && let Some(at) = now
    {
        e.pointer(at, true);
        e.released();
    }
    if response.drag_stopped() {
        e.released();
    }
    checks(ui, rect);
    if let Some(texture) = &e.canvas {
        egui::Image::new(texture).paint_at(ui, rect);
    }
    let p = theme::palette(ui);
    if e.crop != Crop::default() {
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * rect.size();
        let kept = Rect::from_min_max(at(e.crop.left, e.crop.top), at(e.crop.right, e.crop.bottom));
        ui.painter().rect_stroke(
            kept,
            CornerRadius::same(radius::HAIR),
            Stroke::new(2.0, p.primary),
            StrokeKind::Middle,
        );
    }
    crate::components::focus_ring(ui, &response, rect, radius::HAIR, p.primary);
}

fn preview(ui: &mut Ui, e: &mut Editing) {
    // Worked out when the pointer lets go: it looks at every pixel.
    if e.preview_stale && e.drag.is_none() {
        e.preview_stale = false;
        let picture = ops::render(&e.image, e.crop, e.outline, ops::OUT_SIDE);
        e.empty = picture.is_none();
        if let Some(picture) = picture {
            upload(ui.ctx(), &mut e.preview, "sticker-maker-preview", &picture);
        } else {
            e.preview = None;
        }
    }
    let p = theme::palette(ui);
    if e.empty {
        ui.label(RichText::new(t("maker.empty")).color(p.error));
        return;
    }
    if let Some(texture) = &e.preview {
        ui.add_space(space::M);
        ui.vertical_centered(|ui| {
            let size = texture.size_vec2();
            let size = size * (PREVIEW / size.x.max(size.y)).min(1.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            checks(ui, rect);
            egui::Image::new(texture).paint_at(ui, rect);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A dark square on white.
    fn editing() -> Editing {
        Editing::new(RgbaImage::from_fn(40, 40, |x, y| {
            if (10..30).contains(&x) && (10..30).contains(&y) {
                Rgba([20, 20, 20, 255])
            } else {
                Rgba([255, 255, 255, 255])
            }
        }))
    }

    #[test]
    fn each_tool_changes_the_picture_and_undo_takes_it_back() {
        let mut e = editing();
        e.tool = Tool::Colour;
        e.pointer((0.0, 0.0), true);
        e.released();
        assert_eq!(e.image.get_pixel(0, 0)[3], 0);
        e.tool = Tool::Erase;
        e.brush = 4.0;
        e.pointer((0.5, 0.5), true);
        e.released();
        assert_eq!(e.image.get_pixel(20, 20)[3], 0);
        e.tool = Tool::Crop;
        e.pointer((0.2, 0.2), true);
        e.pointer((0.8, 0.8), false);
        e.released();
        assert_eq!(e.crop, Crop::between((0.2, 0.2), (0.8, 0.8)));
        e.undo();
        assert_eq!(e.crop, Crop::default());
        e.undo();
        assert_eq!(e.image.get_pixel(20, 20)[3], 255);
        e.undo();
        assert_eq!(e.image, e.original);
    }

    #[test]
    fn a_press_without_a_drag_crops_nothing() {
        let mut e = editing();
        e.pointer((0.5, 0.5), true);
        e.released();
        assert_eq!(e.crop, Crop::default());
    }
}
