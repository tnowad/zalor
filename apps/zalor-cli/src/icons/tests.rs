//! A synthetic install: a font of two tables, an SVG font naming its glyphs, one flat picture.

use super::*;
use zalor_model::reaction_burst::BurstArt;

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

/// A bundle holding the burst as PC's does, with one layer and the easing handle `out`.
fn synthetic_bundle(out: &str) -> String {
    let ease = format!("i:{{x:.833,y:.833}},o:{{x:[{out}],y:[{out}]}},n:\"a\"");
    format!(
        "a={{b:function(){{return \"}}\"}}}},c={{v:\"5.4.1\",fr:24,ip:0,op:18,w:100,h:100,\
         nm:\"heart-emoji-3\",assets:[{{id:\"image_0\",w:64,h:53,p:\"\"}}],layers:[{{ty:2,ks:{{\
         o:{{a:0,k:100}},a:{{a:0,k:[32,26.5,0]}},\
         p:{{a:1,k:[{{{ease},t:0,s:[50,50,0],e:[30,50,0],to:[-3.5,0,0],ti:[3.5,0,0]}},{{t:6}}]}},\
         s:{{a:1,k:[{{{ease},t:0,s:[0,0,100],e:[10,10,100]}},{{t:6}}]}}}}}}]}};d={{}}"
    )
}

#[test]
fn a_burst_eased_otherwise_is_left_alone() {
    assert!(burst::from_bundle(&synthetic_bundle("0.167")).is_some());
    assert_eq!(burst::from_bundle(&synthetic_bundle(".5")), None);
    assert_eq!(burst::from_bundle("nothing here"), None);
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

    std::fs::write(
        dist.join("compact-app-pc.6a7b.js"),
        synthetic_bundle("0.167"),
    )
    .unwrap();

    let out = dir.join("out");
    let report = extract(&dir.join("bundle"), &out).unwrap();
    assert_eq!((report.glyphs, report.files), (2, 1));
    assert!(report.burst);
    let burst = BurstArt::parse(&std::fs::read(out.join(set::BURST)).unwrap()).unwrap();
    assert_eq!(
        (burst.fps, burst.frames, burst.picture),
        (24.0, 18.0, [64.0, 53.0])
    );
    // Frame 3: half way along the path, half grown, not fading yet.
    let sprites = burst.sprites(3.0 / 24.0);
    assert_eq!(sprites.len(), 1);
    assert!((sprites[0].side - 3.2).abs() < 0.01, "{sprites:?}");
    assert!((sprites[0].center[0] - 40.0).abs() < 0.5, "{sprites:?}");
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
