//! The photo editor shown before a photo is sent (Zalo Android's editor, the desktop part of
//! it): crop, rotate, flip, pen, lines, arrows and shapes, mosaic and blur, styled text, emoji
//! stickers and filters, every step of it undone and redone.

use crate::tokens::{pad, space};
use egui::{Color32, Context, Key, Modifiers, Pos2, Rect, Sense, Stroke, TextureHandle, Ui, vec2};
use image::{RgbaImage, imageops};

use super::annotate::{self, Mark, Point, Tool};
use super::capture;
use super::edit_ops::{self, Filter, Stamp, TextStyle};
use super::history::{History, Step};
use crate::components::button::Button;
use crate::components::dialog::{Choice, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::menu_body;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::modal;
use crate::tokens::radius;

/// The least height the picture is drawn at.
const MIN_PREVIEW: f32 = 120.0;
const COLORS: [Color32; 5] = [
    Color32::from_rgb(230, 40, 40),
    Color32::from_rgb(255, 200, 0),
    Color32::from_rgb(0, 104, 255),
    Color32::BLACK,
    Color32::WHITE,
];
const STICKERS: [&str; 12] = [
    "😀", "😂", "😍", "😎", "😢", "👍", "👎", "❤️", "🔥", "🎉", "✅", "❌",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTool {
    Crop,
    Pen,
    Line,
    Arrow,
    Box,
    Ellipse,
    Pixelate,
    Blur,
    Text,
    Sticker,
}

impl EditTool {
    const ALL: [(Self, &'static str); 10] = [
        (Self::Crop, "editor.crop"),
        (Self::Pen, "attach.tool_pen"),
        (Self::Line, "editor.line"),
        (Self::Arrow, "attach.tool_arrow"),
        (Self::Box, "attach.tool_box"),
        (Self::Ellipse, "editor.ellipse"),
        (Self::Pixelate, "editor.pixelate"),
        (Self::Blur, "editor.blur"),
        (Self::Text, "editor.text"),
        (Self::Sticker, "editor.sticker"),
    ];

    /// The mark a drag draws; `None` for the tools that place something with a tap.
    fn mark(self) -> Option<Tool> {
        match self {
            Self::Pen => Some(Tool::Pen),
            Self::Line => Some(Tool::Line),
            Self::Arrow => Some(Tool::Arrow),
            Self::Ellipse => Some(Tool::Ellipse),
            Self::Crop | Self::Box | Self::Pixelate | Self::Blur => Some(Tool::Box),
            Self::Text | Self::Sticker => None,
        }
    }
}

/// How thick a stroke and how big a text or sticker is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

impl Size {
    const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    fn key(self) -> &'static str {
        match self {
            Self::Small => "editor.size_small",
            Self::Medium => "editor.size_medium",
            Self::Large => "editor.size_large",
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a few dozen pixels"
    )]
    fn of(self, medium: u32) -> u32 {
        let factor = match self {
            Self::Small => 0.6,
            Self::Medium => 1.0,
            Self::Large => 2.0,
        };
        (medium as f32 * factor).round().max(1.0) as u32
    }
}

pub enum EditOutcome {
    Open,
    Cancel,
    /// The finished picture.
    Done(RgbaImage),
}

pub struct EditorDialog {
    history: History,
    texture: Option<TextureHandle>,
    tool: EditTool,
    color: Color32,
    size: Size,
    style: TextStyle,
    sticker: &'static str,
    /// The stroke or selection being dragged.
    mark: Option<Mark>,
    /// Where a text or sticker is being held before it is put down.
    holding: Option<Point>,
    text: String,
}

impl EditorDialog {
    pub fn new(image: RgbaImage) -> Self {
        Self {
            history: History::new(edit_ops::working_copy(image)),
            texture: None,
            tool: EditTool::Pen,
            color: COLORS[0],
            size: Size::Medium,
            style: TextStyle::Plain,
            sticker: STICKERS[0],
            mark: None,
            holding: None,
            text: String::new(),
        }
    }

    pub fn image(&self) -> &RgbaImage {
        self.history.image()
    }

    fn step(&mut self, ctx: &Context, step: Step) {
        self.history.push(ctx, step);
        self.texture = None;
    }

    pub fn undo(&mut self, ctx: &Context) {
        self.history.undo(ctx);
        self.texture = None;
    }

    pub fn redo(&mut self, ctx: &Context) {
        self.history.redo(ctx);
        self.texture = None;
    }

    pub fn rotate_left(&mut self, ctx: &Context) {
        self.step(ctx, Step::RotateLeft);
    }

    pub fn rotate_right(&mut self, ctx: &Context) {
        self.step(ctx, Step::RotateRight);
    }

    pub fn flip(&mut self, ctx: &Context) {
        self.step(ctx, Step::Flip);
    }

    pub fn filter(&mut self, ctx: &Context, filter: Filter) {
        self.step(ctx, Step::Filter(filter));
    }

    /// Finishes a drag with the current tool.
    fn commit(&mut self, ctx: &Context, mark: Mark) {
        let (w, h) = self.image().dimensions();
        if let (EditTool::Crop | EditTool::Pixelate | EditTool::Blur, Mark::Box(a, b)) =
            (self.tool, &mark)
        {
            let Some(r) =
                capture::selection(*a, *b, (w, h)).filter(|r| r.width > 1 && r.height > 1)
            else {
                return;
            };
            let step = match self.tool {
                EditTool::Crop => Step::Crop(r),
                EditTool::Pixelate => Step::Pixelate(r),
                _ => Step::Blur(r),
            };
            self.step(ctx, step);
            return;
        }
        let width = self.size.of(annotate::stroke_width(w, h));
        let color = self.color;
        self.step(ctx, Step::Stroke { mark, color, width });
    }

    /// What a tap with the text or sticker tool puts down; `None` with nothing typed.
    fn stamp(&self) -> Option<Stamp> {
        let (w, h) = self.image().dimensions();
        #[expect(clippy::cast_precision_loss, reason = "picture sizes are small")]
        let height = self.size.of(edit_ops::text_height(w, h)) as f32;
        if self.tool == EditTool::Sticker {
            return Some(Stamp {
                text: self.sticker.to_owned(),
                height: height * 2.5,
                color: crate::tokens::overlay::FG,
                style: TextStyle::Plain,
                centred: true,
            });
        }
        let text = self.text.trim();
        (!text.is_empty()).then(|| Stamp {
            text: text.to_owned(),
            height,
            color: self.color,
            style: self.style,
            centred: true,
        })
    }

    fn place(&mut self, ctx: &Context, at: Point) {
        if let Some(stamp) = self.stamp() {
            self.step(ctx, Step::Stamp(stamp, at));
        }
    }

    /// Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y, when no text is being typed.
    fn keys(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (redo, undo) = ctx.input_mut(|i| {
            let command = Modifiers::COMMAND;
            let shifted = command | Modifiers::SHIFT;
            (
                i.consume_key(shifted, Key::Z) | i.consume_key(command, Key::Y),
                i.consume_key(command, Key::Z),
            )
        });
        if redo {
            self.redo(ctx);
        } else if undo {
            self.undo(ctx);
        }
    }

    pub fn show(&mut self, ctx: &Context, done_label: &str) -> EditOutcome {
        self.keys(ctx);
        let screen = ctx.content_rect().size();
        let width = modal::fit_width((screen.x * 0.9).clamp(320.0, 1600.0), screen.x);
        if self.texture.is_none() {
            let image = self.history.image();
            let (w, h) = image.dimensions();
            let preview = if w.max(h) > 2048 {
                let scale = |side: u32| (side * 2048 / w.max(h)).max(1);
                imageops::thumbnail(image, scale(w), scale(h))
            } else {
                image.clone()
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
            Some(Choice::Confirm) => outcome = EditOutcome::Done(self.image().clone()),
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
            let tools = EditTool::ALL.map(|(tool, key)| (tool, t(key)));
            Dropdown::new("editor-tool", t("editor.tool")).show(ui, &tools, &mut self.tool);
            self.actions(ui);
        });
        match self.tool {
            EditTool::Pen
            | EditTool::Line
            | EditTool::Arrow
            | EditTool::Box
            | EditTool::Ellipse => {
                ui.horizontal_wrapped(|ui| {
                    self.size_choice(ui);
                    self.color_block(ui);
                });
            }
            EditTool::Text => {
                ui.horizontal_wrapped(|ui| {
                    self.size_choice(ui);
                    let styles = TextStyle::ALL.map(|s| (s, t(s.key())));
                    Dropdown::new("editor-style", t("editor.style")).show(
                        ui,
                        &styles,
                        &mut self.style,
                    );
                    self.color_block(ui);
                });
                TextField::new("editor-text", &mut self.text)
                    .hint(t("editor.text_hint"))
                    .show(ui);
            }
            EditTool::Sticker => {
                ui.horizontal_wrapped(|ui| {
                    self.size_choice(ui);
                });
                self.stickers(ui);
            }
            EditTool::Crop | EditTool::Pixelate | EditTool::Blur => {}
        }
    }

    fn actions(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if Button::secondary(t("attach.undo_mark"))
            .enabled(self.history.can_undo())
            .show(ui)
            .clicked()
        {
            self.undo(&ctx);
        }
        if Button::secondary(t("editor.redo"))
            .enabled(self.history.can_redo())
            .show(ui)
            .clicked()
        {
            self.redo(&ctx);
        }
        if Button::secondary(t("editor.rotate_left"))
            .show(ui)
            .clicked()
        {
            self.rotate_left(&ctx);
        }
        if Button::secondary(t("editor.rotate_right"))
            .show(ui)
            .clicked()
        {
            self.rotate_right(&ctx);
        }
        if Button::secondary(t("editor.flip")).show(ui).clicked() {
            self.flip(&ctx);
        }
        let filters = Button::secondary(t("editor.filters")).show(ui);
        egui::Popup::menu(&filters).show(|ui| {
            menu_body(ui, |ui| {
                for f in Filter::ALL {
                    if crate::components::menu::entry(ui, crate::icons::IMAGE, t(f.key())).clicked()
                    {
                        self.filter(&ctx, f);
                        ui.close();
                    }
                }
            });
        });
    }

    fn size_choice(&mut self, ui: &mut Ui) {
        let sizes = Size::ALL.map(|s| (s, t(s.key())));
        Dropdown::new("editor-size", t("editor.size")).show(ui, &sizes, &mut self.size);
    }

    /// The colours, as one block so that a row never breaks between two of them.
    fn color_block(&mut self, ui: &mut Ui) {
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
    }

    fn stickers(&mut self, ui: &mut Ui) {
        let side = crate::input_mode::target(ui.ctx(), 32.0);
        ui.horizontal_wrapped(|ui| {
            for emoji in STICKERS {
                let response = crate::emoji_art::button(ui, emoji, side * 0.7, side);
                if self.sticker == emoji {
                    ui.painter().rect_stroke(
                        response.rect,
                        radius::SMALL,
                        Stroke::new(2.0, crate::theme::palette(ui).primary),
                        egui::StrokeKind::Inside,
                    );
                }
                if response.clicked() {
                    self.sticker = emoji;
                }
            }
        });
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
        let (w, h) = self.image().dimensions();
        #[expect(clippy::cast_precision_loss, reason = "picture sizes are small")]
        let aspect = h as f32 / w.max(1) as f32;
        // What the tools and the footer leave, and never too small to draw on.
        let max_height = room.max(MIN_PREVIEW);
        let mut size = vec2(width, width * aspect);
        if size.y > max_height {
            size = vec2(max_height / aspect.max(f32::EPSILON), max_height);
        }
        let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK | Sense::DRAG);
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
        let Some(tool) = self.tool.mark() else {
            // Text and stickers follow the finger and are put down where it lifts.
            if response.is_pointer_button_down_on() {
                self.holding = pointer;
            }
            if response.clicked() || response.drag_stopped() {
                if let Some(at) = pointer.or(self.holding) {
                    self.place(ui.ctx(), at);
                }
                self.holding = None;
            } else if let Some(at) = self.holding {
                let at = rect.min + vec2(at.0 * rect.width(), at.1 * rect.height());
                for (dx, dy) in [(14.0, 0.0), (0.0, 14.0)] {
                    ui.painter().line_segment(
                        [at - vec2(dx, dy), at + vec2(dx, dy)],
                        Stroke::new(2.0, crate::tokens::overlay::FG),
                    );
                }
            }
            return;
        };
        if response.drag_started()
            && let Some(p) = pointer
        {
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
                EditTool::Crop | EditTool::Pixelate | EditTool::Blur => crate::tokens::overlay::FG,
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
            self.commit(ui.ctx(), mark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn drawn(ctx: &Context, editor: &mut EditorDialog, tool: EditTool, mark: Mark) {
        editor.tool = tool;
        editor.commit(ctx, mark);
    }

    #[test]
    fn steps_change_the_picture_and_undo_and_redo_walk_them() {
        let ctx = Context::default();
        let original = RgbaImage::from_fn(40, 20, |x, _| Rgba([(x * 6) as u8, 0, 0, 255]));
        let mut editor = EditorDialog::new(original.clone());
        editor.rotate_right(&ctx);
        assert_eq!(editor.image().dimensions(), (20, 40));
        editor.flip(&ctx);
        editor.filter(&ctx, Filter::Gray);
        drawn(
            &ctx,
            &mut editor,
            EditTool::Crop,
            Mark::Box((0.0, 0.0), (0.5, 0.5)),
        );
        assert_eq!(editor.image().dimensions(), (10, 20));
        // A click is not a crop.
        drawn(
            &ctx,
            &mut editor,
            EditTool::Crop,
            Mark::Box((0.5, 0.5), (0.5, 0.5)),
        );
        assert_eq!(editor.image().dimensions(), (10, 20));
        editor.color = COLORS[2];
        drawn(
            &ctx,
            &mut editor,
            EditTool::Pen,
            Mark::Pen(vec![(0.0, 0.5), (1.0, 0.5)]),
        );
        assert_eq!(editor.image().get_pixel(5, 10).0, [0, 104, 255, 255]);
        let finished = editor.image().clone();
        for _ in 0..5 {
            editor.undo(&ctx);
        }
        assert_eq!(editor.image(), &original);
        editor.undo(&ctx);
        assert_eq!(editor.image(), &original);
        for _ in 0..6 {
            editor.redo(&ctx);
        }
        assert_eq!(editor.image(), &finished);
        // A new step drops what was undone.
        editor.undo(&ctx);
        editor.flip(&ctx);
        assert!(!editor.history.can_redo());
    }

    #[test]
    fn every_tool_draws_and_text_and_stickers_are_placed() {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let black = RgbaImage::from_pixel(300, 200, Rgba([0, 0, 0, 255]));
        let mut editor = EditorDialog::new(black);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for (tool, _) in EditTool::ALL {
                editor.tool = tool;
                assert!(matches!(editor.show(ui.ctx(), "Send"), EditOutcome::Open));
            }
            let before = editor.image().clone();
            editor.tool = EditTool::Text;
            editor.place(ui.ctx(), (0.5, 0.5));
            assert_eq!(editor.image(), &before, "nothing typed");
            editor.text = "hi".into();
            editor.place(ui.ctx(), (0.5, 0.5));
            assert_ne!(editor.image(), &before);
            let with_text = editor.image().clone();
            editor.tool = EditTool::Sticker;
            editor.place(ui.ctx(), (0.25, 0.5));
            assert_ne!(editor.image(), &with_text);
            editor.size = Size::Large;
            editor.color = COLORS[4];
            for (tool, mark) in [
                (EditTool::Line, Mark::Line((0.0, 0.0), (1.0, 0.0))),
                (EditTool::Ellipse, Mark::Ellipse((0.1, 0.1), (0.9, 0.9))),
                (EditTool::Blur, Mark::Box((0.0, 0.0), (0.5, 0.5))),
                (EditTool::Pixelate, Mark::Box((0.5, 0.5), (1.0, 1.0))),
            ] {
                drawn(ui.ctx(), &mut editor, tool, mark);
            }
        });
        out.textures_delta.clear();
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
