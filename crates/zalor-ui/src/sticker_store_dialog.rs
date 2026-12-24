//! The sticker store and the pack list's manager (Zalo Android's "Sticker store" and "My
//! stickers"): browse the packs by name, open one to try or add it, and reorder or remove the
//! account's own.

use egui::{Context, Id, RichText, ScrollArea, Sense, Ui, vec2};
use zalor_model::sticker::PackEdit;
use zalor_model::{State, StickerPack};

use crate::components::scroll::finger_scroll;
use crate::composer::Request;
use crate::i18n::{t, tf};
use crate::{modal, theme};

fn open_id() -> Id {
    Id::unique("zalor-open-sticker-store")
}

/// Asks the conversation to open the store (the sticker panel's button).
pub(crate) fn request_open(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(open_id(), true));
}

pub(crate) fn take_open(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(open_id()))
        .unwrap_or(false)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Store,
    Mine,
}

#[derive(Default)]
pub struct StickerStoreDialog {
    page: Page,
    filter: String,
}

/// What the dialog wants this frame.
#[derive(Debug, Default)]
pub struct Output {
    pub closed: bool,
    /// A pack to show (in the pack dialog).
    pub open_pack: Option<u64>,
    pub requests: Vec<Request>,
}

/// The packs whose name matches `filter`, ignoring case and Vietnamese marks.
fn matching<'a>(packs: &'a [StickerPack], filter: &str) -> Vec<&'a StickerPack> {
    let needle = zalor_model::text::fold_vietnamese(filter.trim());
    packs
        .iter()
        .filter(|p| zalor_model::text::fold_vietnamese(&p.name).contains(&needle))
        .collect()
}

const ROW: f32 = 44.0;

impl StickerStoreDialog {
    pub fn show(&mut self, ctx: &Context, state: &State) -> Output {
        let mut out = Output::default();
        let ((), closed) = modal::show(
            ctx,
            "zalor-sticker-store",
            t("sticker.store"),
            420.0,
            true,
            |ui| self.body(ui, state, &mut out),
        );
        out.closed = closed || out.open_pack.is_some();
        out
    }

    fn body(&mut self, ui: &mut Ui, state: &State, out: &mut Output) {
        let p = theme::palette(ui);
        out.requests.push(Request::StickerPacks);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.selectable_value(&mut self.page, Page::Store, t("sticker.store_all"));
            ui.selectable_value(&mut self.page, Page::Mine, t("sticker.store_mine"));
        });
        let composer = state.composer();
        let mine = composer.sticker_packs();
        let packs = match self.page {
            Page::Store => {
                out.requests.push(Request::StickerStore);
                composer.sticker_store()
            }
            Page::Mine => mine,
        };
        if self.page == Page::Store {
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text(t("sticker.store_search"))
                        .desired_width(380.0),
                );
                crate::keyboard::set(&field, crate::keyboard::Kind::Search);
            });
        }
        let Some(packs) = packs else {
            ui.add_space(24.0);
            ui.vertical_centered(Ui::spinner);
            ui.add_space(24.0);
            return;
        };
        let shown = match self.page {
            Page::Store => matching(packs, &self.filter),
            Page::Mine => packs.iter().collect(),
        };
        if shown.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(t("composer.stickers_none")).color(p.text_secondary));
            });
            ui.add_space(24.0);
            return;
        }
        let scrolled = ScrollArea::vertical()
            .id_salt(("zalor-sticker-store-list", self.page == Page::Mine))
            .max_height(380.0)
            .auto_shrink([false, true])
            .show_rows(ui, ROW, shown.len(), |ui, range| {
                for i in range {
                    let pack = shown[i];
                    let owned = mine.is_some_and(|m| m.iter().any(|p| p.id == pack.id));
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), ROW),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_height(ROW);
                            self.row(ui, state, pack, (i, shown.len()), owned, out);
                        },
                    );
                }
            });
        finger_scroll(ui, &scrolled);
        ui.add_space(8.0);
    }

    fn row(
        &self,
        ui: &mut Ui,
        state: &State,
        pack: &StickerPack,
        (at, len): (usize, usize),
        owned: bool,
        out: &mut Output,
    ) {
        let p = theme::palette(ui);
        ui.add_space(16.0);
        let (icon, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        if let Some(texture) = pack
            .icon_url
            .as_deref()
            .filter(|_| ui.is_rect_visible(icon))
            .and_then(|u| crate::media::texture(ui, state, u))
        {
            egui::Image::new(&texture).paint_at(&*ui, icon);
        }
        let name = tf(
            "sticker.store_row",
            &[("name", &pack.name), ("n", &pack.total.to_string())],
        );
        if ui
            .add(egui::Label::new(name).truncate().sense(Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            out.open_pack = Some(pack.id);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(16.0);
            match self.page {
                Page::Store if owned => {
                    ui.label(RichText::new(t("sticker.pack_added")).color(p.primary));
                }
                Page::Store => {
                    if ui.button(t("sticker.add")).clicked() {
                        out.requests
                            .push(Request::EditPacks(PackEdit::Add(pack.id)));
                    }
                }
                Page::Mine => {
                    let id = pack.id;
                    if ui.button(t("sticker.remove")).clicked() {
                        out.requests.push(Request::EditPacks(PackEdit::Remove(id)));
                    }
                    if ui
                        .add_enabled(at + 1 < len, egui::Button::new(crate::icons::CARET_DOWN))
                        .on_hover_text(t("sticker.move_down"))
                        .clicked()
                    {
                        out.requests
                            .push(Request::EditPacks(PackEdit::Move { id, by: 1 }));
                    }
                    if ui
                        .add_enabled(at > 0, egui::Button::new(crate::icons::CARET_UP))
                        .on_hover_text(t("sticker.move_up"))
                        .clicked()
                    {
                        out.requests
                            .push(Request::EditPacks(PackEdit::Move { id, by: -1 }));
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_are_found_by_name_without_marks() {
        let pack = |id, name: &str| StickerPack {
            id,
            name: name.into(),
            icon_url: None,
            total: 1,
        };
        let packs = [pack(1, "Mèo Con"), pack(2, "Dog")];
        let ids = |f| matching(&packs, f).iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids("meo"), [1]);
        assert_eq!(ids(""), [1, 2]);
        assert!(ids("cat").is_empty());
    }
}
