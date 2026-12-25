//! The sticker panel, after the official `chat-box-sticker` component (compact-app-pc.js
//! @13090500 .. @13140000):
//!
//! - a rounded search box on top (hint "Search sticker", a spinner while searching, an X to
//!   clear); the search starts 500 ms after the last key (`setInterval(_startSearch, 500)`),
//!   asks for 40 stickers and shows them in the same grid, or an empty-list picture and "No
//!   result found";
//! - one scrolling list below it: a "Recent" section, then a section per pack of the user, each
//!   with a 24 px title and rows of four 65 px stickers in 81 px cells (`getItemHeight`);
//! - a bar of pack icons at the bottom (44 px cells, recent first, scroll arrows). A click on an
//!   icon scrolls the list to the section and the list's scroll position selects the icon
//!   (`_changeStickerCat`, `handleVirtualizedScroll`);
//! - a sticker shows its still picture and plays (five rounds) while the pointer is over it;
//!   a click sends it.
//!
//! A right click (a long press) makes a sticker a favourite (or not), kept in its own section;
//! the person's own stickers have one too. The buttons beside the search box make a sticker and
//! open the sticker store ([`crate::sticker_store_dialog`]). Sets hidden on this device are
//! left out.
//!
//! The search also looks through the stickers already here, with or without Vietnamese marks.
//! In a chat that may be encrypted, the typed words go to Zalo only when Enter or "Search Zalo"
//! asks for it.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel and frame counts are small"
)]

use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::loading;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::tokens::{radius, text};
use crate::tokens::{size, space};
use crate::{emoji_picker, input_mode};
use egui::{Align2, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use zalor_model::my_stickers::OwnSticker;
use zalor_model::sticker::StickerSource;
use zalor_model::{State, StickerInfo};

use super::Request;
use crate::sticker_view::{COLUMNS, PANEL_SIDE, ROW, cell_rect, draw_cell};

/// A section title.
const LABEL: f32 = 24.0;
/// Above and below the search box.
const SEARCH_PAD: f32 = 13.0;
/// The list's height.
const LIST_HEIGHT: f32 = 280.0;
/// An arrow at either end of the bar, with a mouse.
const ARROW: f32 = 24.0;
/// The bar of pack icons.
const BAR_HEIGHT: f32 = 40.0;
/// One pack icon cell (`44 * index` in `_scrollTabToInside`).
const TAB_WIDTH: f32 = 44.0;
/// Stickers asked for per search.
const SEARCH_DELAY: f64 = 0.5;
/// How far (in viewports) around the visible part packs are asked for.
const LOOKAHEAD: f32 = 1.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Recent,
    Favorite,
    /// The person's own.
    Own,
    Pack(u64),
}

fn search_row_height(ctx: &egui::Context) -> f32 {
    input_mode::target(ctx, size::CONTROL) + SEARCH_PAD
}

fn list_height(ctx: &egui::Context) -> f32 {
    let chrome = emoji_picker::tabs_height(ctx)
        + search_row_height(ctx)
        + input_mode::target(ctx, BAR_HEIGHT);
    emoji_picker::body_height(ctx, LIST_HEIGHT, chrome)
}

/// Rows `count` stickers take.
pub fn rows(count: usize) -> usize {
    count.div_ceil(COLUMNS)
}

/// A section's height: its title and its rows.
pub fn section_height(count: usize) -> f32 {
    LABEL + rows(count) as f32 * ROW
}

/// The top of each section of the list, given each section's sticker count.
pub fn section_tops(counts: &[usize]) -> Vec<f32> {
    let mut y = 0.0;
    counts
        .iter()
        .map(|&c| {
            let top = y;
            y += section_height(c);
            top
        })
        .collect()
}

/// The section the list shows at scroll `offset`: the last one that starts at or above it.
pub fn section_at(tops: &[f32], offset: f32) -> usize {
    tops.iter().rposition(|&t| t <= offset + 0.5).unwrap_or(0)
}

/// Moves the keyboard focus in the results by `key`: down and up a row, left and right a
/// sticker, kept inside the list (`_onKeyPress`).
pub fn move_focus(at: usize, key: Key, len: usize) -> usize {
    let at = match key {
        Key::ArrowDown => at + COLUMNS,
        Key::ArrowUp => at.saturating_sub(COLUMNS),
        Key::ArrowLeft => at.saturating_sub(1),
        Key::ArrowRight => at + 1,
        _ => at,
    };
    at.min(len.saturating_sub(1))
}

/// Where to scroll the bar of icons so icon `index` is fully visible (`_scrollTabToInside`).
pub fn tab_scroll(index: usize, offset: f32, width: f32) -> f32 {
    let left = TAB_WIDTH * index as f32;
    if left + TAB_WIDTH > offset + width {
        left + TAB_WIDTH - width
    } else if left < offset {
        left
    } else {
        offset
    }
}

#[derive(Clone, Debug, Default)]
pub struct StickerPanel {
    tab: Tab,
    search: String,
    /// When the search text last changed, and whether that text was searched for.
    edited_at: f64,
    searched: bool,
    /// The text was typed where searching has to be asked for: it is not searched by itself,
    /// wherever the panel is opened next.
    ask_first: bool,
    /// Scroll the list here on the next frame (a click on an icon).
    jump: Option<f32>,
    /// The list's scroll offset after the last frame.
    offset: f32,
    /// The bar's scroll offset.
    bar_x: f32,
    /// The focused result (arrow keys, pointer).
    focus: Option<usize>,
    /// Where the sticker `show` returned came from.
    source: StickerSource,
}

/// A section of the list.
struct Section<'a> {
    tab: Tab,
    title: &'a str,
    stickers: Items<'a>,
    /// Stickers it takes room for.
    count: usize,
}

enum Items<'a> {
    Loading,
    Server(Vec<&'a StickerInfo>),
    Own(&'a [OwnSticker]),
}

impl StickerPanel {
    /// Where the sticker last picked came from (the `zsource` of its send).
    pub fn take_source(&mut self) -> StickerSource {
        std::mem::take(&mut self.source)
    }

    /// Marks the next pick as made from the suggestions for `keyword`.
    pub fn suggested(&mut self, keyword: &str) {
        self.source = StickerSource::Suggestion {
            keyword: keyword.to_owned(),
        };
    }

    /// Draws the panel. Returns the sticker the user clicked and what to load.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> (Option<StickerInfo>, Vec<Request>) {
        let mut requests = vec![Request::StickerPacks];
        crate::sticker_view::want_kept(ui.ctx());
        ui.set_width(emoji_picker::panel_width(ui.ctx()));
        let results = self.search_row(ui, state, &mut requests);
        crate::e2ee::search_line(ui);
        let picked = match results {
            Some(results) => self.results(ui, state, &results, &mut requests),
            None => self.list(ui, state, &mut requests),
        };
        if self.search.trim().is_empty() {
            self.bar(ui, state);
        }
        (picked, requests)
    }

    /// The search box. `Some` with the search state while there is a search text.
    fn search_row(
        &mut self,
        ui: &mut Ui,
        state: &State,
        requests: &mut Vec<Request>,
    ) -> Option<Results> {
        let now = ui.input(|i| i.time);
        // Arrows move into and through the results before the box takes them.
        self.result_keys(ui, state);
        let side = input_mode::target(ui.ctx(), size::CONTROL);
        let (rect, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), search_row_height(ui.ctx())),
            Sense::hover(),
        );
        let inner = rect.shrink2(vec2(space::M, (rect.height() - side) / 2.0));
        let mut right = inner.right();
        let mut button = |ui: &mut Ui, glyph, hint| {
            let at = Rect::from_min_size(pos2(right - side, inner.top()), vec2(side, side));
            right = at.left() - space::XS;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
            IconButton::new(glyph, hint)
                .thin(18.0)
                .show(&mut child)
                .clicked()
        };
        if button(ui, crate::icons::PLUS, t("sticker.store")) {
            crate::sticker_store_dialog::request_open(ui.ctx());
            ui.close();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if button(ui, crate::icons::PENCIL_SIMPLE, t("sticker.make")) {
            crate::sticker_store_dialog::request_make(ui.ctx());
            ui.close();
        }
        let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner.with_max_x(right)));
        let had_text = !self.search.is_empty();
        let edit = TextField::search("zalor-sticker-search", &mut self.search)
            .hint(t("composer.search_stickers"))
            .show(&mut edit_ui);
        let asks = crate::e2ee::search_asks(ui.ctx());
        // The field's own clear button.
        if had_text && self.search.is_empty() && !edit.changed() {
            self.searched = false;
            self.focus = None;
            requests.push(Request::SearchStickers(String::new()));
        }
        if edit.changed() {
            self.edited_at = now;
            self.searched = false;
            self.focus = None;
            self.ask_first = asks;
        }
        let text = self.search.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        let ask_first = asks || self.ask_first;
        let enter = crate::components::text_field::entered(ui, &edit);
        if !self.searched {
            let wait = SEARCH_DELAY - (now - self.edited_at);
            let go = if ask_first {
                enter
            } else {
                wait <= 0.0 || edit.lost_focus()
            };
            if go {
                requests.push(Request::SearchStickers(text.clone()));
                self.searched = true;
            } else if !ask_first {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
        Some(Results {
            text,
            ask: ask_first && !self.searched,
        })
    }

    /// Arrow keys and Enter in the results (`_onKeyPress`), taken before the search box.
    fn result_keys(&mut self, ui: &mut Ui, state: &State) {
        let text = self.search.trim();
        if text.is_empty() {
            return;
        }
        let len = found(state, text).stickers.len();
        if len == 0 {
            return;
        }
        ui.input_mut(|i| {
            for key in [
                Key::ArrowDown,
                Key::ArrowUp,
                Key::ArrowLeft,
                Key::ArrowRight,
            ] {
                // The box keeps left and right until the grid has the focus.
                let wanted = self.focus.is_some() || key == Key::ArrowDown;
                if wanted && i.consume_key(Modifiers::NONE, key) {
                    self.focus = Some(move_focus(self.focus.unwrap_or(0), key, len));
                }
            }
        });
    }

    fn results(
        &mut self,
        ui: &mut Ui,
        state: &State,
        results: &Results,
        requests: &mut Vec<Request>,
    ) -> Option<StickerInfo> {
        let mut picked = None;
        let mut height = list_height(ui.ctx());
        if results.ask {
            let top = ui.cursor().min.y;
            ui.vertical_centered(|ui| {
                if Button::secondary(t("search.on_zalo")).show(ui).clicked() {
                    requests.push(Request::SearchStickers(results.text.clone()));
                    self.searched = true;
                }
            });
            height = (height - (ui.cursor().min.y - top)).max(0.0);
        }
        let Found {
            stickers: list,
            answered,
        } = found(state, &results.text);
        if list.is_empty() {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                if answered {
                    EmptyState::new(t("composer.stickers_not_found"))
                        .icon(crate::icons::STICKER)
                        .show(ui);
                } else if !results.ask {
                    loading::show(ui, None);
                }
                ui.set_min_height(ui.available_height());
            });
            return None;
        }
        // Enter sends the focused result.
        if let Some(at) = self.focus
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            picked = list.get(at).map(|s| (*s).clone());
        }
        let mut hovered = None;
        let scrolled = egui::ScrollArea::vertical()
            .id_salt("zalor-sticker-results")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = ui.available_width();
                let origin = ui.cursor().min;
                let total = section_height(list.len()) - LABEL;
                ui.allocate_space(vec2(width, total));
                for (i, s) in list.iter().enumerate() {
                    let cell = cell_rect(origin, width, i, 0.0);
                    if !ui.is_rect_visible(cell) {
                        continue;
                    }
                    let r = draw_cell(ui, state, cell, s, self.focus == Some(i), "search");
                    if r.hovered() {
                        hovered = Some(i);
                    }
                    if crate::front::one_press(&r) {
                        picked = Some((*s).clone());
                    }
                    favorite_on_right_click(&r, state, s, requests);
                }
                if let Some(at) = self.focus
                    && ui.input(|i| i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp))
                {
                    ui.scroll_to_rect(cell_rect(origin, width, at, 0.0), None);
                }
            });
        crate::components::scroll::finger_scroll(ui, &scrolled);
        if hovered.is_some() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
            self.focus = hovered;
        }
        if picked.is_some() {
            self.source = StickerSource::Search;
        }
        picked
    }

    /// The sections of the list: Recent first, then the favourites, the person's own and a
    /// section per pack that is not hidden.
    fn sections(state: &State) -> Vec<Section<'_>> {
        let composer = state.composer();
        let kept = composer.my_stickers();
        let listed = |tab, title, stickers: Vec<_>| Section {
            tab,
            title,
            count: stickers.len(),
            stickers: Items::Server(stickers),
        };
        let mut out = vec![
            listed(
                Tab::Recent,
                t("composer.stickers_recent"),
                composer.recent_stickers().iter().collect(),
            ),
            listed(
                Tab::Favorite,
                t("sticker.favorites"),
                composer.favorite_stickers().iter().collect(),
            ),
        ];
        out.retain(|s| s.count > 0);
        if let Some(own) = kept.map(|k| k.own.as_slice())
            && !own.is_empty()
        {
            out.push(Section {
                tab: Tab::Own,
                title: t("sticker.made"),
                stickers: Items::Own(own),
                count: own.len(),
            });
        }
        for pack in composer.sticker_packs().unwrap_or_default() {
            if kept.is_some_and(|k| k.hidden_packs.contains(&pack.id)) {
                continue;
            }
            let stickers: Option<Vec<&StickerInfo>> =
                composer.pack_stickers(pack.id).map(Iterator::collect);
            let count = stickers.as_ref().map_or(pack.total, Vec::len);
            out.push(Section {
                tab: Tab::Pack(pack.id),
                title: &pack.name,
                stickers: stickers.map_or(Items::Loading, Items::Server),
                count,
            });
        }
        out
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        state: &State,
        requests: &mut Vec<Request>,
    ) -> Option<StickerInfo> {
        let sections = Self::sections(state);
        let height = list_height(ui.ctx());
        if sections.is_empty() {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                if state.composer().sticker_packs().is_some() {
                    EmptyState::new(t("composer.stickers_none")).show(ui);
                } else {
                    loading::show(ui, Some(t("composer.stickers_loading")));
                }
                ui.set_min_height(ui.available_height());
            });
            return None;
        }
        if !sections.iter().any(|s| s.tab == self.tab) {
            self.tab = sections[0].tab;
        }
        let counts: Vec<usize> = sections.iter().map(|s| s.count).collect();
        let tops = section_tops(&counts);
        let total: f32 = counts.iter().map(|&c| section_height(c)).sum();
        let mut area = egui::ScrollArea::vertical()
            .id_salt("zalor-sticker-list")
            .max_height(height)
            .auto_shrink([false, false]);
        if let Some(y) = self.jump.take() {
            area = area.vertical_scroll_offset(y);
        }
        let mut picked: Option<(StickerInfo, bool)> = None;
        let p = crate::theme::palette(ui);
        let out = area.show_viewport(ui, |ui, view| {
            let width = ui.available_width();
            let origin = ui.cursor().min;
            ui.allocate_space(vec2(width, total));
            let reach = view.height() * LOOKAHEAD;
            for (section, &top) in sections.iter().zip(&tops) {
                let bottom = top + section_height(section.count);
                if bottom < view.min.y - reach || top > view.max.y + reach {
                    continue;
                }
                if let Tab::Pack(id) = section.tab
                    && matches!(section.stickers, Items::Loading)
                {
                    requests.push(Request::StickerPack(id));
                }
                let head = Rect::from_min_size(pos2(origin.x, origin.y + top), vec2(width, LABEL));
                ui.painter().text(
                    pos2(head.min.x + 14.0, head.center().y),
                    Align2::LEFT_CENTER,
                    section.title,
                    crate::theme::semibold(text::SMALL),
                    p.text_secondary,
                );
                let origin = origin + vec2(0.0, top + LABEL);
                section_body(ui, state, section, origin, width, &mut picked, requests);
            }
        });
        crate::components::scroll::finger_scroll(ui, &out);
        self.offset = out.state.clamped_offset().y;
        let at = section_at(&tops, self.offset);
        if let Some(section) = sections.get(at)
            && section.tab != self.tab
        {
            self.tab = section.tab;
        }
        picked.map(|(s, recent)| {
            self.source = if recent {
                StickerSource::Recent
            } else {
                StickerSource::Panel
            };
            s
        })
    }

    /// The bar of pack icons.
    #[allow(clippy::too_many_lines)] // arrows, cells, icons: one strip
    fn bar(&mut self, ui: &mut Ui, state: &State) {
        let p = crate::theme::palette(ui);
        let sections = Self::sections(state);
        if sections.is_empty() {
            return;
        }
        let counts: Vec<usize> = sections.iter().map(|s| s.count).collect();
        let tops = section_tops(&counts);
        let (bar, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), BAR_HEIGHT), Sense::hover());
        ui.painter().hline(
            bar.x_range(),
            bar.top() + 0.5,
            egui::Stroke::new(1.0, p.divider),
        );
        let arrow = input_mode::target(ui.ctx(), ARROW);
        let strip = Rect::from_min_max(
            pos2(bar.min.x + arrow, bar.min.y),
            pos2(bar.max.x - arrow, bar.max.y),
        );
        let index = sections
            .iter()
            .position(|s| s.tab == self.tab)
            .unwrap_or_default();
        self.bar_x = tab_scroll(index, self.bar_x, strip.width());
        let max_x = (TAB_WIDTH * sections.len() as f32 - strip.width()).max(0.0);
        self.bar_x = self.bar_x.clamp(0.0, max_x);
        for (dx, glyph, left) in [
            (0.0, crate::icons::CARET_LEFT, true),
            (bar.width() - arrow, crate::icons::CARET_RIGHT, false),
        ] {
            let rect =
                Rect::from_min_size(pos2(bar.min.x + dx, bar.min.y), vec2(arrow, BAR_HEIGHT));
            let enabled = if left {
                self.bar_x > 0.5
            } else {
                self.bar_x < max_x - 0.5
            };
            let r = ui.interact(
                rect,
                ui.scope_id().with(("sticker-bar-arrow", left)),
                Sense::click(),
            );
            crate::components::named(&r, || {
                crate::i18n::t(if left { "live.previous" } else { "live.next" }).to_owned()
            });
            let color = if enabled {
                p.text_secondary
            } else {
                p.text_secondary
                    .gamma_multiply(crate::theme::DISABLED_ALPHA)
            };
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(text::BODY),
                color,
            );
            if enabled && r.clicked() {
                self.bar_x = (self.bar_x + if left { -45.0 } else { 45.0 }).clamp(0.0, max_x);
            }
        }
        let clip = ui.painter().with_clip_rect(strip);
        for (i, section) in sections.iter().enumerate() {
            let cell = Rect::from_min_size(
                pos2(strip.min.x + TAB_WIDTH * i as f32 - self.bar_x, strip.min.y),
                vec2(TAB_WIDTH, BAR_HEIGHT),
            );
            if !cell.intersects(strip) {
                continue;
            }
            let active = section.tab == self.tab;
            let r = ui
                .interact(
                    cell.intersect(strip),
                    ui.scope_id().with(("sticker-tab", i)),
                    Sense::click(),
                )
                .on_hover_text(section.title)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            crate::components::named_choice(&r, active, || section.title.to_owned());
            if active {
                clip.rect_filled(cell, 0.0, p.row_selected);
                clip.rect_filled(
                    Rect::from_min_max(pos2(cell.min.x, cell.max.y - 2.0), cell.max),
                    0.0,
                    p.primary,
                );
            } else if r.hovered() {
                clip.rect_filled(cell, 0.0, p.row_hover);
            }
            let icon = Rect::from_center_size(cell.center(), vec2(28.0, 28.0));
            match section.tab {
                Tab::Recent => {
                    clip.text(
                        icon.center(),
                        Align2::CENTER_CENTER,
                        super::icons::CLOCK_COUNTER_CLOCKWISE,
                        egui::FontId::proportional(size::ICON),
                        if active { p.primary } else { p.text_secondary },
                    );
                }
                Tab::Own => {
                    clip.text(
                        icon.center(),
                        Align2::CENTER_CENTER,
                        crate::icons::PENCIL_SIMPLE,
                        egui::FontId::proportional(size::ICON),
                        if active { p.primary } else { p.text_secondary },
                    );
                }
                Tab::Favorite => {
                    clip.text(
                        icon.center(),
                        Align2::CENTER_CENTER,
                        "\u{2764}",
                        egui::FontId::proportional(text::HEADLINE),
                        if active { p.primary } else { p.text_secondary },
                    );
                }
                Tab::Pack(id) => {
                    let url = state
                        .composer()
                        .sticker_packs()
                        .and_then(|packs| packs.iter().find(|p| p.id == id))
                        .and_then(|pack| pack.icon_url.as_deref());
                    match url.and_then(|u| crate::media::texture(ui, state, u)) {
                        Some(texture) => {
                            egui::Image::new(&texture).paint_at(&*ui, icon);
                        }
                        None => {
                            clip.text(
                                icon.center(),
                                Align2::CENTER_CENTER,
                                crate::icons::STICKER,
                                egui::FontId::proportional(size::ICON),
                                p.text_secondary,
                            );
                        }
                    }
                }
            }
            if r.clicked() {
                self.tab = section.tab;
                self.jump = Some(tops[i]);
            }
        }
    }
}

/// The rows of one section, their top at `origin`.
fn section_body(
    ui: &mut Ui,
    state: &State,
    section: &Section<'_>,
    origin: egui::Pos2,
    width: f32,
    picked: &mut Option<(StickerInfo, bool)>,
    requests: &mut Vec<Request>,
) {
    let cells = |i| cell_rect(origin, width, i, 0.0);
    match &section.stickers {
        Items::Server(list) => {
            let salt = format!("{:?}", section.tab);
            for (i, s) in list.iter().enumerate() {
                let cell = cells(i);
                if !ui.is_rect_visible(cell) {
                    continue;
                }
                let r = draw_cell(ui, state, cell, s, false, &salt);
                if crate::front::one_press(&r) {
                    *picked = Some(((*s).clone(), section.tab == Tab::Recent));
                }
                favorite_on_right_click(&r, state, s, requests);
            }
        }
        Items::Own(list) => {
            for (i, s) in list.iter().enumerate() {
                let cell = cells(i);
                if ui.is_rect_visible(cell)
                    && crate::front::one_press(&crate::own_stickers::cell(
                        ui, cell, PANEL_SIDE, s, "panel",
                    ))
                {
                    requests.push(Request::SendOwn(Box::new(s.clone())));
                    ui.close();
                }
            }
        }
        Items::Loading => {
            let page = crate::theme::palette(ui).page_bg;
            for i in 0..section.count {
                let cell = cells(i);
                if ui.is_rect_visible(cell) {
                    let inner =
                        Rect::from_center_size(cell.center(), vec2(PANEL_SIDE, PANEL_SIDE) * 0.8);
                    ui.painter().rect_filled(inner, radius::CARD, page);
                }
            }
        }
    }
}

/// A right click adds the sticker to the favourites, or takes it out.
pub(crate) fn favorite_on_right_click(
    r: &egui::Response,
    state: &State,
    sticker: &StickerInfo,
    requests: &mut Vec<Request>,
) {
    let favorite = state.composer().is_favorite_sticker(sticker.id);
    if r.secondary_clicked() {
        requests.push(Request::Favorite(Box::new(sticker.clone()), !favorite));
    }
    r.clone()
        .on_hover_text(t(match (favorite, input_mode::is_touch(&r.ctx)) {
            (true, false) => "sticker.unfavorite_hint",
            (false, false) => "sticker.favorite_hint",
            (true, true) => "sticker.unfavorite_touch",
            (false, true) => "sticker.favorite_touch",
        }));
}

/// The search's state while the box has text.
struct Results {
    text: String,
    /// The words have not gone to Zalo, and only the person sends them.
    ask: bool,
}

/// The stickers a search for some words shows.
struct Found<'a> {
    stickers: Vec<&'a StickerInfo>,
    /// Zalo has answered for these words.
    answered: bool,
}

/// Those already here whose words (or set's name) hold `text`, ignoring case and Vietnamese
/// marks, then what Zalo answered for exactly `text`.
fn found<'a>(state: &'a State, text: &str) -> Found<'a> {
    let composer = state.composer();
    let needle = zalor_model::text::fold_vietnamese(text.trim());
    let holds = |s: &str| zalor_model::text::fold_vietnamese(s).contains(&needle);
    let mut stickers: Vec<&StickerInfo> = composer
        .recent_stickers()
        .iter()
        .chain(composer.favorite_stickers())
        .filter(|s| holds(&s.text))
        .collect();
    let hidden = composer.my_stickers().map(|k| &k.hidden_packs);
    for pack in composer.sticker_packs().unwrap_or_default() {
        if hidden.is_some_and(|h| h.contains(&pack.id)) {
            continue;
        }
        let whole = holds(&pack.name);
        if let Some(list) = composer.pack_stickers(pack.id) {
            stickers.extend(list.filter(|s| whole || holds(&s.text)));
        }
    }
    let answer = match composer.sticker_search() {
        Some((k, Some(found))) if k == text => Some(found),
        _ => None,
    };
    let answered = answer.is_some();
    stickers.extend(answer.into_iter().flatten());
    let mut seen = std::collections::HashSet::new();
    stickers.retain(|s| seen.insert(s.id));
    Found { stickers, answered }
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;
    use zalor_model::my_stickers::MyStickers;
    use zalor_model::{ClientEvent, StickerPack};

    #[test]
    fn sections_stack_a_title_and_rows_of_four() {
        assert_eq!(rows(0), 0);
        assert_eq!(rows(4), 1);
        assert_eq!(rows(5), 2);
        assert_eq!(section_height(5), 24.0 + 2.0 * 81.0);
        let tops = section_tops(&[5, 0, 12]);
        assert_eq!(tops, [0.0, 186.0, 210.0]);
    }

    #[test]
    fn the_scroll_position_selects_a_section() {
        let tops = section_tops(&[5, 8, 4]);
        assert_eq!(section_at(&tops, 0.0), 0);
        assert_eq!(section_at(&tops, tops[1] - 1.0), 0);
        assert_eq!(section_at(&tops, tops[1]), 1);
        assert_eq!(section_at(&tops, tops[2] + 500.0), 2);
        assert_eq!(section_at(&[], 10.0), 0);
    }

    #[test]
    fn arrows_move_inside_the_results() {
        assert_eq!(move_focus(0, Key::ArrowDown, 10), 4);
        assert_eq!(
            move_focus(8, Key::ArrowDown, 10),
            9,
            "stops at the last one"
        );
        assert_eq!(move_focus(2, Key::ArrowUp, 10), 0);
        assert_eq!(move_focus(0, Key::ArrowLeft, 10), 0);
        assert_eq!(move_focus(9, Key::ArrowRight, 10), 9);
        assert_eq!(move_focus(1, Key::ArrowRight, 10), 2);
    }

    #[test]
    fn the_bar_scrolls_to_keep_the_icon_in_view() {
        assert_eq!(tab_scroll(0, 0.0, 300.0), 0.0);
        // Icon 8 spans 352..396; a 300 wide bar at 0 must move to show its right edge.
        assert_eq!(tab_scroll(8, 0.0, 300.0), 96.0);
        assert_eq!(
            tab_scroll(1, 200.0, 300.0),
            44.0,
            "an icon left of the view"
        );
        assert_eq!(tab_scroll(5, 100.0, 300.0), 100.0, "already visible");
    }

    fn signed_in() -> State {
        let mut state = crate::responsive_tests::signed_in_state();
        let pack = |id, name: &str| StickerPack {
            id,
            name: name.into(),
            icon_url: None,
            total: 1,
        };
        state.apply(ClientEvent::StickerPacksLoaded(vec![
            pack(1, "Mèo Con"),
            pack(2, "Dog"),
        ]));
        let sticker = |id, pack, text: &str| StickerInfo {
            id,
            cate_id: pack,
            text: text.into(),
            ..StickerInfo::default()
        };
        state.apply(ClientEvent::StickersLoaded {
            pack: 1,
            stickers: vec![sticker(10, 1, "Ngủ ngon")],
        });
        state.apply(ClientEvent::StickersLoaded {
            pack: 2,
            stickers: vec![sticker(20, 2, "Chào buổi sáng")],
        });
        state
    }

    fn ids(state: &State, text: &str) -> Vec<u64> {
        found(state, text).stickers.iter().map(|s| s.id).collect()
    }

    #[test]
    fn what_is_here_is_found_with_and_without_marks() {
        let state = signed_in();
        assert_eq!(ids(&state, "chao"), [20]);
        assert_eq!(ids(&state, "Chào"), [20]);
        assert_eq!(ids(&state, "NGU NGON"), [10]);
        assert_eq!(ids(&state, "meo"), [10], "the set's name");
        assert!(ids(&state, "xyz").is_empty());
        assert!(!found(&state, "chao").answered);
    }

    #[test]
    fn hidden_sets_are_left_out_and_own_stickers_have_a_section() {
        let mut state = signed_in();
        let tabs = |s: &State| {
            StickerPanel::sections(s)
                .iter()
                .map(|s| s.tab)
                .collect::<Vec<_>>()
        };
        assert_eq!(tabs(&state), [Tab::Pack(1), Tab::Pack(2)]);
        let mut my = MyStickers::default();
        my.hidden_packs.insert(1);
        my.own.push(OwnSticker {
            id: 1,
            width: 1,
            height: 1,
            png: vec![0].into(),
        });
        state.apply(ClientEvent::MyStickersLoaded(Box::new(my)));
        assert_eq!(tabs(&state), [Tab::Own, Tab::Pack(2)]);
        assert!(ids(&state, "meo").is_empty(), "nor searched");
    }

    /// Types `text` into the panel's search box, then waits past the delay, then maybe
    /// presses Enter. What was asked for.
    fn type_search(asks: bool, enter: bool) -> Vec<String> {
        let state = signed_in();
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        crate::e2ee::set_search_line(&ctx, asks);
        let mut panel = StickerPanel::default();
        let mut sent = Vec::new();
        let click = |pressed| egui::Event::PointerButton {
            pos: pos2(60.0, 22.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let enter_key = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let frames = [
            vec![],
            vec![egui::Event::PointerMoved(pos2(60.0, 22.0)), click(true)],
            vec![click(false)],
            vec![egui::Event::Text("meo".into())],
            vec![],
            vec![],
            if enter { vec![enter_key] } else { vec![] },
        ];
        for (i, events) in frames.into_iter().enumerate() {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
                time: Some(i as f64),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                for r in panel.show(ui, &state).1 {
                    if let Request::SearchStickers(k) = r {
                        sent.push(k);
                    }
                }
            });
            out.textures_delta.clear();
        }
        assert_eq!(panel.search, "meo", "the words reached the box");
        sent
    }

    #[test]
    fn typed_words_wait_for_enter_where_the_chat_may_be_encrypted() {
        assert_eq!(type_search(false, false), ["meo"]);
        assert!(type_search(true, false).is_empty());
        assert_eq!(type_search(true, true), ["meo"]);
    }

    #[test]
    fn a_pick_remembers_where_it_came_from() {
        let mut p = StickerPanel::default();
        assert_eq!(p.take_source(), StickerSource::Panel);
        p.suggested("hello");
        assert_eq!(
            p.take_source(),
            StickerSource::Suggestion {
                keyword: "hello".into()
            }
        );
        assert_eq!(p.take_source(), StickerSource::Panel);
    }
}
