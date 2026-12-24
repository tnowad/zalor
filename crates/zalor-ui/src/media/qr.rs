//! Turning a [`QrImage`] into pixels.

use egui::{Color32, ColorImage};
use zalor_model::QrImage;

/// Pixels per module when drawing a module matrix.
const MODULE_PX: usize = 8;
/// Light border around the code, in modules (the QR spec asks for 4).
const QUIET_ZONE: usize = 4;
/// The least side of the code in a saved picture, in pixels.
const PICTURE_SIDE: u32 = 600;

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

/// The code as a PNG another app can scan from a gallery: at least [`PICTURE_SIDE`] pixels, with
/// a white border.
pub fn to_png(image: &QrImage) -> Result<Vec<u8>, String> {
    let code = to_color_image(image)?;
    let [width, height] = code.size;
    if width == 0 || height == 0 {
        return Err("the QR code has no pixels".to_owned());
    }
    let pixels: Vec<u8> = code.pixels.iter().flat_map(Color32::to_array).collect();
    let code = image::RgbaImage::from_raw(width as u32, height as u32, pixels)
        .ok_or("the QR code has no pixels")?;
    let scale = PICTURE_SIDE.div_ceil(width.max(height) as u32);
    let code = image::imageops::resize(
        &code,
        code.width() * scale,
        code.height() * scale,
        image::imageops::FilterType::Nearest,
    );
    let border = code.width() / 8;
    let mut picture = image::RgbaImage::from_pixel(
        code.width() + 2 * border,
        code.height() + 2 * border,
        image::Rgba([255; 4]),
    );
    image::imageops::overlay(&mut picture, &code, border.into(), border.into());
    let mut png = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| format!("QR image: {e}"))?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_picture_is_large_and_has_a_white_border() {
        let png = to_png(&QrImage::Modules {
            size: 21,
            dark: vec![true; 21 * 21],
        })
        .unwrap();
        let picture = image::load_from_memory(&png).unwrap().to_rgba8();
        assert!(picture.width() >= PICTURE_SIDE);
        assert_eq!(picture.width(), picture.height());
        assert_eq!(picture.get_pixel(0, 0).0, [255; 4]);
        let middle = picture.width() / 2;
        assert_eq!(picture.get_pixel(middle, middle).0, [0, 0, 0, 255]);
    }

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
