//! Turning a [`QrImage`] into pixels.

use egui::{Color32, ColorImage};
use zalor_model::QrImage;

/// Pixels per module when drawing a module matrix.
const MODULE_PX: usize = 8;
/// Light border around the code, in modules (the QR spec asks for 4).
const QUIET_ZONE: usize = 4;

/// Decodes or rasterises a QR code.
pub fn to_color_image(image: &QrImage) -> Result<ColorImage, String> {
    match image {
        QrImage::Png(bytes) => {
            let rgba = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
                .map_err(|e| format!("QR image: {e}"))?
                .to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
        }
        QrImage::Modules { size, dark } => {
            if *size == 0 || dark.len() != size * size {
                return Err(format!("QR matrix: {} modules for size {size}", dark.len()));
            }
            let side = (size + 2 * QUIET_ZONE) * MODULE_PX;
            let mut pixels = vec![Color32::WHITE; side * side];
            for (i, _) in dark.iter().enumerate().filter(|(_, d)| **d) {
                let (mx, my) = (i % size + QUIET_ZONE, i / size + QUIET_ZONE);
                for y in my * MODULE_PX..(my + 1) * MODULE_PX {
                    let row = y * side;
                    pixels[row + mx * MODULE_PX..row + (mx + 1) * MODULE_PX].fill(Color32::BLACK);
                }
            }
            Ok(ColorImage::new([side, side], pixels))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_are_scaled_with_quiet_zone() {
        let img = to_color_image(&QrImage::Modules {
            size: 2,
            dark: vec![true, false, false, true],
        })
        .unwrap();
        let side = (2 + 2 * QUIET_ZONE) * MODULE_PX;
        assert_eq!(img.size, [side, side]);
        let px = |x: usize, y: usize| img.pixels[y * side + x];
        let q = QUIET_ZONE * MODULE_PX;
        assert_eq!(px(0, 0), Color32::WHITE);
        assert_eq!(px(q, q), Color32::BLACK);
        assert_eq!(px(q + MODULE_PX, q), Color32::WHITE);
        assert_eq!(px(q + MODULE_PX + 1, q + MODULE_PX + 1), Color32::BLACK);
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(
            to_color_image(&QrImage::Modules {
                size: 3,
                dark: vec![true]
            })
            .is_err()
        );
        assert!(to_color_image(&QrImage::Png(b"not a png".to_vec())).is_err());
    }
}
