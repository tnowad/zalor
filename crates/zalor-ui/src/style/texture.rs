//! The one way to upload an image as an egui texture: a 0-wide or 0-high image is refused.
//!
//! wgpu rejects a texture with a zero side ("Dimension Y is zero") and egui-wgpu panics on it, so
//! an empty capture, a failed decode or a malformed sheet must never reach `load_texture`.

use egui::{ColorImage, Context, TextureHandle, TextureOptions};

/// Whether an image of `size` (`[width, height]`) has no pixels.
pub fn is_empty(size: [usize; 2]) -> bool {
    size[0] == 0 || size[1] == 0
}

/// `ctx.load_texture`, or `None` (and a log line) for an image with a zero side or a pixel
/// buffer that does not match its size.
pub fn load(
    ctx: &Context,
    name: impl Into<String>,
    image: ColorImage,
    options: TextureOptions,
) -> Option<TextureHandle> {
    let name = name.into();
    if is_empty(image.size) || image.pixels.len() != image.size[0].saturating_mul(image.size[1]) {
        log::warn!(
            "not uploading texture {name}: {}x{} with {} pixels",
            image.size[0],
            image.size[1],
            image.pixels.len()
        );
        return None;
    }
    Some(ctx.load_texture(name, image, options))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_sized_images_are_refused_without_a_panic() {
        let ctx = Context::default();
        for size in [[0, 0], [0, 5], [5, 0]] {
            let image = ColorImage::new(size, Vec::new());
            assert!(load(&ctx, "t", image, TextureOptions::LINEAR).is_none());
        }
        let mut bad = ColorImage::filled([2, 2], egui::Color32::RED);
        bad.pixels.pop();
        assert!(load(&ctx, "t", bad, TextureOptions::LINEAR).is_none());
        let ok = ColorImage::filled([2, 3], egui::Color32::RED);
        assert_eq!(
            load(&ctx, "t", ok, TextureOptions::LINEAR).map(|t| t.size()),
            Some([2, 3])
        );
    }
}
