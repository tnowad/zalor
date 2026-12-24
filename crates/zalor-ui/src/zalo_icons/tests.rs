use super::*;
use zalor_model::zalo_icons::{CHAT_FILLED, FILE_ICONS, FONT};

/// A set made of synthetic stand-ins: a bundled font as the icon font, flat squares as pictures.
fn synthetic(dir: &Path) {
    std::fs::create_dir_all(dir.join(names::FILES)).unwrap();
    std::fs::write(dir.join(FONT), crate::fonts::INTER_REGULAR).unwrap();
    let square = RgbaImage::from_pixel(8, 8, image::Rgba([200, 0, 0, 255]));
    for (kind, _) in FILE_ICONS {
        square
            .save(dir.join(names::FILES).join(format!("{kind}.png")))
            .unwrap();
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("zalor-icons-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn nothing_extracted_or_damaged_changes_nothing() {
    let dir = scratch("none");
    assert!(IconSet::load(&dir).is_none());
    std::fs::write(dir.join(FONT), b"not a font").unwrap();
    assert!(IconSet::load(&dir).is_none());
    let ctx = Context::default();
    let mut fonts = crate::fonts::definitions();
    add_font(&ctx, &mut fonts);
    assert_eq!(fonts, crate::fonts::definitions());
    assert!(!has(&ctx, CHAT_FILLED));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_extracted_set_goes_ahead_of_phosphor_and_draws_files() {
    let dir = scratch("set");
    synthetic(&dir);
    let set = IconSet::load(&dir).expect("loads");
    assert_eq!(set.files.len(), FILE_ICONS.len());
    let ctx = Context::default();
    attach(&ctx, set);
    assert!(has(&ctx, 'a'));
    assert!(!has(&ctx, CHAT_FILLED));

    let mut fonts = crate::fonts::definitions();
    add_font(&ctx, &mut fonts);
    for family in fonts.families.values() {
        if let Some(at) = family.iter().position(|f| f == crate::fonts::PHOSPHOR_NAME) {
            assert_eq!(family[at - 1], FONT_NAME);
        }
    }
    crate::fonts::install(&ctx);
    let mut drawn = false;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(38.0, 48.0));
        drawn = paint_file(ui.painter(), rect, "pdf", false);
    });
    output.textures_delta.clear();
    assert!(drawn);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The extractor's table and the app's own constants name the same code points.
#[test]
fn mapped_code_points_are_the_ones_zalor_draws() {
    for (name, code, _) in names::GLYPHS {
        if let Some((_, icon)) = crate::icons::ALL.iter().find(|(n, _)| n == name) {
            assert_eq!(*icon, code.to_string(), "{name}");
        }
    }
}

/// Apart from the Zalo-only extras, every mapped code point is a Phosphor icon.
#[test]
fn mapped_code_points_exist_in_phosphor() {
    let font = skrifa::FontRef::new(crate::fonts::phosphor()).unwrap();
    for (name, code, _) in names::GLYPHS {
        let extra = *code >= names::CHAT_FILLED;
        let extra = extra && *code <= names::PANEL_TOGGLE;
        assert_eq!(font.charmap().map(*code).is_none(), extra, "{name}");
    }
}
