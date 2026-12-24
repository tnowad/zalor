//! The sticker store and the pack list's manager (Zalo Android's "Sticker store" and "My
//! stickers"): browse the packs by name, open one to try or add it, and reorder or remove the
//! account's own.

use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::{loading, tabs};
use crate::input_mode;
use crate::tokens::{size, space};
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

/// Below this width the own packs' buttons go under the name.
const NARROW: f32 = 420.0;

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

    #[cfg(test)]
    pub(crate) fn show_own_packs(&mut self) {
        self.page = Page::Mine;
    }

    fn body(&mut self, ui: &mut Ui, state: &State, out: &mut Output) {
        out.requests.push(Request::StickerPacks);
        ui.add_space(space::M);
        let pages = [
            (Page::Store, t("sticker.store_all")),
            (Page::Mine, t("sticker.store_mine")),
        ];
        tabs::show(ui, "sticker-store", &pages, &mut self.page);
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
            crate::picker::search_field(ui, &mut self.filter, t("sticker.store_search"));
        }
        let Some(packs) = packs else {
            loading::show(ui, None);
            return;
        };
        let shown = match self.page {
            Page::Store => matching(packs, &self.filter),
            Page::Mine => packs.iter().collect(),
        };
        if shown.is_empty() {
            EmptyState::new(t("composer.stickers_none")).show(ui);
            return;
        }
        // The account's own packs have three buttons: on a phone they get a line of their own.
        let target = input_mode::target(ui.ctx(), size::BUTTON);
        let stacked = self.page == Page::Mine && ui.available_width() < NARROW;
        let height = if stacked {
            size::TOUCH_TARGET + target
        } else {
            size::TOUCH_TARGET
        };
        let scrolled = ScrollArea::vertical()
            .id_salt(("zalor-sticker-store-list", self.page == Page::Mine))
            .max_height(380.0)
            .auto_shrink([false, true])
            .show_rows(ui, height, shown.len(), |ui, range| {
                for i in range {
                    let pack = shown[i];
                    let owned = mine.is_some_and(|m| m.iter().any(|p| p.id == pack.id));
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_height(height);
                            self.row(ui, state, pack, (i, shown.len()), owned, stacked, out);
                        },
                    );
                }
            });
        finger_scroll(ui, &scrolled);
        ui.add_space(space::M);
    }

    #[allow(clippy::too_many_arguments, reason = "one row of the list")]
    fn row(
        &self,
        ui: &mut Ui,
        state: &State,
        pack: &StickerPack,
        place: (usize, usize),
        owned: bool,
        stacked: bool,
        out: &mut Output,
    ) {
        let line = vec2(ui.available_width(), size::TOUCH_TARGET);
        let right = egui::Layout::right_to_left(egui::Align::Center);
        if stacked {
            ui.allocate_ui_with_layout(
                line,
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| name(ui, state, pack, out),
            );
            ui.allocate_ui_with_layout(line, right, |ui| {
                ui.add_space(space::XL);
                self.actions(ui, pack, place, owned, out);
            });
        } else {
            ui.allocate_ui_with_layout(line, right, |ui| {
                ui.add_space(space::XL);
                self.actions(ui, pack, place, owned, out);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    name(ui, state, pack, out);
                });
            });
        }
    }

    /// The row's buttons, right to left.
    fn actions(
        &self,
        ui: &mut Ui,
        pack: &StickerPack,
        (at, len): (usize, usize),
        owned: bool,
        out: &mut Output,
    ) {
        let p = theme::palette(ui);
        let id = pack.id;
        match self.page {
            Page::Store if owned => {
                ui.label(RichText::new(t("sticker.pack_added")).color(p.primary));
            }
            Page::Store => {
                if Button::secondary(t("sticker.add")).show(ui).clicked() {
                    out.requests.push(Request::EditPacks(PackEdit::Add(id)));
                }
            }
            Page::Mine => {
                if Button::secondary(t("sticker.remove")).show(ui).clicked() {
                    out.requests.push(Request::EditPacks(PackEdit::Remove(id)));
                }
                if IconButton::new(crate::icons::CARET_DOWN, t("sticker.move_down"))
                    .enabled(at + 1 < len)
                    .show(ui)
                    .clicked()
                {
                    out.requests
                        .push(Request::EditPacks(PackEdit::Move { id, by: 1 }));
                }
                if IconButton::new(crate::icons::CARET_UP, t("sticker.move_up"))
                    .enabled(at > 0)
                    .show(ui)
                    .clicked()
                {
                    out.requests
                        .push(Request::EditPacks(PackEdit::Move { id, by: -1 }));
                }
            }
        }
    }
}

/// The pack's picture and name; clicking the name opens it.
fn name(ui: &mut Ui, state: &State, pack: &StickerPack, out: &mut Output) {
    ui.add_space(space::XL);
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
    let label = egui::Label::new(name).truncate().sense(Sense::click());
    // As tall as a finger and as wide as the room, with the words at the left.
    let room = vec2(ui.available_width() - space::M, size::TOUCH_TARGET);
    let layout = egui::Layout::left_to_right(egui::Align::Center)
        .with_main_justify(true)
        .with_main_align(egui::Align::Min);
    if ui
        .allocate_ui_with_layout(room, layout, |ui| ui.add(label))
        .inner
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        out.open_pack = Some(pack.id);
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
