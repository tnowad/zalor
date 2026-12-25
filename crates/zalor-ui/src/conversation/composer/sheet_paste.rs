//! Pasting cells copied from a spreadsheet: the clipboard then holds both their text and a
//! picture of them, and the user picks which to paste ("Display Excel file contents",
//! the official client's `COPY_EXCEL` dialog).

use crate::tokens::pad;
use std::ops::Range;
use std::sync::Arc;

use egui::{ColorImage, Event, InputState};
use zalor_model::ConvId;

use super::{Draft, PastedImage};
use crate::app_prefs::SheetPaste;
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::i18n::t;
use crate::tokens::space;

/// The clipboard's picture, if it holds one.
pub(super) type PictureSource = fn() -> Option<Arc<ColorImage>>;

/// A paste waiting for the choice.
struct Pending {
    conv: ConvId,
    /// The selection the paste replaces.
    at: Range<usize>,
    text: String,
    picture: Arc<ColorImage>,
    remember: bool,
}

#[derive(Default)]
pub(super) struct State {
    pending: Option<Pending>,
    /// Replaces the system clipboard (tests).
    pub(super) source: Option<PictureSource>,
}

#[derive(Clone, Copy)]
struct Mode(SheetPaste);

#[derive(Clone, Copy, Default)]
struct Remembered(SheetPaste);

fn mode_id() -> egui::Id {
    egui::Id::unique("zalor-sheet-paste-mode")
}

fn remembered_id() -> egui::Id {
    egui::Id::unique("zalor-sheet-paste-remembered")
}

/// The preference, for this frame's composer.
pub fn set_mode(ctx: &egui::Context, mode: SheetPaste) {
    ctx.data_mut(|d| d.insert_temp(mode_id(), Mode(mode)));
}

pub(super) fn mode(ctx: &egui::Context) -> SheetPaste {
    ctx.data(|d| d.get_temp::<Mode>(mode_id()))
        .map_or(SheetPaste::Ask, |m| m.0)
}

/// The choice the user asked to keep, once.
pub fn take_remembered(ctx: &egui::Context) -> Option<SheetPaste> {
    ctx.data_mut(|d| d.remove_temp::<Remembered>(remembered_id()))
        .map(|r| r.0)
}

/// Whether the text is shaped like copied cells (tab-separated columns).
fn is_cells(text: &str) -> bool {
    text.contains('\t')
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn system_picture() -> Option<Arc<ColorImage>> {
    let image = arboard::Clipboard::new().ok()?.get_image().ok()?;
    let size = [image.width, image.height];
    (image.bytes.len() == size[0] * size[1] * 4)
        .then(|| Arc::new(ColorImage::from_rgba_unmultiplied(size, &image.bytes)))
}

#[cfg(any(target_arch = "wasm32", target_os = "android"))]
fn system_picture() -> Option<Arc<ColorImage>> {
    None
}

impl State {
    /// Takes a paste of cells that came with a picture out of `input`, before the text input
    /// sees it. Returns the picture when the preference says to paste it right away.
    pub(super) fn intercept(
        &mut self,
        input: &mut InputState,
        mode: SheetPaste,
        conv: &ConvId,
        at: &Range<usize>,
    ) -> Option<Arc<ColorImage>> {
        if mode == SheetPaste::Text {
            return None;
        }
        let source = self.source.unwrap_or(system_picture);
        let mut found = None;
        input.events.retain(|e| match e {
            Event::Paste(text) if found.is_none() && is_cells(text) => {
                found = source().map(|picture| (text.clone(), picture));
                found.is_none()
            }
            _ => true,
        });
        let (text, picture) = found?;
        if mode == SheetPaste::Photo {
            return Some(picture);
        }
        self.pending = Some(Pending {
            conv: conv.clone(),
            at: at.clone(),
            text,
            picture,
            remember: false,
        });
        None
    }

    /// The dialog. Returns the caret after a text paste.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        conv: &ConvId,
        draft: &mut Draft,
        next_image: &mut u64,
    ) -> Option<usize> {
        if self.pending.as_ref().is_some_and(|p| p.conv != *conv) {
            self.pending = None;
        }
        let pending = self.pending.as_mut()?;
        let mut choice = None;
        let ((), closed) = crate::modal::show(
            ctx,
            "zalor-sheet-paste",
            t("composer.sheet_title"),
            360.0,
            true,
            |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(pad::XL, pad::M))
                    .show(ui, |ui| {
                        let id = egui::Id::unique("zalor-sheet-remember");
                        let label = t("composer.sheet_remember");
                        if Checkbox::new(id, pending.remember, label)
                            .show(ui)
                            .clicked()
                        {
                            pending.remember = !pending.remember;
                        }
                        ui.add_space(space::M);
                        ui.horizontal_wrapped(|ui| {
                            if Button::secondary(t("composer.sheet_photo"))
                                .show(ui)
                                .clicked()
                            {
                                choice = Some(SheetPaste::Photo);
                            }
                            if Button::primary(t("composer.sheet_text")).show(ui).clicked() {
                                choice = Some(SheetPaste::Text);
                            }
                        });
                    });
                ui.add_space(space::S);
            },
        );
        let Some(choice) = choice else {
            if closed {
                self.pending = None;
            }
            return None;
        };
        let pending = self.pending.take()?;
        if pending.remember {
            ctx.data_mut(|d| d.insert_temp(remembered_id(), Remembered(choice)));
        }
        if choice == SheetPaste::Photo {
            *next_image += 1;
            draft.attachments.push(PastedImage {
                id: *next_image,
                image: pending.picture,
            });
            return None;
        }
        Some(draft.replace(pending.at, &pending.text))
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn pasting_a_sheet_fits() {
        let conv = zalor_model::ConvId::new("u:2");
        let mut paste = State {
            pending: Some(Pending {
                conv: conv.clone(),
                at: 0..0,
                text: "a\tb".into(),
                picture: std::sync::Arc::new(egui::ColorImage::filled(
                    [200, 100],
                    egui::Color32::WHITE,
                )),
                remember: false,
            }),
            ..State::default()
        };
        let mut draft = Draft::default();
        let mut next = 0;
        fits_a_finger("zalor-sheet-paste", |ui| {
            paste.show(ui.ctx(), &conv, &mut draft, &mut next);
        });
    }
}
