//! The editor's steps. The picture is the original with every step applied, so undo and redo
//! reach back to the start without keeping a copy of the picture per step.

use egui::{Color32, Context};
use image::{Rgba, RgbaImage, imageops};

use super::annotate::{self, Mark, Point};
use super::capture::PixelRect;
use super::edit_ops::{self, Filter, Stamp};

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    RotateLeft,
    RotateRight,
    Flip,
    Filter(Filter),
    Crop(PixelRect),
    Pixelate(PixelRect),
    Blur(PixelRect),
    Stroke {
        mark: Mark,
        color: Color32,
        width: u32,
    },
    Stamp(Stamp, Point),
}

impl Step {
    fn apply(&self, ctx: &Context, image: &mut RgbaImage) {
        match self {
            Self::RotateLeft => *image = imageops::rotate270(image),
            Self::RotateRight => *image = imageops::rotate90(image),
            Self::Flip => imageops::flip_horizontal_in_place(image),
            Self::Filter(f) => *image = f.apply(image),
            Self::Crop(r) => *image = edit_ops::crop(image, *r),
            Self::Pixelate(r) => *image = edit_ops::pixelate(image, *r),
            Self::Blur(r) => *image = edit_ops::blur(image, *r),
            Self::Stroke { mark, color, width } => {
                let [r, g, b, _] = color.to_array();
                annotate::stroke(
                    image,
                    std::slice::from_ref(mark),
                    Rgba([r, g, b, 255]),
                    *width,
                );
            }
            Self::Stamp(stamp, at) => edit_ops::draw_stamp(ctx, image, stamp, *at),
        }
    }
}

pub struct History {
    original: RgbaImage,
    image: RgbaImage,
    done: Vec<Step>,
    undone: Vec<Step>,
}

impl History {
    pub fn new(original: RgbaImage) -> Self {
        Self {
            image: original.clone(),
            original,
            done: Vec::new(),
            undone: Vec::new(),
        }
    }

    pub fn image(&self) -> &RgbaImage {
        &self.image
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// A new step; what was undone is gone.
    pub fn push(&mut self, ctx: &Context, step: Step) {
        step.apply(ctx, &mut self.image);
        self.done.push(step);
        self.undone.clear();
    }

    pub fn undo(&mut self, ctx: &Context) {
        let Some(step) = self.done.pop() else {
            return;
        };
        self.undone.push(step);
        self.image = self.original.clone();
        for step in &self.done {
            step.apply(ctx, &mut self.image);
        }
    }

    pub fn redo(&mut self, ctx: &Context) {
        if let Some(step) = self.undone.pop() {
            step.apply(ctx, &mut self.image);
            self.done.push(step);
        }
    }
}
