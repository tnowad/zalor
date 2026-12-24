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
//! A right click makes a sticker a favourite (or not), kept in its own section; the button
//! beside the search box opens the sticker store ([`crate::sticker_store_dialog`]).

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel and frame counts are small"
)]

use crate::i18n::t;
use egui::{Align2, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use zalor_model::sticker::StickerSource;
use zalor_model::{State, StickerInfo};

use super::Request;
use crate::sticker_view::{COLUMNS, PANEL_SIDE, ROW, cell_rect, draw_cell};

/// A section title.
const LABEL: f32 = 24.0;
/// The search box row.
const SEARCH_ROW: f32 = 45.0;
/// The list's height.
const LIST_HEIGHT: f32 = 280.0;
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
    Pack(u64),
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
struct Section {
    tab: Tab,
    title: String,
    stickers: Option<Vec<StickerInfo>>,
    /// Stickers it takes room for.
    count: usize,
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
        ui.set_width(crate::emoji_picker::PANEL_WIDTH);
        let results = self.search_row(ui, state, &mut requests);
        let picked = match results {
            Some(results) => self.results(ui, state, results),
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
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), SEARCH_ROW), Sense::hover());
        let inner = rect.shrink2(vec2(8.0, 8.0));
        let mut edit_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        let clear_width = if self.search.is_empty() { 0.0 } else { 26.0 };
        let store = Rect::from_center_size(
            pos2(inner.right() - 14.0, inner.center().y),
            vec2(28.0, 28.0),
        );
        if ui
            .interact(store, ui.scope_id().with("sticker-store"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(t("sticker.store"))
            .clicked()
        {
            crate::sticker_store_dialog::request_open(ui.ctx());
            ui.close();
        }
        ui.painter().text(
            store.center(),
            Align2::CENTER_CENTER,
            crate::icons::PLUS,
            egui::FontId::proportional(18.0),
            crate::theme::palette(ui).text_secondary,
        );
        let inner = inner.with_max_x(store.left() - 4.0);
        let edit = edit_ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(format!(
                    "{} {}",
                    crate::icons::MAGNIFYING_GLASS,
                    t("composer.search_stickers")
                ))
                .desired_width(inner.width() - clear_width - 8.0)
                .margin(egui::Margin::symmetric(10, 4)),
        );
        crate::keyboard::set(&edit, crate::keyboard::Kind::Search);
        if !self.search.is_empty() {
            let x = Rect::from_center_size(
                pos2(inner.right() - 12.0, inner.center().y),
                vec2(22.0, 22.0),
            );
            let clear = ui.interact(x, ui.scope_id().with("sticker-clear"), Sense::click());
            let color = crate::theme::palette(ui).text_secondary;
            ui.painter().text(
                x.center(),
                Align2::CENTER_CENTER,
                crate::icons::X,
                egui::FontId::proportional(14.0),
                color,
            );
            if clear
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.search.clear();
                self.searched = false;
                self.focus = None;
                requests.push(Request::SearchStickers(String::new()));
            }
        }
        if edit.changed() {
            self.edited_at = now;
            self.searched = false;
            self.focus = None;
        }
        let text = self.search.trim().to_owned();
        if text.is_empty() {
            return None;
        }
        if !self.searched {
            let wait = SEARCH_DELAY - (now - self.edited_at);
            if wait <= 0.0 || edit.lost_focus() {
                requests.push(Request::SearchStickers(text.clone()));
                self.searched = true;
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
        let found = match state.composer().sticker_search() {
            Some((k, Some(found))) if k == text => Some(found.into_iter().cloned().collect()),
            _ => None,
        };
        Some(Results { found })
    }

    /// Arrow keys and Enter in the results (`_onKeyPress`), taken before the search box.
    fn result_keys(&mut self, ui: &mut Ui, state: &State) {
        let text = self.search.trim();
        let Some((k, Some(found))) = state.composer().sticker_search() else {
            return;
        };
        if text.is_empty() || k != text || found.is_empty() {
            return;
        }
        let len = found.len();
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

    fn results(&mut self, ui: &mut Ui, state: &State, results: Results) -> Option<StickerInfo> {
        let mut picked = None;
        let height = LIST_HEIGHT;
        let Some(list) = results.found else {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                ui.centered_and_justified(egui::Ui::spinner);
            });
            return None;
        };
        if list.is_empty() {
            let p = crate::theme::palette(ui);
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(
                        egui::RichText::new(crate::icons::STICKER)
                            .size(72.0)
                            .color(p.text_secondary),
                    );
                    ui.label(
                        egui::RichText::new(t("composer.stickers_not_found"))
                            .size(14.0)
                            .color(p.text_secondary),
                    );
                });
            });
            return None;
        }
        // Enter sends the focused result.
        if let Some(at) = self.focus
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
        {
            picked = list.get(at).cloned();
        }
        let mut hovered = None;
        egui::ScrollArea::vertical()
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
                    let r = draw_cell(ui, state, cell, s, self.focus == Some(i), "search");
                    if r.hovered() {
                        hovered = Some(i);
                    }
                    if r.clicked() {
                        picked = Some(s.clone());
                    }
                }
                if let Some(at) = self.focus
                    && ui.input(|i| i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp))
                {
                    ui.scroll_to_rect(cell_rect(origin, width, at, 0.0), None);
                }
            });
        if hovered.is_some() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
            self.focus = hovered;
        }
        if picked.is_some() {
            self.source = StickerSource::Search;
        }
        picked
    }

    /// The sections of the list: Recent first, then a section per pack.
    fn sections(state: &State) -> Vec<Section> {
        let mut out = Vec::new();
        let recent = state.composer().recent_stickers();
        if !recent.is_empty() {
            out.push(Section {
                tab: Tab::Recent,
                title: t("composer.stickers_recent").to_owned(),
                stickers: Some(recent.to_vec()),
                count: recent.len(),
            });
        }
        let favorites = state.composer().favorite_stickers();
        if !favorites.is_empty() {
            out.push(Section {
                tab: Tab::Favorite,
                title: t("sticker.favorites").to_owned(),
                stickers: Some(favorites.to_vec()),
                count: favorites.len(),
            });
        }
        for pack in state.composer().sticker_packs().unwrap_or_default() {
            let stickers: Option<Vec<StickerInfo>> = state
                .composer()
                .pack_stickers(pack.id)
                .map(|it| it.cloned().collect());
            let count = stickers.as_ref().map_or(pack.total, Vec::len);
            out.push(Section {
                tab: Tab::Pack(pack.id),
                title: pack.name.clone(),
                stickers,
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
        if sections.is_empty() {
            ui.allocate_ui(vec2(ui.available_width(), LIST_HEIGHT), |ui| {
                ui.centered_and_justified(|ui| {
                    if state.composer().sticker_packs().is_some() {
                        ui.weak(t("composer.stickers_none"));
                    } else {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.weak(t("composer.stickers_loading"));
                        });
                    }
                });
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
            .max_height(LIST_HEIGHT)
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
                    && section.stickers.is_none()
                {
                    requests.push(Request::StickerPack(id));
                }
                let head = Rect::from_min_size(pos2(origin.x, origin.y + top), vec2(width, LABEL));
                ui.painter().text(
                    pos2(head.min.x + 14.0, head.center().y),
                    Align2::LEFT_CENTER,
                    &section.title,
                    crate::theme::semibold(13.0),
                    p.text_secondary,
                );
                match &section.stickers {
                    Some(list) => {
                        for (i, s) in list.iter().enumerate() {
                            let cell = cell_rect(origin, width, i, top + LABEL);
                            if !ui.is_rect_visible(cell) {
                                continue;
                            }
                            let salt = format!("{:?}", section.tab);
                            let r = draw_cell(ui, state, cell, s, false, &salt);
                            if r.clicked() {
                                picked = Some((s.clone(), section.tab == Tab::Recent));
                            }
                            favorite_on_right_click(&r, state, s, requests);
                        }
                    }
                    None => {
                        for i in 0..section.count {
                            let cell = cell_rect(origin, width, i, top + LABEL);
                            if ui.is_rect_visible(cell) {
                                let inner = Rect::from_center_size(
                                    cell.center(),
                                    vec2(PANEL_SIDE, PANEL_SIDE) * 0.8,
                                );
                                ui.painter().rect_filled(inner, 8.0, p.page_bg);
                            }
                        }
                    }
                }
            }
        });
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
        let (bar, _) = ui.allocate_exact_size(
            vec2(crate::emoji_picker::PANEL_WIDTH, BAR_HEIGHT),
            Sense::hover(),
        );
        ui.painter().hline(
            bar.x_range(),
            bar.top() + 0.5,
            egui::Stroke::new(1.0, p.divider),
        );
        let arrow = 24.0;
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
            let color = if enabled {
                p.text_secondary
            } else {
                p.text_secondary.gamma_multiply(0.35)
            };
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(14.0),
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
                .on_hover_text(&section.title)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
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
                        egui::FontId::proportional(20.0),
                        if active { p.primary } else { p.text_secondary },
                    );
                }
                Tab::Favorite => {
                    clip.text(
                        icon.center(),
                        Align2::CENTER_CENTER,
                        "\u{2764}",
                        egui::FontId::proportional(18.0),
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
                                egui::FontId::proportional(20.0),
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
    r.clone().on_hover_text(t(if favorite {
        "sticker.unfavorite_hint"
    } else {
        "sticker.favorite_hint"
    }));
}

/// The search's state while the box has text.
struct Results {
    /// The stickers found, once the answer is in.
    found: Option<Vec<StickerInfo>>,
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;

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
