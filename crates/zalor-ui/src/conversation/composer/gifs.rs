//! The GIF tab of the emoji panel, after the official `gifSelector` (`De` component, compact-app-pc.js
//! @13149000 .. @13157200; docs/re/gif.md):
//!
//! - a rounded search box on top (hint "Search GIF", a spinner while searching, an X to clear),
//!   searching 200 ms after typing (`throttle(.., 200)`) once the text has two characters;
//! - below it one scrolling list: a "Trending" title and the trending GIFs, or, while searching,
//!   the results (a spinner, or the empty-list picture and "No result found");
//! - tiles of 147x65 with a 2 px margin, two to a row, showing the still `preview` picture; the
//!   animated `normal` one plays while the pointer is over a tile (the official one swaps every
//!   tile to it once loaded; zalor plays one at a time to keep the decoded frames small);
//! - the list asks for more when scrolled to the bottom; a click sends the GIF.
//!
//! Favourites (a right click or a long press on a tile) and the GIFs sent recently are kept on
//! this device and shown above "Trending". The official client has no such rows that work
//! (`getRecentGifs()` returns `[]`). A line says that a search goes to Zalo; in a chat that may
//! be encrypted the words go only on Enter or "Search Zalo". The button beside the box pauses
//! animations.

#![allow(clippy::cast_precision_loss, reason = "tile counts are small")]

use crate::tokens::{radius, text};
use std::time::Duration;

use egui::{Align2, CornerRadius, Rect, RichText, Sense, Ui, pos2, vec2};
use zalor_model::my_stickers::MyStickersEdit;
use zalor_model::{GifItem, State};

use super::Request;
use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::loading;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::tokens::{size, space};
use crate::{emoji_picker, input_mode};

/// Above and below the search box.
const SEARCH_PAD: f32 = 13.0;
const SPINNER: f32 = 14.0;
const LIST_HEIGHT: f32 = 322.0;
/// `.gif__thumb`: 147x65 with a 2 px margin.
pub(super) const TILE: egui::Vec2 = vec2(147.0, 65.0);
const MARGIN: f32 = 2.0;
/// `.gif__content` padding: 4 px left.
const LEFT: f32 = 4.0;
/// `.gif__label`: 13 px text with 10 px padding.
const LABEL: f32 = 33.0;
/// `throttle(_searchGifs, 200)`.
const SEARCH_DELAY: f64 = 0.2;
/// Scrolled this close to the end asks for the next page.
const NEAR_END: f32 = 60.0;

/// The GIF tab's own state; kept in egui's memory so the panel's callers need not carry it.
#[derive(Clone, Debug, Default)]
pub struct GifPanel {
    search: String,
    edited_at: f64,
    /// The text last sent to the model.
    sent_text: String,
    /// The text was typed where searching has to be asked for.
    ask_first: bool,
    /// The tab has been showing since the last frame it was not (for [`State::gif_tab_opened`]).
    showing: bool,
}

fn search_row_height(ctx: &egui::Context) -> f32 {
    input_mode::target(ctx, size::CONTROL) + SEARCH_PAD
}

fn panel(ui: &Ui) -> GifPanel {
    ui.data(|d| d.get_temp::<GifPanel>(egui::Id::unique("zalor-gif-panel")))
        .unwrap_or_default()
}

fn store(ui: &Ui, p: GifPanel) {
    ui.data_mut(|d| d.insert_temp(egui::Id::unique("zalor-gif-panel"), p));
}

/// Another tab is showing: the next time this one shows counts as opening it.
pub fn hidden(ui: &Ui) {
    let mut p = panel(ui);
    if p.showing {
        p.showing = false;
        store(ui, p);
    }
}

/// Draws the tab. Returns the GIF the user clicked and what to load.
pub fn show(ui: &mut Ui, state: &State) -> (Option<GifItem>, Vec<Request>) {
    let mut me = panel(ui);
    let mut requests = Vec::new();
    if !me.showing {
        me.showing = true;
        requests.push(Request::GifTabOpened);
    }
    requests.push(Request::GifTrending);
    crate::sticker_view::want_kept(ui.ctx());
    ui.set_width(emoji_picker::panel_width(ui.ctx()));
    let picked = body(ui, state, &mut me, &mut requests);
    store(ui, me);
    (picked, requests)
}

fn body(
    ui: &mut Ui,
    state: &State,
    me: &mut GifPanel,
    requests: &mut Vec<Request>,
) -> Option<GifItem> {
    let chrome_top = ui.cursor().min.y;
    search_row(ui, state, me, requests);
    let note = RichText::new(t("gif.note"))
        .weak()
        .size(crate::theme::scaled(text::CAPTION));
    ui.add(egui::Label::new(note).wrap());
    let asks = crate::e2ee::search_asks(ui.ctx()) || me.ask_first;
    if asks && me.search != me.sent_text && me.search.trim().chars().count() > 1 {
        ui.vertical_centered(|ui| {
            if Button::secondary(t("search.on_zalo")).show(ui).clicked() {
                me.sent_text.clone_from(&me.search);
                requests.push(Request::GifSearch(me.search.clone()));
            }
        });
    }
    let gifs = state.gifs();
    let search = gifs.search().filter(|_| !me.sent_text.is_empty());
    let searching = search.is_some();
    let feed = search.map_or_else(|| gifs.trending(), |(_, feed)| feed);
    let mut picked = None;
    let taken = ui.cursor().min.y - chrome_top;
    let chrome = emoji_picker::tabs_height(ui.ctx()) + taken;
    let height = emoji_picker::body_height(ui.ctx(), LIST_HEIGHT, chrome);
    let out = egui::ScrollArea::vertical()
        .id_salt(("zalor-gif-list", searching))
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let kept = state.composer().my_stickers().filter(|_| !searching);
            if let Some(kept) = kept {
                for (title, items, salt) in [
                    ("gif.favorites", &kept.gif_favorites, "favorite"),
                    ("gif.recent", &kept.gif_recent, "recent"),
                ] {
                    if items.is_empty() {
                        continue;
                    }
                    label(ui, t(title));
                    ui.push_id(salt, |ui| {
                        grid(ui, state, items, &mut picked, requests);
                    });
                }
            }
            if !searching {
                label(ui, t("gif.trending"));
            }
            if feed.items().is_empty() {
                let height = height - if searching { 0.0 } else { LABEL };
                ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                    if feed.empty() || feed.failed() {
                        EmptyState::new(t(if feed.failed() {
                            "gif.failed"
                        } else {
                            "gif.not_found"
                        }))
                        .icon(crate::icons::IMAGE)
                        .show(ui);
                    } else {
                        loading::show(ui, None);
                    }
                    ui.set_min_height(ui.available_height());
                });
                return;
            }
            grid(ui, state, feed.items(), &mut picked, requests);
            if feed.loading() {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                egui::Spinner::new()
                    .paint_at(ui, Rect::from_center_size(rect.center(), vec2(22.0, 22.0)));
            }
        });
    crate::components::scroll::finger_scroll(ui, &out);
    let end = out.content_size.y - out.state.clamped_offset().y - out.inner_rect.height();
    if end < NEAR_END && !feed.items().is_empty() {
        requests.push(if searching {
            Request::GifMoreResults
        } else {
            Request::GifMoreTrending
        });
    }
    if let Some(gif) = &picked {
        requests.push(Request::MyStickers(Box::new(MyStickersEdit::GifUsed(
            gif.clone(),
        ))));
    }
    picked
}

fn label(ui: &mut Ui, title: &str) {
    let p = crate::theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), LABEL), Sense::hover());
    ui.painter().text(
        pos2(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        crate::theme::semibold(text::SMALL),
        p.text,
    );
}

/// The tiles of `items`: two at the panel's width, more in the wide panel of a phone on its side.
fn grid(
    ui: &mut Ui,
    state: &State,
    items: &[GifItem],
    picked: &mut Option<GifItem>,
    requests: &mut Vec<Request>,
) {
    let width = ui.available_width();
    let origin = ui.cursor().min;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a handful of columns"
    )]
    let columns = (((width - LEFT) / (TILE.x + 2.0 * MARGIN)) as usize).max(1);
    let rows = items.len().div_ceil(columns);
    let row_h = TILE.y + 2.0 * MARGIN;
    ui.allocate_space(vec2(width, rows as f32 * row_h));
    for (i, gif) in items.iter().enumerate() {
        let (row, col) = (i / columns, i % columns);
        let min = pos2(
            origin.x + LEFT + col as f32 * (TILE.x + 2.0 * MARGIN) + MARGIN,
            origin.y + row as f32 * row_h + MARGIN,
        );
        let rect = Rect::from_min_size(min, TILE);
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let response = tile(ui, state, gif, rect);
        if crate::front::one_press(&response) {
            *picked = Some(gif.clone());
        }
        favorite(ui, state, gif, &response, requests);
    }
}

/// The mark of a favourite, and the right click or long press that sets it.
fn favorite(
    ui: &Ui,
    state: &State,
    gif: &GifItem,
    response: &egui::Response,
    requests: &mut Vec<Request>,
) {
    let Some(kept) = state.composer().my_stickers() else {
        return;
    };
    let on = kept.is_favorite_gif(&gif.id);
    if on {
        let at = response.rect.right_top() + vec2(-space::M, space::M);
        let p = crate::theme::palette(ui);
        ui.painter().circle_filled(at, space::M, p.surface);
        ui.painter().text(
            at,
            Align2::CENTER_CENTER,
            crate::icons::STAR,
            crate::theme::regular(text::SMALL),
            p.primary,
        );
    }
    if response.secondary_clicked() {
        requests.push(Request::MyStickers(Box::new(MyStickersEdit::GifFavorite {
            gif: gif.clone(),
            on: !on,
        })));
    }
    response
        .clone()
        .on_hover_text(t(match (on, input_mode::is_touch(ui.ctx())) {
            (true, false) => "sticker.unfavorite_hint",
            (false, false) => "sticker.favorite_hint",
            (true, true) => "sticker.unfavorite_touch",
            (false, true) => "sticker.favorite_touch",
        }));
}

/// The search box, and the button that pauses animations.
fn search_row(ui: &mut Ui, state: &State, me: &mut GifPanel, requests: &mut Vec<Request>) {
    let now = ui.input(|i| i.time);
    let side = input_mode::target(ui.ctx(), size::CONTROL);
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), search_row_height(ui.ctx())),
        Sense::hover(),
    );
    let inner = rect.shrink2(vec2(space::M, (rect.height() - side) / 2.0));
    let pause = Rect::from_min_size(pos2(inner.right() - side, inner.top()), vec2(side, side));
    let paused = crate::gif_anim::paused(ui.ctx());
    let (glyph, hint) = if paused {
        (crate::icons::PLAY, t("motion.play"))
    } else {
        (crate::icons::PAUSE, t("motion.pause"))
    };
    let mut pause_ui = ui.new_child(egui::UiBuilder::new().max_rect(pause));
    if IconButton::new(glyph, hint)
        .thin(18.0)
        .show(&mut pause_ui)
        .clicked()
    {
        requests.push(Request::MyStickers(Box::new(MyStickersEdit::PauseMotion(
            !paused,
        ))));
    }
    let right = pause.left() - space::XS;
    let busy = state.gifs().search().is_some_and(|(_, f)| f.loading());
    let spinner = if busy { SPINNER + space::M } else { 0.0 };
    let mut edit_ui =
        ui.new_child(egui::UiBuilder::new().max_rect(inner.with_max_x(right - spinner)));
    let edit = TextField::search("zalor-gif-search", &mut me.search)
        .hint(t("gif.search"))
        .show(&mut edit_ui);
    if busy {
        egui::Spinner::new().paint_at(
            ui,
            Rect::from_center_size(
                pos2(right - SPINNER / 2.0, inner.center().y),
                vec2(SPINNER, SPINNER),
            ),
        );
    }
    let asks = crate::e2ee::search_asks(ui.ctx());
    if edit.changed() {
        me.ask_first = asks;
    }
    if edit.changed() || (me.search.is_empty() && !me.sent_text.is_empty()) {
        me.edited_at = now;
    }
    if me.search == me.sent_text {
        return;
    }
    // A cleared box shows trending again at once.
    let go = if me.search.is_empty() {
        true
    } else if asks || me.ask_first {
        crate::components::text_field::entered(ui, &edit)
    } else {
        let wait = SEARCH_DELAY - (now - me.edited_at);
        if wait > 0.0 && !edit.lost_focus() {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(wait));
        }
        wait <= 0.0 || edit.lost_focus()
    };
    if go {
        me.sent_text.clone_from(&me.search);
        requests.push(Request::GifSearch(me.search.clone()));
    }
}

/// The picker's pictures are the ones Zalo's search answered with, wherever it keeps them
/// (it proxies another provider): they are not a sender's addresses and load without a press.
fn show_without_asking(ctx: &egui::Context, gif: &GifItem) {
    for url in [&gif.preview_url, &gif.normal_url] {
        // Only a held one: allowing asks for a repaint.
        if !url.is_empty() && crate::media::held(ctx, url) {
            crate::media::allow(ctx, url);
        }
    }
}

/// One tile: the still picture, covering the tile; the animated one while the pointer is on it.
pub(super) fn tile(ui: &mut Ui, state: &State, gif: &GifItem, rect: Rect) -> egui::Response {
    let response = ui.interact(
        rect,
        ui.scope_id().with(("gif-tile", &gif.id)),
        Sense::click(),
    );
    crate::components::named(&response, || crate::i18n::t("preview.gif").to_owned());
    let p = crate::theme::palette(ui);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "GIF"));
    let ring = radius::HAIR;
    let radius = CornerRadius::same(radius::HAIR);
    ui.painter().rect_filled(rect, radius, p.divider);
    show_without_asking(ui.ctx(), gif);
    let animated = (response.hovered() || response.has_focus()) && {
        // Asks for the file; the animation appears once it is decoded.
        let _ = crate::media::texture(ui, state, &gif.normal_url);
        crate::gif_anim::paint(ui, &gif.normal_url, rect, radius, true)
    };
    if !animated {
        let url = if gif.preview_url.is_empty() {
            &gif.normal_url
        } else {
            &gif.preview_url
        };
        if let Some(texture) = crate::media::texture(ui, state, url) {
            let uv = crate::gif_anim::cover_uv(texture.size_vec2(), rect.size());
            egui::Image::new(&texture)
                .uv(uv)
                .corner_radius(radius)
                .tint(crate::tokens::overlay::UNTINTED)
                .paint_at(ui, rect);
        }
    }
    crate::components::focus_ring(ui, &response, rect, ring, p.primary);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod foreign_tests {
    use super::*;

    #[test]
    fn what_the_search_answered_with_loads_by_itself() {
        let ctx = egui::Context::default();
        crate::media::set_hold_foreign(&ctx, true);
        let gif = GifItem {
            preview_url: "https://media.example.org/p.gif".into(),
            normal_url: "https://media.example.org/n.gif".into(),
            ..GifItem::default()
        };
        assert!(crate::media::held(&ctx, &gif.preview_url));
        show_without_asking(&ctx, &gif);
        assert!(!crate::media::held(&ctx, &gif.preview_url));
        assert!(!crate::media::held(&ctx, &gif.normal_url));
    }
}
