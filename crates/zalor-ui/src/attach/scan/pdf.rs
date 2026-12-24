//! The smallest PDF that holds scanned pages: one JPEG picture per page, A4 wide or tall.

use std::io::Write as _;

use image::RgbaImage;
use image::codecs::jpeg::JpegEncoder;

/// The short side of A4 in PDF points.
const A4: f32 = 595.0;
/// The longest side of a page readers accept, in points.
const MAX_POINTS: f32 = 14_400.0;
const QUALITY: u8 = 82;

/// `page` as a JPEG (no transparency: a scan has none).
pub fn jpeg(page: &RgbaImage) -> Result<Vec<u8>, String> {
    let rgb = image::DynamicImage::ImageRgba8(page.clone()).into_rgb8();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, QUALITY)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// The pages as one document.
pub fn pdf(pages: &[RgbaImage]) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("no pages".into());
    }
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    let io = |e: std::io::Error| e.to_string();
    // 1 is the catalog, 2 the page list; then three objects a page.
    let mut object = |out: &mut Vec<u8>, head: &str, stream: Option<&[u8]>| -> Result<(), String> {
        offsets.push(out.len());
        let id = offsets.len();
        match stream {
            None => write!(out, "{id} 0 obj\n<< {head} >>\nendobj\n").map_err(io)?,
            Some(data) => {
                write!(
                    out,
                    "{id} 0 obj\n<< {head} /Length {} >>\nstream\n",
                    data.len()
                )
                .map_err(io)?;
                out.extend_from_slice(data);
                out.extend_from_slice(b"\nendstream\nendobj\n");
            }
        }
        Ok(())
    };
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R ", 3 + i * 3))
        .collect();
    let kids = kids.concat();
    object(&mut out, "/Type /Catalog /Pages 2 0 R", None)?;
    let list = format!("/Type /Pages /Count {} /Kids [ {kids}]", pages.len());
    object(&mut out, &list, None)?;
    for (i, page) in pages.iter().enumerate() {
        let (w, h) = page.dimensions();
        #[allow(clippy::cast_precision_loss, reason = "picture sizes are small")]
        let (pw, ph) = if w <= h {
            (A4, A4 * h as f32 / w as f32)
        } else {
            (A4 * w as f32 / h as f32, A4)
        };
        let fit = (MAX_POINTS / pw.max(ph)).min(1.0);
        let (pw, ph) = (pw * fit, ph * fit);
        let base = 3 + i * 3;
        let head = format!(
            "/Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Contents {} 0 R \
             /Resources << /XObject << /P {} 0 R >> >>",
            base + 1,
            base + 2
        );
        object(&mut out, &head, None)?;
        let draw = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /P Do Q");
        object(&mut out, "", Some(draw.as_bytes()))?;
        let head = format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /DCTDecode"
        );
        object(&mut out, &head, Some(&jpeg(page)?))?;
    }
    let xref = out.len();
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).map_err(io)?;
    for offset in &offsets {
        writeln!(out, "{offset:010} 00000 n ").map_err(io)?;
    }
    write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    )
    .map_err(io)?;
    Ok(out)
}
