//! The sticker pack a sticker message belongs to: what a click on a sticker in the log opens.
//!
//! PC's `_onClickStickerMessage` (compact-app-pc.js @3112500) calls `showStickerSet({stickerId,
//! id: cateId})`: the sticker panel scrolls to the pack when the user has it, and otherwise the
//! store opens on it, with a Download button and the pack's stickers to try (a click on one sends
//! it). zalor opens the pack in this dialog for both cases: its name, its size,
//! a button to add it or remove it, and its stickers, which send on a click. A pack the server
//! does not know shows "Sticker set does not exist" (`STR_TOAST_STICKER_NOT_EXIST`).

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel and frame counts are small"
)]

use crate::components::button::Button;
use crate::components::loading;
use crate::tokens::space;
use egui::{Context, RichText, ScrollArea, Ui, vec2};
use zalor_model::sticker::PackEdit;
use zalor_model::{State, StickerInfo};

use crate::components::scroll::finger_scroll;
use crate::composer::Request;
use crate::i18n::{t, tf};
use crate::sticker_view::{COLUMNS, ROW, cell_rect, draw_cell};
use crate::{modal, theme};

/// What the dialog wants this frame.
#[derive(Debug, Default)]
pub struct Output {
    /// The dialog was closed.
    pub closed: bool,
    /// A sticker the user clicked (sent to the open conversation).
    pub send: Option<StickerInfo>,
    /// Things to load.
    pub requests: Vec<Request>,
}

/// The open dialog.
#[derive(Clone, Debug)]
pub struct StickerPackDialog {
    pack: u64,
}

impl StickerPackDialog {
    pub fn new(pack: u64) -> Self {
        Self { pack }
    }

    pub fn show(&self, ctx: &Context, state: &State) -> Output {
        let mut out = Output::default();
        out.requests.push(Request::StickerPacks);
        let title = state
            .composer()
            .sticker_pack(self.pack)
            .map_or_else(|| t("sticker.pack").to_owned(), |p| p.name.clone());
        let ((), closed) = modal::show(ctx, "zalor-sticker-pack", &title, 380.0, true, |ui| {
            self.body(ui, state, &mut out);
        });
        out.closed = closed;
        out
    }

    fn body(&self, ui: &mut Ui, state: &State, out: &mut Output) {
        let p = theme::palette(ui);
        out.requests.push(Request::StickerPackInfo(self.pack));
        let composer = state.composer();
        let Some(pack) = composer.sticker_pack(self.pack) else {
            ui.add_space(space::XXL);
            ui.vertical_centered(|ui| {
                if composer.sticker_pack_missing(self.pack) {
                    ui.label(RichText::new(t("sticker.pack_missing")).color(p.text_secondary));
                } else {
                    loading::compact(ui, None);
                }
            });
            ui.add_space(space::XXL);
            return;
        };
        let owned = composer
            .sticker_packs()
            .is_some_and(|packs| packs.iter().any(|p| p.id == self.pack));
        ui.add_space(space::M);
        ui.horizontal(|ui| {
            ui.add_space(space::XL);
            ui.label(
                RichText::new(tf("sticker.count", &[("n", &pack.total.to_string())]))
                    .color(p.text_secondary),
            );
            ui.label(
                RichText::new(if owned {
                    t("sticker.pack_added")
                } else {
                    t("sticker.pack_not_added")
                })
                .color(if owned { p.primary } else { p.text_secondary }),
            );
            // Only with the user's list at hand, so the button says what it does.
            if composer.sticker_packs().is_some() {
                let (label, edit) = if owned {
                    ("sticker.remove", PackEdit::Remove(self.pack))
                } else {
                    ("sticker.add", PackEdit::Add(self.pack))
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(space::XL);
                    if Button::secondary(t(label)).show(ui).clicked() {
                        out.requests.push(Request::EditPacks(edit));
                    }
                });
            }
        });
        ui.add_space(space::XS);
        out.requests.push(Request::StickerPack(self.pack));
        let list: Option<Vec<StickerInfo>> = composer
            .pack_stickers(self.pack)
            .map(|it| it.cloned().collect());
        let Some(list) = list else {
            ui.add_space(space::XXL);
            loading::compact(ui, None);
            ui.add_space(space::XXL);
            return;
        };
        let scrolled = ScrollArea::vertical()
            .id_salt("zalor-sticker-pack-list")
            .max_height(340.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let width = ui.available_width();
                let origin = ui.cursor().min;
                let rows = list.len().div_ceil(COLUMNS);
                ui.allocate_space(vec2(width, rows as f32 * ROW));
                for (i, s) in list.iter().enumerate() {
                    let cell = cell_rect(origin, width, i, 0.0);
                    if ui.is_rect_visible(cell) {
                        let r = draw_cell(ui, state, cell, s, false, "pack");
                        if r.clicked() {
                            out.send = Some(s.clone());
                        }
                        crate::composer::favorite_on_right_click(&r, state, s, &mut out.requests);
                    }
                }
            });
        finger_scroll(ui, &scrolled);
        ui.add_space(space::M);
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_sticker_pack_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let dialog = StickerPackDialog::new(7);
        fits_a_finger("zalor-sticker-pack", |ui| {
            dialog.show(ui.ctx(), core.state());
        });
    }
}
