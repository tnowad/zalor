//! Drawing the login QR in the terminal.
//!
//! `reqqr` answers with `base64_qr` (a PNG) when `self_g=0` and with `qr_cnt`
//! (the payload URL) when `self_g=1` (`docs/re/prior-art.md` §2.4), and
//! [`QrCode`] carries whichever came back. Text output needs the payload, so
//! a PNG is first decoded back into it; if that fails the PNG is written to a
//! file instead.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, anyhow};
use base64::Engine as _;
use qrcode::render::unicode::Dense1x2;
use zalo_client::login::qr::QrCode;

/// How a QR ended up on screen.
pub enum Shown {
    Text(String),
    /// The PNG could not be read back; it was saved here.
    File(PathBuf),
}

/// Renders `code` as text, or saves its PNG as `login-qr.png` in `fallback_dir`.
pub fn show(code: &QrCode, light_terminal: bool, fallback_dir: &Path) -> anyhow::Result<Shown> {
    let png_payload = match (&code.content, &code.image_base64) {
        (Some(_), _) => None,
        (None, Some(b64)) => decode_png_payload(b64).ok(),
        (None, None) => return Err(anyhow!("the server sent no QR code")),
    };
    if let Some(payload) = code.content.as_deref().or(png_payload.as_deref()) {
        return Ok(Shown::Text(render(payload, light_terminal)?));
    }
    let b64 = code.image_base64.as_deref().unwrap_or_default();
    let png = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .context("QR image is not base64")?;
    std::fs::create_dir_all(fallback_dir)
        .with_context(|| format!("creating {}", fallback_dir.display()))?;
    let path = fallback_dir.join("login-qr.png");
    write_private(&path, &png).with_context(|| format!("writing {}", path.display()))?;
    Ok(Shown::File(path))
}

/// The code signs a phone's account in here: the file is this user's only.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(data)
}

/// The payload as Unicode half blocks (two modules per character row).
pub fn render(payload: &str, light_terminal: bool) -> anyhow::Result<String> {
    let code = qrcode::QrCode::new(payload.as_bytes()).context("encoding the QR payload")?;
    let (dark, light) = if light_terminal {
        (Dense1x2::Dark, Dense1x2::Light)
    } else {
        // On a dark background the blocks must be the light modules.
        (Dense1x2::Light, Dense1x2::Dark)
    };
    Ok(code
        .render::<Dense1x2>()
        .dark_color(dark)
        .light_color(light)
        .quiet_zone(true)
        .build())
}

/// Reads the payload out of a base64 PNG QR (optionally `data:` prefixed).
pub fn decode_png_payload(b64: &str) -> anyhow::Result<String> {
    let b64 = b64.split_once("base64,").map_or(b64, |(_, rest)| rest);
    let png = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .context("QR image is not base64")?;
    let img = zalor_ui::picture::decode(&png)
        .context("QR image is not a PNG")?
        .to_luma8();
    let (w, h) = img.dimensions();
    let mut prepared =
        rqrr::PreparedImage::prepare_from_greyscale(w as usize, h as usize, |x, y| {
            img.get_pixel(x as u32, y as u32).0[0]
        });
    let grids = prepared.detect_grids();
    let grid = grids
        .first()
        .ok_or_else(|| anyhow!("no QR code found in the image"))?;
    let (_, content) = grid.decode().map_err(|e| anyhow!("QR decode: {e}"))?;
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma};
    use std::time::Duration;

    const PAYLOAD: &str = "http://zaloapp.com/qr/l?tk=abcdef0123456789";

    /// A PNG of `payload`, 6 px per module with a 4-module quiet zone, as
    /// base64.
    fn png_b64(payload: &str) -> String {
        let code = qrcode::QrCode::new(payload.as_bytes()).unwrap();
        let n = code.width() as u32;
        let colors = code.to_colors();
        let (scale, quiet) = (6, 4);
        let side = (n + 2 * quiet) * scale;
        let img = GrayImage::from_fn(side, side, |x, y| {
            let (mx, my) = (x / scale, y / scale);
            let dark = mx >= quiet
                && my >= quiet
                && mx < n + quiet
                && my < n + quiet
                && colors[((my - quiet) * n + (mx - quiet)) as usize] == qrcode::Color::Dark;
            Luma([if dark { 0 } else { 255 }])
        });
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(png)
    }

    fn tmp() -> PathBuf {
        std::env::temp_dir()
    }

    fn code(content: Option<&str>, image: Option<String>) -> QrCode {
        QrCode {
            image_base64: image,
            content: content.map(str::to_owned),
            token_id: "zaloqr:v2_X".into(),
            expires_in: Duration::from_mins(3),
        }
    }

    #[test]
    fn png_is_read_back_into_its_payload() {
        let b64 = png_b64(PAYLOAD);
        assert_eq!(decode_png_payload(&b64).unwrap(), PAYLOAD);
        let prefixed = format!("data:image/png;base64,{b64}");
        assert_eq!(decode_png_payload(&prefixed).unwrap(), PAYLOAD);
        let Shown::Text(t) = show(&code(None, Some(b64)), false, &tmp()).unwrap() else {
            panic!("not drawn")
        };
        assert_eq!(t, render(PAYLOAD, false).unwrap());
    }

    #[test]
    fn payload_is_drawn_with_half_blocks() {
        let Shown::Text(t) = show(&code(Some(PAYLOAD), None), false, &tmp()).unwrap() else {
            panic!("not drawn")
        };
        assert!(t.contains('▀') || t.contains('▄'));
        // A version-3 code plus quiet zones: 37 modules -> 19 rows of text.
        let rows = t.lines().count();
        assert!((15..=30).contains(&rows), "{rows}");
        assert_ne!(t, render(PAYLOAD, true).unwrap());
    }

    #[test]
    fn unreadable_png_is_saved() {
        let blank = GrayImage::from_pixel(50, 50, Luma([255]));
        let mut png = Vec::new();
        blank
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let dir = tmp().join(format!("zalor-cli-qr-{}", std::process::id()));
        let Shown::File(path) = show(&code(None, Some(b64)), false, &dir).unwrap() else {
            panic!("blank image decoded")
        };
        assert_eq!(std::fs::read(&path).unwrap(), png);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
        let _ = std::fs::remove_dir_all(dir);
        assert!(show(&code(None, None), false, &tmp()).is_err());
    }
}
