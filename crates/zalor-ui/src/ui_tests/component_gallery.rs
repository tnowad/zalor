//! Every shared component drawn once: checked at every window size like a screen, and, with
//! `ZALOR_GALLERY_DIR` set, saved as pictures there (under `target/`, which git ignores):
//!
//! ```sh
//! ZALOR_GALLERY_DIR=$PWD/target/gallery \
//!     cargo test -p zalor-ui component_gallery
//! ```

use egui::{Pos2, Rect, vec2};

use crate::components::gallery::{ENTRIES, page};
use crate::snapshot_tests::{Canvas, Textures};

#[test]
fn component_gallery_fits_a_finger() {
    for (name, _, draw) in ENTRIES {
        // These have nothing to press.
        if !["empty-state", "badge-loading", "note", "toast", "text-area"].contains(&name) {
            crate::responsive_tests::fits_a_finger(name, |ui| page(ui, draw));
        }
    }
}

#[test]
fn component_gallery_pictures() {
    let Some(dir) = std::env::var_os("ZALOR_GALLERY_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    std::fs::create_dir_all(dir).expect("the pictures' folder");
    for (name, height, draw) in ENTRIES {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        ctx.set_theme(egui::Theme::Light);
        let size = vec2(360.0, f32::from(height));
        let mut textures = Textures::default();
        let mut last = None;
        for frame in 0..6 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(f64::from(frame) / 10.0),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| page(ui, draw));
            textures.apply(
                output
                    .textures_delta
                    .set
                    .iter()
                    .map(|(id, deltas)| (id, deltas.as_slice())),
            );
            output.textures_delta.clear();
            last = Some((output.shapes, output.pixels_per_point));
        }
        let (shapes, pixels) = last.expect("a frame");
        let primitives = ctx.tessellate(shapes, pixels);
        let fill = crate::theme::palette_of(false).surface;
        let mut canvas = Canvas::new([360, usize::from(height)], fill);
        canvas.draw(&primitives, &textures);
        canvas.save(&dir.join(format!("{name}.png")));
    }
}
