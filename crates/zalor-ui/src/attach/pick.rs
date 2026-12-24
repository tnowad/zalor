//! Native file dialogs (rfd, run on a background thread so the frame never blocks), dropped
//! files and pasted images, turned into what the model's send intents take.

use crate::i18n::t;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use zalor_model::{MediaSource, PickedPhoto, PickedVideo};

/// `supportPhoto` of Zalo PC minus `jxl`, which zalor cannot decode (sent as a file instead).
pub const PHOTO_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp"];
/// `maxNumberOfFile`: photos per album / files per pick (Zalo PC default).
pub const MAX_PER_SEND: usize = 9;

/// What a dialog picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    Photos,
    Files,
    Folder,
    /// Photos to open in the editor before sending.
    EditPhotos,
    /// Photos and videos to send (a phone's media picker).
    Media,
}

/// Opens the native dialog on a thread; the answer (empty when cancelled) arrives on the
/// receiver.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub fn spawn_dialog(kind: PickKind) -> Receiver<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("zalor-file-dialog".into())
        .spawn(move || {
            let mut dialog = rfd::FileDialog::new();
            if let Some(dir) = crate::files::last_dir::get() {
                dialog = dialog.set_directory(dir);
            }
            let picked = match kind {
                PickKind::EditPhotos => dialog
                    .set_title(t("attach.send_photos"))
                    .add_filter(
                        t("attach.pick_media"),
                        &[PHOTO_EXTENSIONS, VIDEO_EXTENSIONS].concat(),
                    )
                    .pick_files(),
                PickKind::Photos | PickKind::Media => dialog
                    .set_title(t("attach.send_photos"))
                    .add_filter(t("attach.pick_images"), PHOTO_EXTENSIONS)
                    .pick_files(),
                PickKind::Files => dialog.set_title(t("attach.pick_files")).pick_files(),
                PickKind::Folder => dialog
                    .set_title(t("attach.send_folder"))
                    .pick_folder()
                    .map(|p| vec![p]),
            };
            if let Some(first) = picked.as_ref().and_then(|p| p.first()) {
                crate::files::last_dir::remember(first);
            }
            let _ = tx.send(picked.unwrap_or_default());
        });
    if let Err(e) = spawned {
        log::warn!("cannot open the file dialog: {e}");
    }
    rx
}

/// The system's picker where an app set one (Android); otherwise (the web) the receiver is
/// disconnected, so the caller drops the pending dialog at once.
#[cfg(any(target_arch = "wasm32", target_os = "android"))]
pub fn spawn_dialog(kind: PickKind) -> Receiver<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    if let Some(platform) = crate::platform::get() {
        platform.pick(kind, tx);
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

/// A pasted image (egui's `Event::PasteImage`) as PNG. The error says why in the window's
/// language; the library's own words go to the log.
pub fn color_image_png(img: &egui::ColorImage) -> Result<(Vec<u8>, (u32, u32)), String> {
    let [w, h] = img.size;
    log::debug!("pasted image: {w}x{h}, {} pixels", img.pixels.len());
    let bad_size = || t("composer.paste_size").to_owned();
    let (w, h) = (
        u32::try_from(w).map_err(|_| bad_size())?,
        u32::try_from(h).map_err(|_| bad_size())?,
    );
    if w == 0 || h == 0 {
        return Err(t("composer.paste_empty").to_owned());
    }
    let raw: Vec<u8> = img
        .pixels
        .iter()
        .flat_map(egui::Color32::to_srgba_unmultiplied)
        .collect();
    let rgba = image::RgbaImage::from_raw(w, h, raw).ok_or_else(bad_size)?;
    let mut out = Vec::new();
    rgba.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| {
            log::warn!("cannot encode a picture as PNG: {e}");
            t("composer.paste_encode").to_owned()
        })?;
    Ok((out, (w, h)))
}

/// Extensions sent as a video message (`media_files.supported_exts` `["mp4","mov"]` in PC, plus
/// `m4v`, the same container); anything else is a file.
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v"];
/// A video bigger than this goes as a file (`maxFileSize`, 300 MB, the file cap).
pub const VIDEO_MAX_BYTES: u64 = 300 * 1024 * 1024;

/// Whether `path` has a video extension.
pub fn is_video_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A video on disk, when it can be sent as a video message: a video extension, at most
/// [`VIDEO_MAX_BYTES`], and an H.264 MP4 whose header the player reads. `None` means "send it as a
/// file".
#[cfg(not(target_arch = "wasm32"))]
pub fn video_from_path(path: &Path) -> Option<PickedVideo> {
    let size = std::fs::metadata(path).ok()?.len();
    if !is_video_name(path) || size == 0 || size > VIDEO_MAX_BYTES {
        return None;
    }
    let info = zalor_video::Clip::open(path).ok()?.info;
    Some(PickedVideo {
        source: MediaSource::Path(path.to_path_buf()),
        size,
        width: info.width,
        height: info.height,
        duration_ms: u32::try_from(info.duration_ms).unwrap_or(u32::MAX),
    })
}

/// There is no player on the web, so no video is sent as a video message there.
#[cfg(target_arch = "wasm32")]
pub fn video_from_path(_path: &Path) -> Option<PickedVideo> {
    None
}

/// `paths` split into videos that go out as video messages and the rest, in order.
pub fn split_videos(paths: Vec<PathBuf>) -> (Vec<PickedVideo>, Vec<PathBuf>) {
    let mut videos = Vec::new();
    let mut rest = Vec::new();
    for p in paths {
        match video_from_path(&p) {
            Some(v) => videos.push(v),
            None => rest.push(p),
        }
    }
    (videos, rest)
}

/// Dropped or picked paths split into photos and other files, in order.
pub fn split_paths(paths: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    paths.into_iter().partition(|p| is_photo(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_cannot_be_pasted_says_why_in_the_window_language() {
        use crate::i18n::{Lang, with_lang};
        let empty = egui::ColorImage::filled([0, 0], egui::Color32::BLACK);
        let why = |lang| with_lang(lang, || color_image_png(&empty).unwrap_err());
        assert_eq!(why(Lang::En), "the picture is empty");
        assert_eq!(why(Lang::Vi), "hình ảnh trống");
    }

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
    fn only_readable_h264_mp4s_are_videos() {
        use zalor_video::testing::{TempClip, sample_clip};
        assert!(is_video_name(Path::new("/a/clip.MOV")));
        assert!(!is_video_name(Path::new("/a/clip.mkv")));
        let good = TempClip::new(&sample_clip(10, 10, 5, false));
        // The temp clip is named `.mp4`.
        let v = video_from_path(good.path()).expect("a video");
        assert_eq!((v.width, v.height), (64, 48));
        assert!((900..=1100).contains(&v.duration_ms), "{}", v.duration_ms);
        assert_eq!(v.size, std::fs::metadata(good.path()).unwrap().len());
        // An .mp4 that is not one, and a missing file, stay files.
        let bad = TempClip::new(b"not an mp4");
        let (videos, rest) = split_videos(vec![
            good.path().to_path_buf(),
            bad.path().to_path_buf(),
            "/nope/x.mp4".into(),
            "/a/doc.pdf".into(),
        ]);
        assert_eq!(videos.len(), 1);
        assert_eq!(rest.len(), 3);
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

    /// A clipboard image as the fork delivers it: `ColorImage` pixels made from RGBA or BGRA
    /// rows (padded to a stride, odd width), straight alpha. The PNG has the same pixels.
    #[test]
    fn rgba_and_bgra_clipboards_keep_their_colours_and_size() {
        let (w, h, stride) = (5usize, 3usize, 5 * 4 + 6);
        let px = |x: usize, y: usize| [(x * 50) as u8, (y * 80) as u8, 200u8, 255u8];
        let mut rgba = vec![0xEE; stride * h];
        let mut bgra = rgba.clone();
        for y in 0..h {
            for x in 0..w {
                let [red, green, blue, alpha] = px(x, y);
                rgba[y * stride + x * 4..][..4].copy_from_slice(&[red, green, blue, alpha]);
                bgra[y * stride + x * 4..][..4].copy_from_slice(&[blue, green, red, alpha]);
            }
        }
        // Strip the row padding, swap BGRA to RGBA, as the clipboard code does.
        let unpad = |buf: &[u8], bgr: bool| -> Vec<u8> {
            let mut out = Vec::new();
            for row in buf.chunks(stride) {
                for p in row[..w * 4].chunks(4) {
                    out.extend(if bgr {
                        [p[2], p[1], p[0], p[3]]
                    } else {
                        [p[0], p[1], p[2], p[3]]
                    });
                }
            }
            out
        };
        for (buf, bgr) in [(&rgba, false), (&bgra, true)] {
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &unpad(buf, bgr));
            let (png, dims) = color_image_png(&img).unwrap();
            assert_eq!(dims, (5, 3));
            let back = image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!((back.width(), back.height()), (5, 3));
            for y in 0..h {
                for x in 0..w {
                    assert_eq!(back.get_pixel(x as u32, y as u32).0, px(x, y), "{x},{y}");
                }
            }
        }
    }

    #[test]
    fn translucent_pixels_survive_the_premultiplied_round_trip() {
        let img = egui::ColorImage::from_rgba_unmultiplied([1, 1], &[200, 100, 50, 128]);
        let (png, _) = color_image_png(&img).unwrap();
        let p = image::load_from_memory(&png)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert_eq!(p[3], 128);
        assert!(p[0].abs_diff(200) <= 2 && p[1].abs_diff(100) <= 2 && p[2].abs_diff(50) <= 2);
    }
}
