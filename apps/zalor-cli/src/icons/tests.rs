//! A synthetic install: a font of two tables, an SVG font naming its glyphs, one flat picture.

use super::*;

/// A "TrueType font" with only `head` and `cmap`, mapping U+EA00.. to glyphs 1...
fn synthetic_ttf(count: u16) -> Vec<u8> {
    let map: Vec<(u16, u16)> = (0..count).map(|i| (0xEA00 + i, i + 1)).collect();
    let cmap = cmap_table(&map).unwrap();
    let head = [0u8; 54];
    let mut font = 0x0001_0000u32.to_be_bytes().to_vec();
    for v in [2u16, 32, 1, 0] {
        font.extend(v.to_be_bytes());
    }
    let mut offset = 12 + 32;
    let mut body = Vec::new();
    for (tag, bytes) in [(b"cmap", cmap.as_slice()), (b"head", head.as_slice())] {
        font.extend(tag);
        for v in [0, offset, u32::try_from(bytes.len()).unwrap()] {
            font.extend(v.to_be_bytes());
        }
        let mut bytes = bytes.to_vec();
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        offset += u32::try_from(bytes.len()).unwrap();
        body.extend(bytes);
    }
    font.extend(body);
    font
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zalor-cli-icons-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn extracts_what_the_install_has() {
    let dir = scratch("ok");
    let dist = dir.join("bundle/pc-dist");
    std::fs::create_dir_all(dist.join("assets")).unwrap();
    std::fs::create_dir_all(dist.join("fonts")).unwrap();
    std::fs::write(dist.join("fonts/zalo-font.0a1b.ttf"), synthetic_ttf(2)).unwrap();
    std::fs::write(
        dist.join("assets/zalo-font.2c3d.svg"),
        "<font><glyph glyph-name=\"Search_24_Line\"\n unicode=\"&#xEA00;\" d=\"M0 0\" />\
         <glyph glyph-name=\"Close_24_Line\" unicode=\"&#xEA01;\" /></font>",
    )
    .unwrap();
    std::fs::write(
        dist.join("assets/File_Pdf_48_Colored.4e5f.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"48\" height=\"48\">\
         <rect width=\"48\" height=\"48\" fill=\"#f00\"/></svg>",
    )
    .unwrap();

    let out = dir.join("out");
    let report = extract(&dir.join("bundle"), &out).unwrap();
    assert_eq!((report.glyphs, report.files), (2, 1));
    assert!(report.missing.iter().any(|m| m == "GEAR_SIX"));

    let font = std::fs::read(out.join(set::FONT)).unwrap();
    let cmap = Cmap::parse(&font).unwrap();
    assert_eq!(cmap.glyph('\u{E30C}'), Some(1));
    assert_eq!(cmap.glyph('\u{E4F6}'), Some(2));
    assert_eq!(cmap.glyph('\u{EA00}'), None);
    assert_eq!(checksum(&font), 0xB1B0_AFBA);
    let png = image::open(out.join(set::FILES).join("pdf.png")).unwrap();
    assert_eq!(png.width(), set::FILE_PIXELS);
    assert!(out.join(set::MANIFEST).is_file());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejects_what_is_not_an_install() {
    let dir = scratch("bad");
    assert!(extract(&dir, &dir.join("out")).is_err());
    assert!(Cmap::parse(b"junk").is_err());
    let mut short = synthetic_ttf(1);
    short.truncate(30);
    assert!(Cmap::parse(&short).is_err());
    assert!(!dir.join("out").exists());
    std::fs::remove_dir_all(dir).unwrap();
}
