//! The sticker panel: a keyword search, a tab per sticker pack of the user (recently used
//! first) and a grid of sticker pictures. Pictures load through [`crate::media`].

use crate::i18n::t;
use egui::{Sense, Ui, vec2};
use zalor_model::{State, StickerInfo};

use super::Request;

/// Most recently used stickers kept.
pub const MAX_RECENT: usize = 24;
/// Stickers per row (the panel width assumes 4).
const COLUMNS: usize = 4;
const CELL: f32 = 76.0;
/// Seconds the search waits after the last keystroke.
const SEARCH_DELAY: f64 = 0.4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Recent,
    Pack(u64),
}

#[derive(Clone, Debug, Default)]
pub struct StickerPanel {
    tab: Tab,
    search: String,
    /// When the search text last changed, and whether that text was searched for.
    edited_at: f64,
    searched: bool,
    /// Most recent first.
    pub recent: Vec<StickerInfo>,
}

impl StickerPanel {
    /// Moves `s` to the front of the recently used stickers.
    pub fn used(&mut self, s: &StickerInfo) {
        self.recent.retain(|r| r.id != s.id);
        self.recent.insert(0, s.clone());
        self.recent.truncate(MAX_RECENT);
    }

    /// Draws the panel. Returns the sticker the user clicked and what to load.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> (Option<StickerInfo>, Vec<Request>) {
        let mut requests = vec![Request::StickerPacks];
        let mut picked = None;
        ui.set_width(crate::emoji_picker::PANEL_WIDTH);
        let now = ui.input(|i| i.time);
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(format!(
                    "{} {}",
                    crate::icons::MAGNIFYING_GLASS,
                    t("composer.search_stickers")
                ))
                .desired_width(f32::INFINITY),
        );
        if edit.changed() {
            self.edited_at = now;
            self.searched = false;
        }
        let searching = !self.search.trim().is_empty();
        if searching && !self.searched {
            let wait = SEARCH_DELAY - (now - self.edited_at);
            if wait <= 0.0 || edit.lost_focus() {
                requests.push(Request::SearchStickers(self.search.trim().to_owned()));
                self.searched = true;
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
        if !searching {
            if self.tab == Tab::Recent
                && self.recent.is_empty()
                && let Some(first) = state.composer().sticker_packs().and_then(|p| p.first())
            {
                self.tab = Tab::Pack(first.id);
            }
            self.tabs(ui, state);
        }
        ui.separator();
        let list: Option<Vec<StickerInfo>> = if searching {
            match state.composer().sticker_search() {
                Some((k, Some(found))) if k == self.search.trim() => {
                    Some(found.into_iter().cloned().collect())
                }
                _ => None,
            }
        } else {
            match self.tab {
                Tab::Recent => Some(self.recent.clone()),
                Tab::Pack(id) => {
                    requests.push(Request::StickerPack(id));
                    state
                        .composer()
                        .pack_stickers(id)
                        .map(|it| it.cloned().collect())
                }
            }
        };
        egui::ScrollArea::vertical()
            .id_salt("zalor-sticker-grid")
            .max_height(300.0)
            .auto_shrink([false, true])
            .show(ui, |ui| match list {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak(t("composer.stickers_loading"));
                    });
                }
                Some(list) if list.is_empty() => {
                    ui.weak(if searching {
                        t("composer.stickers_none_found")
                    } else {
                        t("composer.stickers_none")
                    });
                }
                Some(list) => {
                    for row in list.chunks(COLUMNS) {
                        ui.horizontal(|ui| {
                            for s in row {
                                if sticker_cell(ui, state, s).clicked() {
                                    picked = Some(s.clone());
                                }
                            }
                        });
                    }
                }
            });
        if let Some(s) = &picked {
            self.used(s);
        }
        (picked, requests)
    }

    fn tabs(&mut self, ui: &mut Ui, state: &State) {
        egui::ScrollArea::horizontal()
            .id_salt("zalor-sticker-tabs")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if !self.recent.is_empty()
                        && crate::widgets::icon_button(
                            ui,
                            super::icons::CLOCK_COUNTER_CLOCKWISE,
                            32.0,
                            t("common.recent"),
                            true,
                            self.tab == Tab::Recent,
                        )
                        .clicked()
                    {
                        self.tab = Tab::Recent;
                    }
                    let Some(packs) = state.composer().sticker_packs() else {
                        ui.spinner();
                        return;
                    };
                    for pack in packs {
                        let active = self.tab == Tab::Pack(pack.id);
                        let (rect, r) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                        let p = crate::theme::palette(ui);
                        if active {
                            ui.painter().rect_filled(rect, 6.0, p.row_selected);
                        } else if r.hovered() {
                            ui.painter().rect_filled(rect, 6.0, p.row_hover);
                        }
                        match pack
                            .icon_url
                            .as_deref()
                            .and_then(|u| crate::media::texture(ui, state, u))
                        {
                            Some(t) => {
                                egui::Image::new(&t).paint_at(ui, rect.shrink(3.0));
                            }
                            None => {
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    crate::icons::STICKER,
                                    egui::FontId::proportional(18.0),
                                    p.text_secondary,
                                );
                            }
                        }
                        if r.on_hover_text(&pack.name).clicked() {
                            self.tab = Tab::Pack(pack.id);
                        }
                    }
                });
            });
    }
}

fn sticker_cell(ui: &mut Ui, state: &State, s: &StickerInfo) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(CELL, CELL), Sense::click());
    let p = crate::theme::palette(ui);
    if r.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.row_hover);
    }
    match s
        .url
        .as_deref()
        .and_then(|u| crate::media::texture(ui, state, u))
    {
        Some(t) => {
            egui::Image::new(&t)
                .maintain_aspect_ratio(true)
                .paint_at(ui, rect.shrink(4.0));
        }
        None => {
            ui.painter().rect_filled(rect.shrink(8.0), 8.0, p.page_bg);
        }
    }
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    if s.text.is_empty() {
        r
    } else {
        r.on_hover_text(&s.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sticker(id: u64) -> StickerInfo {
        StickerInfo {
            id,
            cate_id: 1,
            kind: 7,
            url: Some(format!("https://s.test/{id}.webp")),
            sprite_url: None,
            text: String::new(),
        }
    }

    #[test]
    fn recent_is_most_recent_first_and_capped() {
        let mut p = StickerPanel::default();
        for i in 0..30 {
            p.used(&sticker(i));
        }
        p.used(&sticker(10));
        assert_eq!(p.recent.len(), MAX_RECENT);
        assert_eq!(p.recent[0].id, 10);
        assert_eq!(p.recent.iter().filter(|s| s.id == 10).count(), 1);
    }
}
