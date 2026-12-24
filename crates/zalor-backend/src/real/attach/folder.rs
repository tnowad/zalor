//! A folder sent as one file, as Zalo PC sends it: zipped into `<name>.zip`, then an ordinary file
//! message with `fType` 2, the number of files and `fdata` (`ZipManager`, `folderConfig`).
//! Symbolic links are left out.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use serde_json::json;
use zalo_client::api::upload::FolderInfo;

/// `folderConfig.maxFolderSize`, in megabytes.
const MAX_MB: u64 = 800;
/// The most entries a zip without zip64 lists.
const MAX_FILES: usize = 0xffff;
/// What `supportPhoto` counts as a photo.
const PHOTOS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "jxl"];

/// The zipped folder and what its message says about it.
pub(super) struct Folder {
    pub name: String,
    pub data: Vec<u8>,
    pub info: FolderInfo,
}

zalo_redact::redacted_debug!(
    struct Folder {}
);

/// Zips the folder at `root`, with `clean` without the location and device details of the
/// pictures and videos in it that can be cleaned
/// ([`zalor_video::scrub::CLEANABLE_EXTENSIONS`]); one of those that cannot be fails the whole
/// folder. Blocking.
pub(super) fn zip(root: &Path, clean: bool) -> Result<Folder, String> {
    let title = root
        .file_name()
        .map_or_else(|| "folder".to_owned(), |n| n.to_string_lossy().into_owned());
    let mut files = Vec::new();
    let mut size = 0;
    walk(root, "", &mut files, &mut size)?;
    if clean {
        // The resource forks macOS leaves beside files say where those came from.
        files.retain(|(_, path)| !is_apple_double(path));
    }
    if files.is_empty() {
        return Err(zalor_ui::i18n::t("err.folder_empty").to_owned());
    }
    let photos = files.iter().filter(|(_, path)| is_photo(path)).count();
    // `isPhotoAlBum`: more than 50 photos, or more than 80% of the files.
    let album = photos > 50 || photos * 5 > files.len() * 4;
    let fdata = json!({
        "type": if album { 2 } else { 1 },
        "cntImg": photos,
        "total": files.len(),
        "ver": 2,
        "suffix": "[ZaloPC_Folder]",
    });
    Ok(Folder {
        name: format!("{title}.zip"),
        data: archive(&files, clean)?,
        info: FolderInfo {
            file_count: files.len(),
            fdata: fdata.to_string(),
        },
    })
}

fn is_apple_double(path: &Path) -> bool {
    let mut head = [0; 4];
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("._"))
        && fs::File::open(path).is_ok_and(|mut f| f.read_exact(&mut head).is_ok())
        && head == [0, 5, 0x16, 7]
}

fn cleanable(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        zalor_video::scrub::CLEANABLE_EXTENSIONS
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PHOTOS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The regular files under `dir` as (name in the zip, path), in name order.
fn walk(
    dir: &Path,
    prefix: &str,
    files: &mut Vec<(String, PathBuf)>,
    size: &mut u64,
) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("cannot read {}: {e}", dir.display());
    let mut entries = fs::read_dir(dir)
        .map_err(failed)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(failed)?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let kind = entry.file_type().map_err(failed)?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if kind.is_dir() {
            walk(&entry.path(), &format!("{name}/"), files, size)?;
        } else if kind.is_file() {
            *size += entry.metadata().map_err(failed)?.len();
            if *size > MAX_MB * 1024 * 1024 {
                return Err(zalor_ui::i18n::tf(
                    "err.folder_big",
                    &[("mb", &MAX_MB.to_string())],
                ));
            }
            if files.len() == MAX_FILES {
                return Err(zalor_ui::i18n::t("err.folder_files").to_owned());
            }
            files.push((name, entry.path()));
        }
    }
    Ok(())
}

/// A deflated zip (PKWARE APPNOTE; UTF-8 names, no zip64: the size cap keeps it far below 4 GB).
fn archive(files: &[(String, PathBuf)], clean: bool) -> Result<Vec<u8>, String> {
    /// Version 2.0, names in UTF-8, deflate, 1980-01-01 00:00.
    const COMMON: [u16; 5] = [20, 0x0800, 8, 0, 0x0021];
    let small = |n: usize| u32::try_from(n).map_err(|_| "the folder is too large".to_owned());
    let short = |n: usize| u16::try_from(n).map_err(|_| "a file name is too long".to_owned());
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, path) in files {
        let mut data =
            fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if clean && !data.is_empty() && cleanable(path) {
            zalor_video::scrub::scrub(&mut data).map_err(|e| {
                log::info!("a folder is not sent: {e}");
                format!("{name}: {}", zalor_ui::i18n::t("err.video_unclean"))
            })?;
        }
        let mut crc = Crc::new();
        crc.update(&data);
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        deflate.write_all(&data).map_err(|e| e.to_string())?;
        let packed = deflate.finish().map_err(|e| e.to_string())?;
        let offset = small(out.len())?;
        // The fields a local header and its central directory entry share.
        let mut fields = Vec::new();
        for v in COMMON {
            fields.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc.sum(), small(packed.len())?, small(data.len())?] {
            fields.extend_from_slice(&v.to_le_bytes());
        }
        fields.extend_from_slice(&short(name.len())?.to_le_bytes());
        fields.extend_from_slice(&[0, 0]); // extra length
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&fields);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&packed);
        directory.extend_from_slice(b"PK\x01\x02");
        directory.extend_from_slice(&20u16.to_le_bytes()); // made by
        directory.extend_from_slice(&fields);
        directory.extend_from_slice(&[0; 10]); // comment, disk, attributes
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let count = short(files.len())?.to_le_bytes();
    let start = small(out.len())?;
    let length = small(directory.len())?;
    out.append(&mut directory);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&count);
    out.extend_from_slice(&count);
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use flate2::read::DeflateDecoder;

    use super::*;

    fn u32_at(b: &[u8], at: usize) -> usize {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
    }

    /// Reads the archive back through its central directory.
    fn entries(zip: &[u8]) -> Vec<(String, Vec<u8>)> {
        let end = zip.len() - 22;
        assert_eq!(&zip[end..end + 4], b"PK\x05\x06");
        let mut at = u32_at(zip, end + 16);
        (0..zip[end + 10])
            .map(|_| {
                let name_len = usize::from(zip[at + 28]);
                let name = String::from_utf8(zip[at + 46..at + 46 + name_len].to_vec()).unwrap();
                let local = u32_at(zip, at + 42);
                let start = local + 30 + name_len;
                let mut data = Vec::new();
                DeflateDecoder::new(&zip[start..start + u32_at(zip, at + 20)])
                    .read_to_end(&mut data)
                    .unwrap();
                at += 46 + name_len;
                (name, data)
            })
            .collect()
    }

    #[test]
    fn a_folder_becomes_a_zip_of_its_files_and_an_empty_one_is_refused() {
        let root = std::env::temp_dir().join(format!("zalor-folder-{}", std::process::id()));
        let dir = root.join("Ảnh");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(dir.join("sub")).unwrap();
        assert_eq!(zip(&dir, false).unwrap_err(), "the folder is empty");
        fs::write(dir.join("a.jpg"), b"picture").unwrap();
        fs::write(dir.join("sub").join("b.txt"), "text ".repeat(100)).unwrap();
        let folder = zip(&dir, false).unwrap();
        assert_eq!(folder.name, "Ảnh.zip");
        assert_eq!(folder.info.file_count, 2);
        let fdata: serde_json::Value = serde_json::from_str(&folder.info.fdata).unwrap();
        assert_eq!(fdata["type"], 1);
        assert_eq!(fdata["cntImg"], 1);
        assert_eq!(
            entries(&folder.data),
            [
                ("a.jpg".to_owned(), b"picture".to_vec()),
                ("sub/b.txt".to_owned(), "text ".repeat(100).into_bytes()),
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cleaning_a_folder_takes_the_details_out_of_its_pictures_and_leaves_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("trip");
        fs::create_dir_all(&root).unwrap();
        // A JPEG whose comment says where it was taken.
        let jpeg = b"\xff\xd8\xff\xfe\0\x08SECRET\xff\xd9";
        fs::write(root.join("a.JPG"), jpeg).unwrap();
        fs::write(root.join("notes.txt"), "SECRET plan").unwrap();
        fs::write(root.join("._a.JPG"), [0, 5, 0x16, 7, 1]).unwrap();
        let cleaned = entries(&zip(&root, true).unwrap().data);
        assert_eq!(
            cleaned,
            [
                ("a.JPG".to_owned(), b"\xff\xd8\xff\xd9".to_vec()),
                ("notes.txt".to_owned(), b"SECRET plan".to_vec()),
            ]
        );
        let as_it_is = entries(&zip(&root, false).unwrap().data);
        assert_eq!(as_it_is.len(), 3);
        assert_eq!(as_it_is[1].1, jpeg);
        fs::write(root.join("broken.mp4"), "not a video").unwrap();
        assert!(zip(&root, true).unwrap_err().starts_with("broken.mp4"));
    }
}
