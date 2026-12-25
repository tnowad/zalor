//! The Cloud storage page, "My Documents" (the original's `MY_CLOUD` screen of the zCloud tab,
//! `compact-app-pc.*.js` @16426000..16440000): the photos, videos, files and voice messages of
//! the My Cloud conversation in one place.
//!
//! - A title (the conversation's name) and "You have X of storage" (`STR_MY_CLOUD_TITLE`).
//! - "Data by media type" (`STR_GROUP_LABEL_MEDIA`): four tiles, Photos, Videos, Files and Voice
//!   messages, each with its size; a tile narrows the list to that kind.
//! - "All `<name>` data" (`STR_ALL_MEDIA_RAW`) with a toolbar: a select-all box ("Select" or
//!   "Selected N item(s) (size)"), the sort menu, view as list / grid. With a selection the
//!   toolbar turns into Download, Jump to message, Delete and Cancel.
//! - The list has the columns Name, Size, Conversation, Sent date; sixty items a page with a
//!   pager. Delete asks first (`STR_MY_CLOUD_DELETE_TITLE`, `STR_MY_CLOUD_DELETE_CONFIRM_DESC`)
//!   and removes the message for this account only.
//!
//! The filter menu of the original (`STR_MEDIA_TYPE`) is not offered for My Cloud
//! (`i && i !== sendToMeId`), only the tiles are. Paging and filtering are plain functions
//! ([`page_range`], [`page_count`]) and tested without a window.

use crate::components::scroll::finger_scroll;
use crate::tokens::{pad, text};
use std::collections::BTreeSet;
use std::ops::Range;

use egui::{Align2, Rect, RichText, Role, ScrollArea, Sense, Ui, WidgetInfo, vec2};
use zalor_model::my_docs::{self, DocItem, DocKind, DocSort, DocView, PAGE, TypeFilter};
use zalor_model::{ConvId, MsgId, State};

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::{focus_ring, touch_rows};
use crate::i18n::{t, tf};
use crate::tokens::{radius, size, space};
use crate::{input_mode, theme, time_fmt};

const ROW_HEIGHT: f32 = 40.0;
/// Below this width the page's side margins shrink.
const NARROW: f32 = 480.0;
const TILE_HEIGHT: f32 = 64.0;
const GRID_CELL: f32 = 132.0;

/// What the user asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocsAction {
    /// Save these files (url, name) into the downloads folder.
    Download(Vec<(String, String)>),
    /// Open the chat at this message.
    Jump(ConvId, MsgId),
    /// Delete these messages (row uids) for this account.
    Delete(Vec<u64>),
    /// Use it as a conversation: open the My Cloud chat.
    OpenChat(ConvId),
}

/// The page's own state.
#[derive(Default)]
pub struct MyDocs {
    kind: Option<DocKind>,
    filter: TypeFilter,
    query: String,
    sort: DocSort,
    view: DocView,
    page: usize,
    selected: BTreeSet<u64>,
    /// The delete confirmation is open for the selection.
    confirming: bool,
    /// How many messages were loaded when older history was last asked for.
    asked_at: Option<usize>,
}

zalo_redact::redacted_debug!(struct MyDocs { page, confirming, asked_at });

/// How many pages `len` items make (at least one), `Math.max(1, Math.ceil(count / 60))`.
pub fn page_count(len: usize) -> usize {
    len.div_ceil(PAGE).max(1)
}

/// The items of zero-based `page`, clamped to the last page.
pub fn page_range(len: usize, page: usize) -> Range<usize> {
    let page = page.min(page_count(len) - 1);
    let start = page * PAGE;
    start..(start + PAGE).min(len)
}

fn kind_key(kind: DocKind) -> &'static str {
    match kind {
        DocKind::Photo => "docs.photos",
        DocKind::Video => "docs.videos",
        DocKind::File => "docs.files",
        DocKind::Voice => "docs.voice",
        DocKind::Text => "docs.texts",
        DocKind::Link => "docs.links",
    }
}

fn sort_key(sort: DocSort) -> &'static str {
    match sort {
        DocSort::SizeDesc => "docs.sort_size_desc",
        DocSort::SizeAsc => "docs.sort_size_asc",
        DocSort::TimeDesc => "docs.sort_time_desc",
        DocSort::TimeAsc => "docs.sort_time_asc",
    }
}

fn size_text(bytes: u64) -> String {
    crate::message_log::human_size(bytes)
}

impl MyDocs {
    /// Called when the page is opened: back to the first page, nothing selected.
    pub fn enter(&mut self) {
        self.kind = None;
        self.filter = TypeFilter::All;
        self.query.clear();
        self.page = 0;
        self.selected.clear();
        self.confirming = false;
        self.asked_at = None;
    }

    /// Whether more history should be asked for: the list is only as complete as what is
    /// loaded, so the page keeps paging back until the conversation's start.
    pub fn wants_older(&mut self, state: &State) -> bool {
        let loaded = my_docs::loaded(state);
        if my_docs::has_older(state) && self.asked_at != Some(loaded) {
            self.asked_at = Some(loaded);
            return true;
        }
        false
    }

    /// Draws the page; returns what the user asked for.
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> Vec<DocsAction> {
        let p = theme::palette(ui);
        let mut out = Vec::new();
        let conv = my_docs::cloud_conv(state);
        let name = conv
            .as_ref()
            .and_then(|c| state.conversation(c))
            .map_or_else(|| t("docs.title").to_owned(), |c| c.name.clone());
        let all = my_docs::items(state, None, DocSort::TimeDesc);
        let usage = my_docs::usage(state);
        let mut items = my_docs::items(state, self.kind, self.sort);
        my_docs::narrow(&mut items, self.filter, &self.query);
        // Rows deleted elsewhere leave the selection.
        self.selected.retain(|u| items.iter().any(|i| i.uid == *u));
        if all.is_empty() && my_docs::has_older(state) {
            ui.ctx().request_repaint();
        }

        let side = if ui.available_width() < NARROW {
            pad::L
        } else {
            pad::XXL
        };
        egui::Frame::new()
            .fill(p.page_bg)
            .inner_margin(egui::Margin::symmetric(side, pad::XL))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                let scrolled = ScrollArea::vertical()
                    .auto_shrink(false)
                    .id_salt("my-docs-scroll")
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&name)
                                .font(theme::semibold(text::LARGE))
                                .color(p.text),
                        );
                        ui.label(
                            RichText::new(tf(
                                "docs.storage",
                                &[("size", &size_text(usage.total()))],
                            ))
                            .color(p.text_secondary),
                        );
                        if let Some(conv) = &conv
                            && Button::secondary(t("docs.open_chat")).show(ui).clicked()
                        {
                            out.push(DocsAction::OpenChat(conv.clone()));
                        }
                        ui.add_space(space::XL);
                        self.tiles(ui, usage);
                        ui.add_space(space::XL);
                        if crate::my_docs_picker::search_row(
                            ui,
                            "my-docs-type",
                            &mut self.filter,
                            &mut self.query,
                        ) {
                            self.page = 0;
                        }
                        ui.add_space(space::M);
                        self.toolbar(ui, state, &name, &items, &mut out);
                        ui.add_space(space::M);
                        if items.is_empty() {
                            EmptyState::new(t("docs.empty")).show(ui);
                        } else {
                            let range = page_range(items.len(), self.page);
                            match self.view {
                                DocView::List => {
                                    self.list(ui, state, &items[range.clone()], &name);
                                }
                                DocView::Grid => self.grid(ui, state, &items[range.clone()]),
                            }
                            self.pager(ui, items.len());
                        }
                    });
                finger_scroll(ui, &scrolled);
            });
        if self.confirming {
            self.confirm(ui, &items, &mut out);
        }
        out
    }

    fn tiles(&mut self, ui: &mut Ui, usage: my_docs::Usage) {
        let p = theme::palette(ui);
        ui.label(
            RichText::new(t("docs.by_type"))
                .font(theme::semibold(text::BODY))
                .color(p.text),
        );
        ui.add_space(space::S);
        let gap = 12.0;
        // Four in a row, two rows of two when narrow.
        let widest = DocKind::MEDIA
            .iter()
            .map(|kind| {
                let words = t(kind_key(*kind)).to_owned();
                let font = theme::semibold(text::SMALL);
                let color = egui::Color32::PLACEHOLDER;
                ui.painter().layout_no_wrap(words, font, color).size().x
            })
            .fold(0.0, f32::max);
        let fit = |per_row: f32| {
            (ui.available_width() - (per_row - 1.0) * gap) / per_row >= widest + 28.0
        };
        let per_row = if ui.available_width() >= 520.0 && fit(4.0) {
            4.0
        } else if fit(2.0) {
            2.0
        } else {
            1.0
        };
        let width = ((ui.available_width() - (per_row - 1.0) * gap) / per_row).floor();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            for kind in DocKind::MEDIA {
                let (rect, response) = ui.allocate_exact_size(
                    vec2(width, TILE_HEIGHT * theme::text_scale().max(1.0)),
                    Sense::click(),
                );
                let active = self.kind == Some(kind);
                response.widget_info(|| {
                    let name = format!("{}, {}", t(kind_key(kind)), size_text(usage.of(kind)));
                    WidgetInfo::selected(Role::Button, true, active, name)
                });
                let fill = if active {
                    p.row_selected
                } else if response.hovered() {
                    p.row_hover
                } else {
                    p.surface
                };
                ui.painter().rect_filled(rect, radius::CARD, fill);
                focus_ring(ui, &response, rect, radius::CARD, p.primary);
                ui.painter().text(
                    rect.left_top() + vec2(14.0, 14.0),
                    Align2::LEFT_CENTER,
                    t(kind_key(kind)),
                    theme::semibold(text::SMALL),
                    p.text,
                );
                let bytes = usage.of(kind);
                if bytes > 0 {
                    ui.painter().text(
                        rect.left_top() + vec2(14.0, 40.0),
                        Align2::LEFT_CENTER,
                        size_text(bytes),
                        crate::theme::regular(text::CAPTION),
                        p.text_secondary,
                    );
                }
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.kind = if active { None } else { Some(kind) };
                    self.page = 0;
                    self.selected.clear();
                }
            }
        });
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        state: &State,
        name: &str,
        items: &[DocItem],
        out: &mut Vec<DocsAction>,
    ) {
        let p = theme::palette(ui);
        let heading = match self.kind {
            Some(kind) => t(kind_key(kind)).to_owned(),
            None => tf("docs.all_data", &[("name", name)]),
        };
        ui.label(
            RichText::new(heading)
                .font(theme::semibold(text::BODY))
                .color(p.text),
        );
        ui.add_space(space::XS);
        let narrow = ui.available_width() < NARROW + 100.0;
        let label = if self.selected.is_empty() {
            t("docs.select").to_owned()
        } else {
            let bytes: u64 = items
                .iter()
                .filter(|i| self.selected.contains(&i.uid))
                .map(|i| i.size)
                .sum();
            tf(
                "docs.selected",
                &[
                    ("count", &self.selected.len().to_string()),
                    ("size", &size_text(bytes)),
                ],
            )
        };
        let all_selected = !items.is_empty() && self.selected.len() == items.len();
        let select_all = |ui: &mut Ui, selected: &mut BTreeSet<u64>| {
            let id = egui::Id::unique("my-docs-select-all");
            if Checkbox::new(id, all_selected, &label)
                .enabled(!items.is_empty())
                .show(ui)
                .clicked()
            {
                if all_selected {
                    selected.clear();
                } else {
                    *selected = items.iter().map(|i| i.uid).collect();
                }
            }
        };
        // A narrow page puts the buttons on a line of their own.
        if narrow {
            select_all(ui, &mut self.selected);
        }
        let height = input_mode::target(ui.ctx(), size::CONTROL);
        if narrow && !self.selected.is_empty() {
            ui.horizontal_wrapped(|ui| self.selection_buttons(ui, state, items, out));
            return;
        }
        ui.horizontal(|ui| {
            ui.set_min_height(height);
            if !narrow {
                select_all(ui, &mut self.selected);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.selected.is_empty() {
                    self.view_buttons(ui);
                    self.sort_menu(ui);
                } else {
                    self.selection_buttons(ui, state, items, out);
                }
            });
        });
    }

    fn view_buttons(&mut self, ui: &mut Ui) {
        // Right to left: the grid button first.
        for (view, key, glyph) in [
            (DocView::Grid, "docs.view_grid", crate::icons::SQUARES_FOUR),
            (DocView::List, "docs.view_list", "\u{2630}"),
        ] {
            if IconButton::new(glyph, t(key))
                .active(self.view == view)
                .show(ui)
                .clicked()
            {
                self.view = view;
            }
        }
    }

    fn sort_menu(&mut self, ui: &mut Ui) {
        let options = DocSort::ALL.map(|sort| (sort, t(sort_key(sort))));
        let name = t(sort_key(self.sort));
        if Dropdown::new("my-docs-sort", name)
            .width(220.0)
            .show(ui, &options, &mut self.sort)
        {
            self.page = 0;
        }
    }

    /// Cancel, Delete, Jump to message, Download (drawn right to left).
    fn selection_buttons(
        &mut self,
        ui: &mut Ui,
        state: &State,
        items: &[DocItem],
        out: &mut Vec<DocsAction>,
    ) {
        touch_rows(ui);
        let picked: Vec<&DocItem> = items
            .iter()
            .filter(|i| self.selected.contains(&i.uid))
            .collect();
        if Button::secondary(t("docs.cancel_selection"))
            .show(ui)
            .clicked()
        {
            self.selected.clear();
        }
        if Button::danger(t("docs.delete")).show(ui).clicked() {
            self.confirming = true;
        }
        let one = picked.len() == 1;
        if Button::secondary(t("docs.jump"))
            .enabled(one)
            .show(ui)
            .clicked()
            && let (Some(item), Some(conv)) = (picked.first(), my_docs::cloud_conv(state))
        {
            out.push(DocsAction::Jump(conv, item.server_id.clone()));
        }
        if Button::secondary(t("docs.download")).show(ui).clicked() {
            let files: Vec<(String, String)> = picked
                .iter()
                .filter_map(|i| Some((i.url.clone()?, file_name(i))))
                .collect();
            if !files.is_empty() {
                out.push(DocsAction::Download(files));
            }
            self.selected.clear();
        }
    }

    #[expect(clippy::too_many_lines, reason = "the header and the row painter")]
    fn list(&mut self, ui: &mut Ui, state: &State, page: &[DocItem], conv_name: &str) {
        let p = theme::palette(ui);
        let width = ui.available_width();
        // Columns: check + thumb 56, name flexible, size 110, conversation 160, date 140.
        // Narrow windows drop the conversation and the date, so the name keeps its room.
        let (size_w, conv_w, date_w) = if width < 620.0 {
            (90.0, 0.0, 0.0)
        } else {
            (110.0, 160.0, 140.0)
        };
        let name_w = (width - 56.0 - size_w - conv_w - date_w).max(80.0);
        let (head, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
        let mut x = head.min.x + 56.0;
        for (key, w, right) in [
            ("docs.col_name", name_w, false),
            ("docs.col_size", size_w, true),
            ("docs.col_conv", conv_w, false),
            ("docs.col_date", date_w, true),
        ] {
            if w <= 0.0 {
                continue;
            }
            let (pos, align) = if right {
                (
                    egui::pos2(x + w - 12.0, head.center().y),
                    Align2::RIGHT_CENTER,
                )
            } else {
                (egui::pos2(x, head.center().y), Align2::LEFT_CENTER)
            };
            ui.painter().text(
                pos,
                align,
                t(key),
                theme::semibold(text::CAPTION),
                p.text_secondary,
            );
            x += w;
        }
        ui.painter()
            .hline(head.x_range(), head.max.y, (1.0, p.divider));
        for item in page {
            let height = input_mode::target(ui.ctx(), ROW_HEIGHT);
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            let checked = self.selected.contains(&item.uid);
            response.widget_info(|| {
                WidgetInfo::selected(Role::CheckBox, true, checked, file_name(item))
            });
            if checked {
                ui.painter()
                    .rect_filled(rect, radius::SMALL, p.row_selected);
            } else if response.hovered() {
                ui.painter().rect_filled(rect, radius::SMALL, p.row_hover);
            }
            focus_ring(ui, &response, rect, radius::SMALL, p.primary);
            let box_rect =
                Rect::from_center_size(rect.left_center() + vec2(14.0, 0.0), vec2(16.0, 16.0));
            ui.painter().rect_stroke(
                box_rect,
                radius::HAIR,
                (1.5, if checked { p.primary } else { p.text_secondary }),
                egui::StrokeKind::Inside,
            );
            if checked {
                ui.painter().rect_filled(
                    box_rect.shrink(3.0),
                    crate::tokens::radius::HAIR,
                    p.primary,
                );
            }
            let thumb =
                Rect::from_center_size(rect.left_center() + vec2(40.0, 0.0), vec2(28.0, 28.0));
            paint_thumb(ui, state, item, thumb, 4.0);
            let mut x = rect.min.x + 56.0;
            let cy = rect.center().y;
            let mut job = egui::text::LayoutJob::simple_singleline(
                file_name(item),
                crate::theme::regular(text::SMALL),
                p.text,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(name_w - 12.0);
            let shown = ui.painter().layout_job(job);
            ui.painter()
                .galley(egui::pos2(x, cy - shown.size().y / 2.0), shown, p.text);
            x += name_w;
            ui.painter().text(
                egui::pos2(x + size_w - 12.0, cy),
                Align2::RIGHT_CENTER,
                if item.size > 0 {
                    size_text(item.size)
                } else {
                    String::new()
                },
                crate::theme::regular(text::SMALL),
                p.text,
            );
            x += size_w;
            if conv_w > 0.0 {
                let conv = ui.painter().layout(
                    conv_name.to_owned(),
                    crate::theme::regular(text::SMALL),
                    p.text_secondary,
                    conv_w - 12.0,
                );
                ui.painter().galley(
                    egui::pos2(x, cy - conv.size().y.min(16.0) / 2.0),
                    conv,
                    p.text_secondary,
                );
                x += conv_w;
                ui.painter().text(
                    egui::pos2(x + date_w - 12.0, cy),
                    Align2::RIGHT_CENTER,
                    date_text(item),
                    crate::theme::regular(text::SMALL),
                    p.text_secondary,
                );
            }
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                toggle(&mut self.selected, item.uid);
            }
        }
    }

    fn grid(&mut self, ui: &mut Ui, state: &State, page: &[DocItem]) {
        let p = theme::palette(ui);
        #[expect(
            clippy::cast_sign_loss,
            clippy::cast_possible_truncation,
            reason = "a column count of a positive width"
        )]
        let per_row = ((ui.available_width() / GRID_CELL).floor() as usize).max(1);
        for row in page.chunks(per_row) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::M, space::M);
                for item in row {
                    let (rect, response) = ui.allocate_exact_size(
                        vec2(GRID_CELL - 8.0, GRID_CELL - 8.0),
                        Sense::click(),
                    );
                    let checked = self.selected.contains(&item.uid);
                    response.widget_info(|| {
                        WidgetInfo::selected(Role::CheckBox, true, checked, file_name(item))
                    });
                    ui.painter().rect_filled(rect, radius::CARD, p.surface);
                    paint_thumb(
                        ui,
                        state,
                        item,
                        rect.shrink2(vec2(8.0, 8.0)).with_max_y(rect.max.y - 28.0),
                        6.0,
                    );
                    let label = ui.painter().layout(
                        file_name(item),
                        crate::theme::regular(text::BADGE),
                        p.text,
                        rect.width() - 12.0,
                    );
                    ui.painter().galley(
                        egui::pos2(rect.min.x + 6.0, rect.max.y - 24.0),
                        label,
                        p.text,
                    );
                    focus_ring(ui, &response, rect, radius::CARD, p.primary);
                    if checked {
                        ui.painter().rect_stroke(
                            rect,
                            radius::CARD,
                            (2.0, p.primary),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        toggle(&mut self.selected, item.uid);
                    }
                }
            });
        }
    }

    /// Previous / next and "page / pages" (the original's `CloudToolPagination`).
    fn pager(&mut self, ui: &mut Ui, len: usize) {
        let pages = page_count(len);
        if pages <= 1 {
            return;
        }
        self.page = self.page.min(pages - 1);
        ui.add_space(space::M);
        ui.horizontal(|ui| {
            if IconButton::new("\u{2039}", t("docs.page_prev"))
                .enabled(self.page > 0)
                .show(ui)
                .clicked()
            {
                self.page -= 1;
            }
            ui.label(format!("{} / {pages}", self.page + 1));
            if IconButton::new("\u{203A}", t("docs.page_next"))
                .enabled(self.page + 1 < pages)
                .show(ui)
                .clicked()
            {
                self.page += 1;
            }
        });
    }

    /// "Delete data": `STR_MY_CLOUD_DELETE_TITLE`, `STR_MY_CLOUD_DELETE_CONFIRM_DESC`.
    fn confirm(&mut self, ui: &Ui, items: &[DocItem], out: &mut Vec<DocsAction>) {
        let picked: Vec<&DocItem> = items
            .iter()
            .filter(|i| self.selected.contains(&i.uid))
            .collect();
        let bytes: u64 = picked.iter().map(|i| i.size).sum();
        let (decided, ()) = ConfirmDialog::new(
            "my-docs-delete",
            t("docs.delete_title"),
            t("docs.delete_ok"),
        )
        .danger()
        .show(ui.ctx(), |ui| {
            ui.label(tf("docs.delete_desc", &[("size", &size_text(bytes))]));
        });
        if decided == Some(Choice::Confirm) {
            out.push(DocsAction::Delete(picked.iter().map(|i| i.uid).collect()));
            self.selected.clear();
        }
        if decided.is_some() {
            self.confirming = false;
        }
    }

    /// Rows that were deleted leave the selection (called after the model confirmed).
    pub fn forget(&mut self, uids: &[u64]) {
        for u in uids {
            self.selected.remove(u);
        }
    }
}

fn toggle(selected: &mut BTreeSet<u64>, uid: u64) {
    if !selected.remove(&uid) {
        selected.insert(uid);
    }
}

/// The name shown for an item: the file name, or a label for a photo or a voice message that
/// has none.
fn file_name(item: &DocItem) -> String {
    let name = item.name.trim();
    if !name.is_empty() && item.kind != DocKind::Photo {
        return name.to_owned();
    }
    match item.kind {
        DocKind::Photo => t("docs.photo_name").to_owned(),
        DocKind::Voice => t("docs.voice_name").to_owned(),
        DocKind::Video => t("docs.video_name").to_owned(),
        DocKind::File | DocKind::Text | DocKind::Link => name.to_owned(),
    }
}

fn date_text(item: &DocItem) -> String {
    time_fmt::local_date(item.ts).map_or_else(String::new, |d| {
        format!(
            "{:02}/{:02}/{}",
            chrono::Datelike::day(&d),
            chrono::Datelike::month(&d),
            chrono::Datelike::year(&d)
        )
    })
}

/// The picture of a photo or video; a tinted square with a letter for the other kinds.
fn paint_thumb(ui: &Ui, state: &State, item: &DocItem, rect: Rect, radius: f32) {
    let p = theme::palette(ui);
    if let Some(texture) = item
        .thumb_url
        .as_deref()
        .filter(|_| matches!(item.kind, DocKind::Photo | DocKind::Video))
        .and_then(|u| crate::media::texture(ui, state, u))
    {
        egui::Image::new(&texture)
            .corner_radius(radius)
            .fit_to_exact_size(rect.size())
            .paint_at(ui, rect);
        return;
    }
    ui.painter().rect_filled(rect, radius, p.input_bg);
    let glyph = match item.kind {
        DocKind::Photo => crate::icons::IMAGE,
        DocKind::Video => crate::icons::VIDEO,
        DocKind::File | DocKind::Text => crate::icons::FILE,
        DocKind::Voice => crate::icons::MICROPHONE,
        DocKind::Link => crate::icons::LINK,
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional((rect.height() * 0.5).clamp(12.0, 28.0)),
        p.text_secondary,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_hold_sixty_items_and_there_is_always_one_page() {
        assert_eq!(page_count(0), 1);
        assert_eq!(page_count(60), 1);
        assert_eq!(page_count(61), 2);
        assert_eq!(page_range(130, 2), 120..130);
        assert_eq!(page_range(130, 9), 120..130, "clamped to the last page");
        assert_eq!(page_range(0, 0), 0..0);
    }

    #[test]
    fn toggling_a_row_selects_and_deselects_it() {
        let mut s = BTreeSet::new();
        toggle(&mut s, 3);
        assert!(s.contains(&3));
        toggle(&mut s, 3);
        assert!(s.is_empty());
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn deleting_documents_fits() {
        let mut docs = MyDocs::default();
        fits_a_finger("my-docs-delete", |ui| {
            docs.confirm(ui, &[], &mut Vec::new());
        });
    }
}
