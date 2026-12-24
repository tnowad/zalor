//! Every decoder of a picture goes through [`crate::picture`], which reads the declared size
//! before anything is allocated: an allocation that fails aborts the app.

use std::path::Path;

/// What opens a picture without asking about its size.
const DECODERS: [&str; 8] = [
    "load_from_memory",
    "ImageReader",
    "image::open",
    "GifDecoder::new",
    "PngDecoder",
    "JpegDecoder",
    "WebPDecoder",
    "BmpDecoder",
];

/// The files that may, and why.
const ALLOWED: [&str; 4] = [
    // The limits themselves.
    "crates/zalor-ui/src/picture.rs",
    // Its own decoder, given `picture::limits` and a size check before the first frame.
    "crates/zalor-ui/src/stickers/gif_anim.rs",
    // Icons built into the app.
    "crates/zalor-ui/src/style/zalo_icons/mod.rs",
    // Frames of this computer's own camera.
    "crates/zalo-call-media/src/video/camera.rs",
];

/// The lines of `source` before its test module that open a picture by themselves.
fn decoder_uses(source: &str) -> Vec<(usize, String)> {
    let mut testing = false;
    let mut uses = Vec::new();
    for (number, line) in source.lines().enumerate() {
        let line = line.trim();
        if testing && line.starts_with("mod ") && line.ends_with('{') {
            break;
        }
        testing = line == "#[cfg(test)]";
        if !line.starts_with("//") && DECODERS.iter().any(|d| line.contains(d)) {
            uses.push((number + 1, line.to_owned()));
        }
    }
    uses
}

fn read(root: &Path, dir: &Path, found: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("a source file").path();
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        // Tests and their helpers make pictures of their own.
        if name.ends_with("tests") || name == "testing" || name == "target" {
            continue;
        }
        if path.is_dir() {
            read(root, &path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let file = path.strip_prefix(root).expect("inside the repository");
            let source = std::fs::read_to_string(&path).expect("a readable source file");
            found.push((file.to_string_lossy().replace('\\', "/"), source));
        }
    }
}

#[test]
fn pictures_are_decoded_only_through_the_limits() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    for group in ["crates", "apps"] {
        for member in std::fs::read_dir(root.join(group)).expect("the workspace") {
            let src = member.expect("a crate").path().join("src");
            read(&root, &src, &mut sources);
        }
    }
    assert!(ALLOWED.iter().all(|a| sources.iter().any(|s| s.0 == *a)));
    let found: Vec<String> = sources
        .iter()
        .filter(|(file, _)| !ALLOWED.contains(&file.as_str()))
        .flat_map(|(file, source)| {
            decoder_uses(source)
                .into_iter()
                .map(move |(line, text)| format!("{file}:{line}: {text}"))
        })
        .collect();
    assert!(
        found.is_empty(),
        "decode pictures with zalor_ui::picture (or list the file in ALLOWED, with the reason):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_sees_a_decoder_and_leaves_tests() {
    let source = "// image::open\nlet a = image::load_from_memory(b);\n\
                  #[cfg(test)]\nmod tests {\n    image::open(p)\n}\n";
    for source in [source.to_owned(), source.replace('\n', "\r\n")] {
        let lines: Vec<usize> = decoder_uses(&source).iter().map(|u| u.0).collect();
        assert_eq!(lines, [2]);
    }
}
