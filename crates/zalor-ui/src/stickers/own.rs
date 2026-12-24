//! The pictures of the person's own stickers, decoded when first on screen.

use std::collections::HashMap;

use egui::{ColorImage, Context, Id, Rect, Sense, TextureHandle, TextureOptions, Ui, vec2};
use zalor_model::my_stickers::OwnSticker;

use crate::i18n::t;
use crate::tokens::radius;

/// By sticker: its texture, or that its bytes are no picture.
#[derive(Clone, Default)]
struct Textures(HashMap<(u64, usize), Option<TextureHandle>>);

fn texture(ctx: &Context, s: &OwnSticker) -> Option<TextureHandle> {
    let key = (s.id, s.png.len());
    let id = Id::unique("zalor-own-stickers");
    if let Some(known) = ctx.data(|d| d.get_temp::<Textures>(id)?.0.get(&key).cloned()) {
        return known;
    }
    let texture = crate::picture::decode(&s.png).ok().and_then(|image| {
        let rgba = image.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        crate::texture::load(
            ctx,
            format!("own-sticker:{}", s.id),
            ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
            TextureOptions::LINEAR,
        )
    });
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Textures>(id)
            .0
            .insert(key, texture.clone());
    });
    texture
}

/// Drops the textures of stickers that are no longer kept.
pub(crate) fn keep_only(ctx: &Context, kept: &[OwnSticker]) {
    let id = Id::unique("zalor-own-stickers");
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Textures>(id)
            .0
            .retain(|(sticker, _), _| kept.iter().any(|s| s.id == *sticker));
    });
}

/// Draws `s` inside `rect`, its sides kept.
pub(crate) fn paint(ui: &Ui, rect: Rect, s: &OwnSticker) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = crate::theme::palette(ui);
    let Some(texture) = texture(ui.ctx(), s) else {
        ui.painter()
            .rect_filled(rect.shrink(rect.width() * 0.1), radius::CARD, p.page_bg);
        return;
    };
    let size = texture.size_vec2();
    let size = size * (rect.width() / size.x).min(rect.height() / size.y);
    egui::Image::new(&texture).paint_at(ui, Rect::from_center_size(rect.center(), size));
}

/// One own sticker in a grid: the picture and its click.
pub(crate) fn cell(
    ui: &mut Ui,
    cell: Rect,
    side: f32,
    s: &OwnSticker,
    salt: &str,
) -> egui::Response {
    let id = ui.scope_id().with(("own-sticker", salt, s.id));
    let r = ui
        .interact(cell, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t("sticker.own")));
    let p = crate::theme::palette(ui);
    if r.hovered() || r.has_focus() {
        ui.painter()
            .rect_filled(cell.shrink(2.0), radius::CONTROL, p.row_hover);
    }
    paint(
        ui,
        Rect::from_center_size(cell.center(), vec2(side, side)),
        s,
    );
    crate::components::focus_ring(ui, &r, cell.shrink(2.0), radius::CONTROL, p.primary);
    r
}
