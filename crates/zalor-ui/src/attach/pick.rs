//! Native file dialogs (rfd, run on a background thread so the frame never blocks), dropped
//! files and pasted images, turned into what the model's send intents take.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use zalor_model::{MediaSource, PickedPhoto};

/// `supportPhoto` of Zalo PC minus `jxl`, which zalor cannot decode (sent as a file instead).
pub const PHOTO_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp"];
/// `maxNumberOfFile`: photos per album / files per pick (Zalo PC default).
pub const MAX_PER_SEND: usize = 9;

/// What a dialog picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    Photos,
    Files,
}

/// Opens the native dialog on a thread; the answer (empty when cancelled) arrives on the
/// receiver.
pub fn spawn_dialog(kind: PickKind) -> Receiver<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("zalor-file-dialog".into())
        .spawn(move || {
            let dialog = rfd::FileDialog::new();
            let picked = match kind {
                PickKind::Photos => dialog
                    .set_title("Send photos")
                    .add_filter("Images", PHOTO_EXTENSIONS)
                    .pick_files(),
                PickKind::Files => dialog.set_title("Send files").pick_files(),
            };
            let _ = tx.send(picked.unwrap_or_default());
        });
    if let Err(e) = spawned {
        log::warn!("cannot open the file dialog: {e}");
    }
    rx
}

/// Whether `path` is sent as a photo (by extension, as Zalo PC decides).
pub fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PHOTO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A photo on disk, with its size and (when its header reads) its dimensions.
pub fn photo_from_path(path: PathBuf) -> PickedPhoto {
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    let dimensions = image::image_dimensions(&path).ok();
    PickedPhoto {
        source: MediaSource::Path(path),
        size,
        dimensions,
    }
}

/// A file on disk with its size.
pub fn file_from_path(path: PathBuf) -> (MediaSource, u64) {
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    (MediaSource::Path(path), size)
}

/// Encoded image bytes in memory (`clipboard.png`, `screenshot.png`).
pub fn photo_from_png(name: &str, png: Vec<u8>, dimensions: (u32, u32)) -> PickedPhoto {
    let size = png.len() as u64;
    PickedPhoto {
        source: MediaSource::Bytes {
            name: name.to_owned(),
            data: Arc::from(png),
        },
        size,
        dimensions: Some(dimensions),
    }
}

/// A pasted image (egui's `Event::PasteImage`) as PNG.
pub fn color_image_png(img: &egui::ColorImage) -> Result<(Vec<u8>, (u32, u32)), String> {
    let [w, h] = img.size;
    let (w, h) = (
        u32::try_from(w).map_err(|e| e.to_string())?,
        u32::try_from(h).map_err(|e| e.to_string())?,
    );
    let raw: Vec<u8> = img
        .pixels
        .iter()
        .flat_map(egui::Color32::to_srgba_unmultiplied)
        .collect();
    let rgba = image::RgbaImage::from_raw(w, h, raw).ok_or("bad pasted image size")?;
    let mut out = Vec::new();
    rgba.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok((out, (w, h)))
}

/// Dropped or picked paths split into photos and other files, in order.
pub fn split_paths(paths: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    paths.into_iter().partition(|p| is_photo(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_are_told_apart_by_extension() {
        let (photos, files) = split_paths(vec![
            "/a/x.JPG".into(),
            "/a/y.pdf".into(),
            "/a/z.webp".into(),
            "/a/w.jxl".into(),
            "/a/noext".into(),
        ]);
        assert_eq!(photos, [PathBuf::from("/a/x.JPG"), "/a/z.webp".into()]);
        assert_eq!(files.len(), 3);
    }

    #[test]
    fn pasted_images_become_png() {
        let img = egui::ColorImage::new([3, 2], vec![egui::Color32::RED; 6]);
        let (png, dims) = color_image_png(&img).unwrap();
        assert_eq!(dims, (3, 2));
        let back = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(back.get_pixel(2, 1).0, [255, 0, 0, 255]);
        let p = photo_from_png("clipboard.png", png, dims);
        assert_eq!(p.source.name(), "clipboard.png");
        assert_eq!(p.dimensions, Some((3, 2)));
    }
}
