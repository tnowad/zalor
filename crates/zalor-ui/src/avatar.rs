//! Avatars: a circle in a stable colour with the name's initials.
//!
//! Shared by the chat list and the message log (and later the header and info panel), so
//! loading real pictures (docs/ui-reference.md §5 step 10) changes one place.

use egui::{Align2, Color32, Painter, Pos2, Rect, Ui, Vec2, vec2};
use zalor_model::State;

use crate::{media, theme};

/// Initials of a name: the first letters of its first and last words.
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().and_then(|w| w.chars().next());
    let last = words.next_back().and_then(|w| w.chars().next());
    first
        .into_iter()
        .chain(last)
        .flat_map(char::to_uppercase)
        .collect()
}

/// A stable colour per key (a conversation or user id).
pub fn color(key: &str) -> Color32 {
    let hash = key.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    let hue = f32::from(u16::try_from(hash % 360).unwrap_or(0)) / 360.0;
    egui::ecolor::Hsva::new(hue, 0.45, 0.75, 1.0).into()
}

/// Paints the picture at `url` as a `diameter` circle centred on `center`, once it is loaded
/// ([`media::texture`]); until then, or without a URL, the initials of `name` ([`paint`]).
pub fn show(
    ui: &Ui,
    state: &State,
    center: Pos2,
    diameter: f32,
    (name, key): (&str, &str),
    url: Option<&str>,
) {
    let rect = Rect::from_center_size(center, Vec2::splat(diameter));
    if !ui.is_rect_visible(rect) {
        return;
    }
    if let Some(texture) = url.and_then(|url| media::texture(ui, state, url)) {
        egui::Image::new(&texture)
            .uv(square_uv(texture.size_vec2()))
            .corner_radius(diameter / 2.0)
            .paint_at(ui, rect);
    } else {
        paint(ui.painter(), center, diameter, name, key);
    }
}

/// The centred square of a picture of `size`, in texture coordinates.
pub fn square_uv(size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    let square = size.x.min(size.y);
    let inset = vec2((size.x - square) / size.x, (size.y - square) / size.y) / 2.0;
    Rect::from_min_max(Pos2::ZERO + inset, Pos2::new(1.0, 1.0) - inset)
}

/// Paints a `diameter` avatar for `name` centred on `center`, coloured by `key`.
pub fn paint(painter: &Painter, center: Pos2, diameter: f32, name: &str, key: &str) {
    painter.circle_filled(center, diameter / 2.0, color(key));
    painter.text(
        center,
        Align2::CENTER_CENTER,
        initials(name),
        theme::semibold((diameter * 0.36).round()),
        Color32::WHITE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_of_vietnamese_names() {
        assert_eq!(initials("Nguyễn Văn Ánh"), "NÁ");
        assert_eq!(initials("đức"), "Đ");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn square_crop_of_wide_and_tall_pictures() {
        let wide = square_uv(vec2(200.0, 100.0));
        assert_eq!(
            wide,
            Rect::from_min_max(Pos2::new(0.25, 0.0), Pos2::new(0.75, 1.0))
        );
        let tall = square_uv(vec2(100.0, 400.0));
        assert_eq!(
            tall,
            Rect::from_min_max(Pos2::new(0.0, 0.375), Pos2::new(1.0, 0.625))
        );
    }

    #[test]
    fn colours_are_stable() {
        assert_eq!(color("abc"), color("abc"));
        assert_ne!(color("abc"), color("abd"));
    }
}
