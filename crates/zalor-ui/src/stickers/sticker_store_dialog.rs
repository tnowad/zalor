//! The sticker store and the pack list's manager (Zalo Android's "Sticker store" and "My
//! stickers"): browse the packs by name, open one to try or add it, and reorder, hide (on this
//! device) or remove the account's own. A third page holds the stickers the person made.

use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::{loading, tabs};
use crate::input_mode;
use crate::tokens::{size, space};
use egui::{Context, Id, RichText, ScrollArea, Sense, Ui, vec2};
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use zalor_model::my_stickers::MAX_OWN;
use zalor_model::my_stickers::{MyStickers, MyStickersEdit};
use zalor_model::sticker::PackEdit;
use zalor_model::{State, StickerPack, UserId};

use crate::components::scroll::finger_scroll;
use crate::composer::Request;
use crate::i18n::{t, tf};
use crate::{modal, theme};

fn open_id() -> Id {
    Id::unique("zalor-open-sticker-store")
}

#[cfg(not(target_arch = "wasm32"))]
fn make_id() -> Id {
    Id::unique("zalor-make-sticker")
}

/// Asks the conversation to open the store (the sticker panel's button).
pub(crate) fn request_open(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(open_id(), true));
}

/// The same, straight into making a sticker.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn request_make(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(make_id(), Make::Choose));
    request_open(ctx);
}

/// The same, from a downloaded picture of `account`'s chats.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn request_make_from(ctx: &Context, account: UserId, path: PathBuf) {
    ctx.data_mut(|d| d.insert_temp(make_id(), Make::From(account, path)));
    request_open(ctx);
}

/// What was asked of the maker.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
enum Make {
    #[default]
    Choose,
    From(UserId, PathBuf),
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
    Made,
}

#[derive(Default)]
pub struct StickerStoreDialog {
    page: Page,
    filter: String,
    /// The own sticker whose removal waits for a second press.
    asking: Option<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    maker: Option<crate::sticker_maker::Maker>,
    /// Who the dialog was opened by.
    account: Option<UserId>,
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
const NARROW: f32 = 480.0;
/// One of the person's own stickers in the grid.
const OWN_CELL: f32 = 96.0;

impl StickerStoreDialog {
    pub fn show(&mut self, ctx: &Context, state: &State) -> Output {
        let mut out = Output::default();
        // What was being made of one account's picture is not saved into another.
        let account = state.account().map(|a| &a.user_id);
        if self.account.is_some() && self.account.as_ref() != account {
            out.closed = true;
            return out;
        }
        self.account = account.cloned();
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(make) = ctx.data_mut(|d| d.remove_temp::<Make>(make_id())) {
                self.page = Page::Made;
                self.maker = match make {
                    Make::Choose => Some(crate::sticker_maker::Maker::default()),
                    Make::From(of, path) => (Some(&of) == account)
                        .then(|| crate::sticker_maker::Maker::from_received(path)),
                };
                // No more fit: the page says so, rather than lose what would be made.
                let kept = state.composer().my_stickers();
                if kept.is_some_and(|k| k.own.len() >= MAX_OWN) {
                    self.maker = None;
                }
            }
            if let Some(maker) = &mut self.maker {
                let shown = maker.show(ctx);
                if let Some(sticker) = shown.made {
                    out.requests
                        .push(Request::MyStickers(Box::new(MyStickersEdit::AddOwn(
                            sticker,
                        ))));
                }
                if shown.closed {
                    self.maker = None;
                }
                return out;
            }
        }
        crate::sticker_view::want_kept(ctx);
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

    #[cfg(test)]
    pub(crate) fn show_made(&mut self) {
        self.page = Page::Made;
    }

    fn body(&mut self, ui: &mut Ui, state: &State, out: &mut Output) {
        out.requests.push(Request::StickerPacks);
        ui.add_space(space::M);
        let pages = [
            (Page::Store, t("sticker.store_all")),
            (Page::Mine, t("sticker.store_mine")),
            (Page::Made, t("sticker.made")),
        ];
        tabs::show_wrapped(ui, "sticker-store", &pages, &mut self.page);
        let composer = state.composer();
        if self.page == Page::Made {
            self.made(ui, composer.my_stickers(), out);
            return;
        }
        let mine = composer.sticker_packs();
        let packs = match self.page {
            Page::Store => {
                out.requests.push(Request::StickerStore);
                composer.sticker_store()
            }
            Page::Mine | Page::Made => mine,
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
            Page::Mine | Page::Made => packs.iter().collect(),
        };
        if shown.is_empty() {
            EmptyState::new(t("composer.stickers_none")).show(ui);
            return;
        }
        // The account's own packs have four buttons: on a phone they get a line of their own.
        let target = input_mode::target(ui.ctx(), size::BUTTON);
        let large = theme::text_scale() > 1.3;
        let stacked = ui.available_width() < NARROW && (self.page == Page::Mine || large);
        let height = if stacked {
            size::TOUCH_TARGET + target.max(36.0 * theme::text_scale())
        } else {
            size::TOUCH_TARGET
        };
        if large && self.page == Page::Mine {
            // The account's own packs are few: whole, each as tall as its buttons need.
            for (i, pack) in shown.iter().enumerate() {
                let owned = mine.is_some_and(|m| m.iter().any(|p| p.id == pack.id));
                self.row(ui, state, pack, (i, shown.len()), owned, stacked, out);
            }
            return;
        }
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

    /// The stickers the person made: make another, or remove one.
    fn made(&mut self, ui: &mut Ui, kept: Option<&MyStickers>, out: &mut Output) {
        let p = theme::palette(ui);
        let Some(kept) = kept else {
            loading::show(ui, None);
            return;
        };
        ui.add_space(space::M);
        ui.vertical_centered(|ui| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let room = kept.own.len() < MAX_OWN;
                if Button::primary(t("sticker.make"))
                    .enabled(room)
                    .show(ui)
                    .clicked()
                {
                    self.maker = Some(crate::sticker_maker::Maker::default());
                }
                if !room {
                    let n = MAX_OWN.to_string();
                    ui.label(tf("maker.full", &[("n", &n)]));
                }
            }
            ui.add(
                egui::Label::new(RichText::new(t("sticker.made_note")).color(p.text_secondary))
                    .wrap(),
            );
        });
        if kept.own.is_empty() {
            EmptyState::new(t("sticker.made_none")).show(ui);
            return;
        }
        crate::components::scroll::inner_list(ui, "zalor-own-sticker-list", 320.0, |ui| {
            // As many to a row as fit, in the middle.
            let width = ui.available_width();
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a handful of columns"
            )]
            // With enlarged text a cell is wide enough for the words of its button.
            let columns = ((width / (OWN_CELL * theme::text_scale().max(1.0))) as usize).max(1);
            #[expect(clippy::cast_precision_loss, reason = "a handful of columns")]
            let cell_width = width / columns as f32;
            let button = input_mode::target(ui.ctx(), size::BUTTON);
            let height = OWN_CELL + button.max(40.0 * theme::text_scale());
            for row in kept.own.chunks(columns) {
                let (line, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                let mut at = line.min;
                for s in row {
                    let cell = egui::Rect::from_min_size(at, vec2(cell_width, height));
                    at.x += cell_width;
                    let picture = egui::Rect::from_center_size(
                        cell.center_top() + vec2(0.0, OWN_CELL / 2.0),
                        vec2(OWN_CELL, OWN_CELL),
                    );
                    crate::own_stickers::paint(ui, picture.shrink(space::XS), s);
                    let below = cell.with_min_y(picture.bottom());
                    let layout = egui::Layout::top_down(egui::Align::Center);
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("own", s.id))
                            .max_rect(below)
                            .layout(layout),
                    );
                    self.remove_own(&mut child, s.id, out);
                }
            }
        });
        ui.add_space(space::M);
    }

    fn remove_own(&mut self, ui: &mut Ui, id: u64, out: &mut Output) {
        let asked = self.asking == Some(id);
        let button = if asked {
            Button::danger(t("sticker.remove_sure"))
        } else {
            Button::text(t("sticker.remove"))
        };
        if button.show(ui).clicked() {
            if asked {
                self.asking = None;
                out.requests
                    .push(Request::MyStickers(Box::new(MyStickersEdit::RemoveOwn(id))));
            } else {
                self.asking = Some(id);
            }
        }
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
            if theme::text_scale() > 1.3 {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(space::XL);
                    self.actions(ui, state, pack, place, owned, out);
                });
            } else {
                ui.allocate_ui_with_layout(line, right, |ui| {
                    ui.add_space(space::XL);
                    self.actions(ui, state, pack, place, owned, out);
                });
            }
        } else {
            ui.allocate_ui_with_layout(line, right, |ui| {
                ui.add_space(space::XL);
                self.actions(ui, state, pack, place, owned, out);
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
        state: &State,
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
            Page::Made => {}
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
                if let Some(kept) = state.composer().my_stickers() {
                    let hidden = kept.hidden_packs.contains(&id);
                    let label = t(if hidden {
                        "sticker.unhide"
                    } else {
                        "sticker.hide"
                    });
                    if Button::text(label).show(ui).clicked() {
                        out.requests.push(Request::MyStickers(Box::new(
                            MyStickersEdit::HidePack {
                                pack: id,
                                hidden: !hidden,
                            },
                        )));
                    }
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
