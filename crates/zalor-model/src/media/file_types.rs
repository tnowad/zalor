//! The kinds of file that open without asking: a short list of pictures, sound, video, plain
//! text, PDF and office documents that cannot carry macros. Everything else asks first, a file
//! without an extension included (the system would guess what it is from its contents).
//! Zalo PC's own list (`docs/re/storage-management.md`) is far longer.

/// Sorted, lower case, so [`is_safe`] binary-searches it.
pub const SAFE_EXTENSIONS: &[&str] = &[
    "3gp",
    "aac",
    "amr",
    "avi",
    "avif",
    "bmp",
    "csv",
    "docx",
    "flac",
    "gif",
    "heic",
    "heif",
    "jpeg",
    "jpg",
    "m4a",
    "m4v",
    "mkv",
    "mov",
    "mp3",
    "mp4",
    "odp",
    "ods",
    "odt",
    "oga",
    "ogg",
    "opus",
    "pdf",
    "png",
    "pptx",
    "tif",
    "tiff",
    "txt",
    "wav",
    "webm",
    "webp",
    "xlsx",
];

/// Whether `ext` (lower case, no dot) is in the default list.
pub fn is_safe(ext: &str) -> bool {
    SAFE_EXTENSIONS.binary_search(&ext).is_ok()
}

/// Whether an exported copy of a file keeps its name. The export folder holds archives and
/// older office documents too, which are not programs; what else is not [`is_safe`] gets a
/// `.bin` added so that a double click does not run it.
pub fn keeps_name_in_export(ext: &str) -> bool {
    is_safe(ext) || ["7z", "doc", "ppt", "rar", "xls", "zip"].contains(&ext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_short_list_opens_without_asking() {
        assert!(SAFE_EXTENSIONS.windows(2).all(|w| w[0] < w[1]), "sorted");
        for ext in [
            "", "accdb", "adp", "doc", "exe", "html", "img", "iso", "lua", "mdb", "ovpn", "pkg",
            "py", "rdp", "rtf", "svg", "tcl", "xla", "xll", "xls", "xml", "zip",
        ] {
            assert!(!is_safe(ext), "{ext}");
        }
        for ext in ["docx", "jpg", "m4a", "mp4", "pdf", "png", "txt", "xlsx"] {
            assert!(is_safe(ext), "{ext}");
        }
    }
}
