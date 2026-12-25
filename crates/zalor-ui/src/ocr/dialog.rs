//! The text of pictures that are not in the viewer (a screenshot, scanned pages): a dialog
//! with the text to select, copy and act on.

use std::sync::{Arc, Mutex, PoisonError};

use egui::{Context, Id, vec2};
use image::RgbaImage;

use super::{Job, Pages, actions, engine, failure, marks_note, text_of};
use crate::components::button::Button;
use crate::components::note;
use crate::i18n::t;
use crate::modal;
use crate::tokens::{pad, space};

enum Status {
    Reading(Job),
    Done(Pages),
}

type Shared = Arc<Mutex<Status>>;

fn id() -> Id {
    Id::unique("zalor-ocr-dialog")
}

/// Reads the pictures `load` makes (off the UI thread) and shows their text.
pub(crate) fn open(ctx: &Context, load: impl FnOnce() -> Vec<RgbaImage> + Send + 'static) {
    let Some(engine) = engine(ctx) else {
        return;
    };
    let job = Job::start(ctx, engine, move || Some(load()));
    let shared = Arc::new(Mutex::new(Status::Reading(job)));
    ctx.data_mut(|d| d.insert_temp::<Shared>(id(), shared));
}

pub(crate) fn close(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Shared>(id()));
}

/// Draws the dialog if it is open. Call after what opens it, so that it lies over it.
pub(crate) fn show(ctx: &Context) {
    let Some(shared) = ctx.data(|d| d.get_temp::<Shared>(id())) else {
        return;
    };
    let mut status = shared.lock().unwrap_or_else(PoisonError::into_inner);
    if let Status::Reading(job) = &*status
        && let Some(done) = job.poll(ctx)
    {
        *status = Status::Done(done);
    }
    let note = engine(ctx).and_then(|e| marks_note(e.info()));
    let read = match &*status {
        Status::Done(Ok(pages)) => Some(text_of(pages)).filter(|t| !t.is_empty()),
        _ => None,
    };
    let screen = ctx.content_rect().size();
    let width = modal::fit_width(520.0, screen.x);
    let done = std::cell::Cell::new(false);
    let ((), closed) = modal::show_pinned(
        ctx,
        "zalor-ocr-text",
        t("ocr.title"),
        width,
        true,
        |ui, _| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(pad::XL, pad::M))
                .show(ui, |ui| {
                    ui.set_width((width - 2.0 * f32::from(pad::XL)).max(64.0));
                    match (&*status, &read) {
                        (Status::Reading(_), _) => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(t("ocr.reading"));
                            });
                        }
                        (Status::Done(Err(e)), _) => {
                            note::error(ui, failure(e));
                        }
                        (_, None) => {
                            note::muted(ui, t("ocr.none"));
                        }
                        (_, Some(read)) => {
                            ui.add(egui::Label::new(read).selectable(true).wrap());
                            // Before the buttons it warns about.
                            if let Some(words) = note {
                                ui.add_space(space::S);
                                note::muted(ui, words);
                            }
                            ui.add_space(space::M);
                            done.set(done.get() | actions::show(ui, &actions::actions(read)));
                        }
                    }
                });
        },
        |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 0.0),
                egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    ui.add_space(f32::from(pad::XL));
                    if let Some(read) = &read
                        && Button::primary(t("ocr.copy_all")).show(ui).clicked()
                    {
                        ui.ctx().copy_text(read.clone());
                    }
                    done.set(done.get() | Button::text(t("common.close")).show(ui).clicked());
                },
            );
        },
    );
    drop(status);
    if closed || done.get() {
        close(ctx);
    }
}
