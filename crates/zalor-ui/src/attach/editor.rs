//! The photo editor shown before a photo is sent (Zalo Android's editor, the desktop part of
//! it): crop, rotate, flip, pen, box, arrow, mosaic, text and filters, with undo. Every step is
//! painted into the picture at once.

use crate::tokens::{pad, space};
use egui::{Color32, Context, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, vec2};
use image::{Rgba, RgbaImage, imageops};

use super::annotate::{self, Mark, Point, Tool};
use super::capture;
use super::edit_ops::{self, Filter};
use crate::components::button::Button;
use crate::components::dialog::{Choice, Footer};
use crate::components::menu_body;
use crate::components::radio::Radio;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::modal;
use crate::tokens::radius;

/// Undo steps kept (each is a whole picture).
const UNDO_MAX: usize = 8;

/// The least height the picture is drawn at.
const MIN_PREVIEW: f32 = 120.0;
const COLORS: [Color32; 5] = [
    Color32::from_rgb(230, 40, 40),
    Color32::from_rgb(255, 200, 0),
    Color32::from_rgb(0, 104, 255),
    Color32::BLACK,
    Color32::WHITE,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTool {
    Crop,
    Pen,
    Box,
    Arrow,
    Blur,
    Text,
}

impl EditTool {
    const ALL: [(Self, &'static str); 6] = [
        (Self::Crop, "editor.crop"),
        (Self::Pen, "attach.tool_pen"),
        (Self::Box, "attach.tool_box"),
        (Self::Arrow, "attach.tool_arrow"),
        (Self::Blur, "editor.blur"),
        (Self::Text, "editor.text"),
    ];
}

pub enum EditOutcome {
    Open,
    Cancel,
    /// The finished picture.
    Done(RgbaImage),
}

pub struct EditorDialog {
    image: RgbaImage,
    undo: Vec<RgbaImage>,
    texture: Option<TextureHandle>,
    tool: EditTool,
    color: Color32,
    /// The stroke or selection being dragged.
    mark: Option<Mark>,
    text: String,
}

impl EditorDialog {
    pub fn new(image: RgbaImage) -> Self {
        Self {
            image: edit_ops::working_copy(image),
            undo: Vec::new(),
            texture: None,
            tool: EditTool::Pen,
            color: COLORS[0],
            mark: None,
            text: String::new(),
        }
    }

    pub fn image(&self) -> &RgbaImage {
        &self.image
    }

    /// Replaces the picture, keeping the old one for undo.
    fn change(&mut self, image: RgbaImage) {
        self.undo.push(std::mem::replace(&mut self.image, image));
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.texture = None;
    }

    pub fn undo(&mut self) {
        if let Some(image) = self.undo.pop() {
            self.image = image;
            self.texture = None;
        }
    }

    pub fn rotate_left(&mut self) {
        self.change(imageops::rotate270(&self.image));
    }

    pub fn rotate_right(&mut self) {
        self.change(imageops::rotate90(&self.image));
    }

    pub fn flip(&mut self) {
        self.change(imageops::flip_horizontal(&self.image));
    }

    pub fn filter(&mut self, filter: Filter) {
        self.change(filter.apply(&self.image));
    }

    /// Finishes a drag from `a` to `b` (fractions of the picture) with the current tool.
    fn commit(&mut self, mark: &Mark) {
        if let (EditTool::Crop | EditTool::Blur, Mark::Box(a, b)) = (self.tool, mark) {
            let Some(r) = capture::selection(*a, *b, self.image.dimensions())
                .filter(|r| r.width > 1 && r.height > 1)
            else {
                return;
            };
            if self.tool == EditTool::Crop {
                self.change(edit_ops::crop(&self.image, r));
            } else {
                self.change(edit_ops::pixelate(&self.image, r));
            }
            return;
        }
        let [r, g, b, _] = self.color.to_array();
        let color = Rgba([r, g, b, 255]);
        let painted = annotate::apply_colored(&self.image, std::slice::from_ref(mark), color);
        self.change(painted);
    }

    /// Puts the typed text with its top left corner at `at`.
    fn place_text(&mut self, ctx: &Context, at: Point) {
        let text = self.text.trim();
        if text.is_empty() {
            return;
        }
        let mut image = self.image.clone();
        edit_ops::draw_text(ctx, &mut image, text, at, self.color);
        self.change(image);
    }

    pub fn show(&mut self, ctx: &Context, done_label: &str) -> EditOutcome {
        let screen = ctx.content_rect().size();
        let width = modal::fit_width((screen.x * 0.9).clamp(320.0, 1600.0), screen.x);
        if self.texture.is_none() {
            let (w, h) = self.image.dimensions();
            let preview = if w.max(h) > 2048 {
                let scale = |side: u32| (side * 2048 / w.max(h)).max(1);
                imageops::thumbnail(&self.image, scale(w), scale(h))
            } else {
                self.image.clone()
            };
            let size = [preview.width() as usize, preview.height() as usize];
            self.texture = crate::texture::load(
                ctx,
                "zalor-photo-editor",
                egui::ColorImage::from_rgba_unmultiplied(size, preview.as_raw()),
                egui::TextureOptions::LINEAR,
            );
        }
        // An empty picture has nothing to edit.
        let Some(texture) = self.texture.as_ref().map(TextureHandle::id) else {
            return EditOutcome::Cancel;
        };
        let mut outcome = EditOutcome::Open;
        let inner = (width - 32.0).max(64.0);
        let mut choice = None;
        let ((), closed) = modal::show_pinned(
            ctx,
            "zalor-photo-editor",
            t("editor.title"),
            width,
            true,
            |ui, room| {
                let top = ui.cursor().min.y;
                ui.add_space(space::M);
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(pad::XL, 0))
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        if modal::is_low(room, inner) {
                            // On a phone held sideways the tools would leave the picture a
                            // strip, so it goes beside them.
                            ui.horizontal_top(|ui| {
                                let tools = modal::side_column(inner);
                                ui.vertical(|ui| {
                                    ui.set_width(tools);
                                    self.toolbar(ui);
                                });
                                let width = ui.available_width();
                                self.preview(ui, texture, width, room - space::M);
                            });
                        } else {
                            self.toolbar(ui);
                            let left = room - (ui.cursor().min.y - top);
                            self.preview(ui, texture, inner, left);
                        }
                    });
            },
            |ui| choice = Footer::new(done_label).show(ui),
        );
        match choice {
            Some(Choice::Confirm) => outcome = EditOutcome::Done(self.image.clone()),
            Some(Choice::Cancel) => outcome = EditOutcome::Cancel,
            None => {}
        }
        if closed && matches!(outcome, EditOutcome::Open) {
            EditOutcome::Cancel
        } else {
            outcome
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (tool, key) in EditTool::ALL {
                let id = egui::Id::unique(("editor-tool", key));
                if Radio::new(id, self.tool == tool, t(key)).show(ui).clicked() {
                    self.tool = tool;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if Button::secondary(t("editor.rotate_left"))
                .show(ui)
                .clicked()
            {
                self.rotate_left();
            }
            if Button::secondary(t("editor.rotate_right"))
                .show(ui)
                .clicked()
            {
                self.rotate_right();
            }
            if Button::secondary(t("editor.flip")).show(ui).clicked() {
                self.flip();
            }
            let filters = Button::secondary(t("editor.filters")).show(ui);
            egui::Popup::menu(&filters).show(|ui| {
                menu_body(ui, |ui| {
                    for f in Filter::ALL {
                        if ui.button(t(f.key())).clicked() {
                            self.filter(f);
                            ui.close();
                        }
                    }
                });
            });
            if Button::secondary(t("attach.undo_mark"))
                .enabled(!self.undo.is_empty())
                .show(ui)
                .clicked()
            {
                self.undo();
            }
            // One block, so that the row never breaks between two colours.
            let side = crate::input_mode::target(ui.ctx(), 18.0);
            #[expect(clippy::cast_precision_loss, reason = "five colours")]
            let count = COLORS.len() as f32;
            let gaps = ui.spacing().item_spacing.x * (count - 1.0);
            let block = vec2(side * count + gaps, side);
            ui.allocate_ui_with_layout(
                block,
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    self.colors(ui, side);
                },
            );
        });
        if self.tool == EditTool::Text {
            TextField::new("editor-text", &mut self.text)
                .hint(t("editor.text_hint"))
                .show(ui);
        }
    }

    fn colors(&mut self, ui: &mut Ui, side: f32) {
        for color in COLORS {
            let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
            response.widget_info(|| {
                let [r, g, b, _] = color.to_array();
                let name = format!("#{r:02x}{g:02x}{b:02x}");
                let mut info = egui::WidgetInfo::labeled(egui::Role::Button, true, name);
                info.selected = Some(color == self.color);
                info
            });
            crate::components::focus_ring(
                ui,
                &response,
                rect,
                radius::CARD,
                ui.visuals().text_color(),
            );
            ui.painter().circle_filled(rect.center(), 7.0, color);
            let ring = if color == self.color { 2.0 } else { 0.5 };
            ui.painter().circle_stroke(
                rect.center(),
                8.5,
                Stroke::new(ring, ui.visuals().text_color()),
            );
            if response.clicked() {
                self.color = color;
            }
        }
    }

    fn preview(&mut self, ui: &mut Ui, texture: egui::TextureId, width: f32, room: f32) {
        let (w, h) = self.image.dimensions();
        #[expect(clippy::cast_precision_loss, reason = "picture sizes are small")]
        let aspect = h as f32 / w.max(1) as f32;
        // What the tools and the footer leave, and never too small to draw on.
        let max_height = room.max(MIN_PREVIEW);
        let mut size = vec2(width, width * aspect);
        if size.y > max_height {
            size = vec2(max_height / aspect.max(f32::EPSILON), max_height);
        }
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter().image(
            texture,
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            crate::tokens::overlay::UNTINTED,
        );
        let frac = |p: Pos2| {
            (
                ((p.x - rect.min.x) / rect.width()).clamp(0.0, 1.0),
                ((p.y - rect.min.y) / rect.height()).clamp(0.0, 1.0),
            )
        };
        let pointer = response.interact_pointer_pos().map(frac);
        if self.tool == EditTool::Text {
            if response.clicked()
                && let Some(p) = pointer
            {
                self.place_text(ui.ctx(), p);
            }
            return;
        }
        if response.drag_started()
            && let Some(p) = pointer
        {
            let tool = match self.tool {
                EditTool::Pen => Tool::Pen,
                EditTool::Arrow => Tool::Arrow,
                _ => Tool::Box,
            };
            self.mark = Mark::start(tool, p);
        }
        if response.dragged()
            && let Some(p) = pointer
            && let Some(mark) = &mut self.mark
        {
            mark.drag_to(p);
        }
        if let Some(mark) = &self.mark {
            let color = match self.tool {
                EditTool::Crop | EditTool::Blur => crate::tokens::overlay::FG,
                _ => self.color,
            };
            for (a, b) in mark.segments(rect.width(), rect.height()) {
                ui.painter().line_segment(
                    [rect.min + vec2(a.0, a.1), rect.min + vec2(b.0, b.1)],
                    Stroke::new(3.0, color),
                );
            }
        }
        if response.drag_stopped()
            && let Some(mark) = self.mark.take()
        {
            self.commit(&mark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_change_the_picture_and_undo_restores_it() {
        let original = RgbaImage::from_fn(40, 20, |x, _| Rgba([(x * 6) as u8, 0, 0, 255]));
        let mut editor = EditorDialog::new(original.clone());
        editor.rotate_right();
        assert_eq!(editor.image().dimensions(), (20, 40));
        editor.flip();
        editor.filter(Filter::Gray);
        editor.tool = EditTool::Crop;
        editor.commit(&Mark::Box((0.0, 0.0), (0.5, 0.5)));
        assert_eq!(editor.image().dimensions(), (10, 20));
        // A click is not a crop.
        editor.commit(&Mark::Box((0.5, 0.5), (0.5, 0.5)));
        assert_eq!(editor.image().dimensions(), (10, 20));
        editor.tool = EditTool::Pen;
        editor.color = COLORS[2];
        editor.commit(&Mark::Pen(vec![(0.0, 0.5), (1.0, 0.5)]));
        assert_eq!(editor.image().get_pixel(5, 10).0, [0, 104, 255, 255]);
        for _ in 0..5 {
            editor.undo();
        }
        assert_eq!(editor.image(), &original);
        editor.undo();
        assert_eq!(editor.image(), &original);
    }

    #[test]
    fn the_editor_draws_and_refuses_an_empty_picture() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let mut editor = EditorDialog::new(RgbaImage::new(64, 48));
        let mut empty = EditorDialog::new(RgbaImage::new(0, 0));
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(matches!(editor.show(ui.ctx(), "Send"), EditOutcome::Open));
                assert!(matches!(empty.show(ui.ctx(), "Send"), EditOutcome::Cancel));
            });
            out.textures_delta.clear();
        }
    }
}
