//! The tiles and rows of the storage view.

use std::collections::BTreeSet;

use egui::{Align2, CornerRadius, Id, Pos2, Rect, Sense, Ui, Vec2, vec2};
use zalor_model::{Command, ConvId, State};

use super::view::Columns;
use super::{Item, Tab};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::list_row::ListRow;
use crate::components::{focus_ring, menu_body};
use crate::group_admin::Out;
use crate::i18n::t;
use crate::message_log::human_size;
use crate::tokens::{radius, size, space};
use crate::{avatar, icons, media, theme};

/// The side of a small tile.
const TILE: f32 = 104.0;
const GAP: f32 = 6.0;

/// What every tile and row of one list shares.
pub struct Row<'a> {
    pub conv: &'a ConvId,
    /// The ticked rows, in selection mode: a click then ticks instead of opening.
    pub selected: Option<&'a mut BTreeSet<u64>>,
    /// The row "Jump to date" scrolls to.
    pub scroll_to: Option<u64>,
}

fn toggle(selected: &mut BTreeSet<u64>, uid: u64) {
    if !selected.remove(&uid) {
        selected.insert(uid);
    }
}

/// The name a saved item gets.
pub fn file_name(item: &Item) -> String {
    if item.name.trim().is_empty() {
        item.url
            .as_deref()
            .and_then(|u| u.rsplit('/').next())
            .unwrap_or("file")
            .split('?')
            .next()
            .unwrap_or("file")
            .to_owned()
    } else {
        item.name.clone()
    }
}

/// "Delete for me", as the PC's storage view deletes the message behind an item.
fn delete_entry(ui: &mut Ui, conv: &ConvId, item: &Item, out: &mut Out) {
    if crate::components::menu::danger(ui, crate::icons::X, t("gadmin.delete_for_me")).clicked() {
        out.delete.push((conv.clone(), item.uid));
        ui.close();
    }
}

/// The tiles per row and their side, for `inner` points between the margins.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // a handful of tiles per row
pub fn grid(columns: Columns, inner: f32) -> (usize, f32) {
    let filled = |n: usize| ((inner - (n - 1) as f32 * GAP) / n as f32).floor();
    match columns {
        Columns::Auto => {
            let n = ((inner + GAP) / (TILE + GAP)).floor().max(1.0) as usize;
            (n, TILE)
        }
        Columns::Three => (3, filled(3)),
        Columns::Four => (4, filled(4)),
    }
}

#[allow(clippy::cast_precision_loss)] // a handful of tiles per row
pub fn media_grid(
    ui: &mut Ui,
    state: &State,
    mut row: Row<'_>,
    columns: Columns,
    items: &[&Item],
    out: &mut Out,
) {
    let (per_row, side) = grid(columns, ui.available_width() - 32.0);
    for (r, chunk) in items.chunks(per_row).enumerate() {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), side + GAP), Sense::hover());
        for (c, item) in chunk.iter().enumerate() {
            let tile = Rect::from_min_size(
                Pos2::new(rect.min.x + 16.0 + c as f32 * (side + GAP), rect.min.y),
                Vec2::splat(side),
            );
            if row.scroll_to == Some(item.uid) {
                ui.scroll_to_rect(tile, Some(egui::Align::TOP));
            }
            if !ui.is_rect_visible(tile) {
                continue;
            }
            paint_tile(ui, state, tile, item);
            let response = ui
                .interact(
                    tile,
                    ui.scope_id().with(("storage-media", r, c, item.uid)),
                    Sense::click(),
                )
                .on_hover_text(format!(
                    "{} · {}",
                    state.display_name(&item.sender),
                    item.name
                ));
            crate::components::named(&response, || {
                format!("{} · {}", state.display_name(&item.sender), item.name)
            });
            let p = theme::palette(ui);
            focus_ring(ui, &response, tile, radius::CONTROL, p.primary);
            if let Some(selected) = row.selected.as_deref_mut() {
                let on = selected.contains(&item.uid);
                if on {
                    ui.painter().rect_stroke(
                        tile,
                        CornerRadius::same(radius::CONTROL),
                        egui::Stroke::new(3.0, p.primary),
                        egui::StrokeKind::Inside,
                    );
                }
                let mark =
                    Rect::from_min_size(tile.min + Vec2::splat(space::XS), Vec2::splat(size::ICON));
                if on {
                    ui.painter()
                        .circle_filled(mark.center(), size::ICON / 2.0, p.primary_fill);
                    ui.painter().text(
                        mark.center(),
                        Align2::CENTER_CENTER,
                        icons::CHECK,
                        egui::FontId::proportional(size::ICON_SMALL),
                        p.on_primary,
                    );
                }
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, &item.name)
                });
                if response.clicked() {
                    toggle(selected, item.uid);
                }
                continue;
            }
            tile_actions(ui, state, row.conv, item, &response, out);
        }
    }
}

fn paint_tile(ui: &mut Ui, state: &State, tile: Rect, item: &Item) {
    let p = theme::palette(ui);
    let texture = item
        .thumb
        .as_deref()
        .and_then(|u| media::texture(ui, state, u))
        .filter(|_| !item.video);
    if let Some(texture) = texture {
        egui::Image::new(&texture)
            .uv(avatar::square_uv(texture.size_vec2()))
            .corner_radius(radius::CONTROL)
            .paint_at(ui, tile);
    } else {
        ui.painter()
            .rect_filled(tile, CornerRadius::same(radius::CONTROL), p.input_bg);
        ui.painter().text(
            tile.center(),
            Align2::CENTER_CENTER,
            if item.video {
                icons::PLAY
            } else {
                icons::IMAGE
            },
            egui::FontId::proportional(size::ICON_LARGE),
            p.text_secondary,
        );
    }
}

/// Open on a click; open, save, select and delete on a right click or long press.
fn tile_actions(
    ui: &Ui,
    state: &State,
    conv: &ConvId,
    item: &Item,
    response: &egui::Response,
    out: &mut Out,
) {
    if state.sharing_blocked(conv) {
        response.context_menu(|ui| menu_body(ui, |ui| delete_entry(ui, conv, item, out)));
    } else if let Some(url) = &item.url {
        if response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        response.context_menu(|ui| {
            menu_body(ui, |ui| {
                if crate::components::menu::entry(
                    ui,
                    crate::icons::ARROW_SQUARE_OUT,
                    t("gadmin.open"),
                )
                .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    ui.close();
                }
                if crate::components::menu::entry(
                    ui,
                    crate::icons::DOWNLOAD_SIMPLE,
                    t("gadmin.save"),
                )
                .clicked()
                {
                    out.raw.push(Command::SaveFile {
                        url: url.clone(),
                        name: file_name(item),
                    });
                    ui.close();
                }
                delete_entry(ui, conv, item, out);
            });
        });
    }
}

/// A tick box before a row, in selection mode.
fn tick(ui: &mut Ui, selected: &mut BTreeSet<u64>, item: &Item, name: &str) {
    let id = Id::unique(("storage-tick", item.uid, &item.name));
    ui.horizontal(|ui| {
        ui.add_space(space::L);
        let on = selected.contains(&item.uid);
        let label = format!("{name} · {}", human_size(item.size));
        let shown = if item.tab == Tab::Links { name } else { &label };
        if Checkbox::new(id, on, shown).show_row(ui, None).clicked() {
            toggle(selected, item.uid);
        }
    });
}

pub fn file_row(ui: &mut Ui, state: &State, mut row: Row<'_>, item: &Item, out: &mut Out) {
    let name = file_name(item);
    if let Some(selected) = row.selected.as_deref_mut() {
        tick(ui, selected, item, &name);
        return;
    }
    let detail = format!(
        "{} · {}",
        human_size(item.size),
        state.display_name(&item.sender)
    );
    let conv = row.conv;
    let blocked = item.tab == Tab::Media && state.sharing_blocked(conv);
    let icon = match item.tab {
        Tab::Media if item.video => icons::PLAY,
        Tab::Media => icons::IMAGE,
        _ => icons::FILE,
    };
    let id = Id::unique(("storage-file", item.uid, &item.name));
    let response = ListRow::new(id, &name)
        .icon(icon)
        .subtitle(&detail)
        .stack_trailing()
        .show_with(ui, |ui| {
            let Some(url) = item.url.as_ref().filter(|_| !blocked) else {
                return;
            };
            if Button::secondary(t("gadmin.save")).show(ui).clicked() {
                out.raw.push(Command::SaveFile {
                    url: url.clone(),
                    name: file_name(item),
                });
            }
            if Button::secondary(t("gadmin.open")).show(ui).clicked() {
                out.open_file = Some((url.clone(), file_name(item)));
            }
        });
    response.context_menu(|ui| menu_body(ui, |ui| delete_entry(ui, conv, item, out)));
}

pub fn link_row(ui: &mut Ui, state: &State, mut row: Row<'_>, item: &Item, out: &mut Out) {
    if let Some(selected) = row.selected.as_deref_mut() {
        tick(ui, selected, item, &item.name);
        return;
    }
    let p = theme::palette(ui);
    let conv = row.conv;
    let id = Id::unique(("storage-link", item.uid, &item.name));
    let response = ListRow::new(id, &item.name)
        .icon(icons::LINK)
        .subtitle(state.display_name(&item.sender))
        .tint(Some(p.primary))
        .show(ui);
    let Some(url) = &item.url else {
        return;
    };
    if response.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    response.context_menu(|ui| {
        menu_body(ui, |ui| {
            if crate::components::menu::entry(ui, crate::icons::ARROW_SQUARE_OUT, t("gadmin.open"))
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                ui.close();
            }
            if !state.sharing_blocked(conv)
                && crate::components::menu::entry(ui, crate::icons::LINK, t("gadmin.copy_link"))
                    .clicked()
            {
                ui.ctx().copy_text(url.clone());
                ui.close();
            }
            delete_entry(ui, conv, item, out);
        });
    });
}
