//! zalor's own branding: the app icon (`packaging/icons`, an indigo-to-teal square with a white
//! "Z" and an amber dot) and its gradient. Never the official client's logo or artwork.

use std::sync::Arc;

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, Context, Id, Painter, Rect, TextureHandle, TextureOptions};

/// The 128 px app icon, rendered from `packaging/icons/io.github.tnowad.Zalor.svg`.
pub const ICON_PNG: &[u8] = include_bytes!("../../../../packaging/icons/png/128x128.png");

/// The icon's gradient stops: indigo to teal.
pub const INDIGO: Color32 = Color32::from_rgb(0x4f, 0x46, 0xe5);
pub const TEAL: Color32 = Color32::from_rgb(0x0d, 0x94, 0x88);

/// The icon as a texture, uploaded once per context.
pub fn icon(ctx: &Context) -> Option<TextureHandle> {
    let id = Id::unique("zalor-brand-icon");
    if let Some(texture) = ctx.data(|d| d.get_temp::<Arc<TextureHandle>>(id)) {
        return Some((*texture).clone());
    }
    let image = crate::media::decode(ICON_PNG)
        .inspect_err(|e| log::warn!("cannot decode the app icon: {e}"))
        .ok()?;
    let texture = crate::texture::load(ctx, "zalor-icon", image, TextureOptions::LINEAR)?;
    ctx.data_mut(|d| d.insert_temp(id, Arc::new(texture.clone())));
    Some(texture)
}

/// Fills `rect` with the brand gradient, top-left indigo to bottom-right teal.
pub fn paint_gradient(painter: &Painter, rect: Rect) {
    let mid = Color32::from_rgb(
        u8::midpoint(INDIGO.r(), TEAL.r()),
        u8::midpoint(INDIGO.g(), TEAL.g()),
        u8::midpoint(INDIGO.b(), TEAL.b()),
    );
    let mut mesh = Mesh::default();
    for (pos, color) in [
        (rect.left_top(), INDIGO),
        (rect.right_top(), mid),
        (rect.right_bottom(), TEAL),
        (rect.left_bottom(), mid),
    ] {
        mesh.vertices.push(Vertex {
            pos,
            uv: WHITE_UV,
            color,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_decodes() {
        let image = crate::media::decode(super::ICON_PNG).unwrap();
        assert_eq!(image.size, [128, 128]);
    }
}
