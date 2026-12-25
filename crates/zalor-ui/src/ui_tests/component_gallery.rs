//! Every shared component drawn once: checked at every window size like a screen, and, with
//! `ZALOR_GALLERY_DIR` set, saved as the pictures of `docs/ui-components.md`:
//!
//! ```sh
//! ZALOR_GALLERY_DIR=$PWD/docs/screenshots/components \
//!     cargo test -p zalor-ui component_gallery
//! ```

use egui::{Id, Pos2, Rect, Ui, vec2};

use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{ConfirmDialog, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::empty_state::EmptyState;
use crate::components::icon_button::IconButton;
use crate::components::list_row::ListRow;
use crate::components::switch::Switch;
use crate::components::text_area::TextArea;
use crate::components::text_field::{FieldStyle, TextField};
use crate::components::{badge::Badge, loading, menu, note, radio, section, tabs, toast::Toast};
use crate::icons;
use crate::snapshot_tests::{Canvas, Textures};

/// The picture's name, its height and what is drawn.
type Entry = (&'static str, f32, fn(&mut Ui));

const ENTRIES: [Entry; 17] = [
    ("button", 210.0, |ui| {
        let _ = Button::primary("Save").show(ui);
        let _ = Button::secondary("Cancel").show(ui);
        let _ = Button::danger("Delete").show(ui);
        let _ = Button::text("Learn more").show(ui);
    }),
    ("icon-button", 70.0, |ui| {
        ui.horizontal(|ui| {
            ui.add(IconButton::new(icons::MAGNIFYING_GLASS, "Search"));
            ui.add(IconButton::new(icons::GEAR_SIX, "Settings").round());
            ui.add(IconButton::new(icons::X, "Close"));
        });
    }),
    ("list-row", 160.0, |ui| {
        ListRow::new(Id::unique("a"), "Nguyễn Lan")
            .subtitle("Last seen yesterday")
            .show(ui);
        ListRow::new(Id::unique("b"), "Folder")
            .subtitle("3 messages")
            .icon(icons::FOLDER)
            .show(ui);
    }),
    ("confirm-dialog", 230.0, |ui| {
        let dialog = ConfirmDialog::new("c", "Delete conversation", "Delete").danger();
        dialog.show(ui.ctx(), |ui| {
            ui.label("Its messages go from this device.");
        });
    }),
    ("footer", 80.0, |ui| {
        Footer::new("Save").show(ui);
    }),
    ("section", 150.0, |ui| {
        section::card(ui, "Notifications", |ui| {
            Switch::new(Id::unique("s"), true).show_row(ui, "Sound", Some("Play a sound"));
        });
    }),
    ("text-field", 130.0, |ui| {
        let (mut name, mut query) = (String::new(), String::from("lan"));
        TextField::new("name", &mut name)
            .hint("Group name")
            .show(ui);
        TextField::search("search", &mut query)
            .style(FieldStyle::Filled)
            .show(ui);
    }),
    ("text-area", 150.0, |ui| {
        let mut note = String::new();
        TextArea::new("note", "Note", &mut note)
            .hint("Write a note")
            .rows(3)
            .counter()
            .char_limit(200)
            .show(ui);
    }),
    ("tabs", 70.0, |ui| {
        let mut current = 0;
        tabs::show(ui, "t", &[(0, "All"), (1, "Unread")], &mut current);
    }),
    ("empty-state", 180.0, |ui| {
        EmptyState::new("No conversations yet")
            .detail("Add a friend to start one.")
            .icon(icons::CHAT_CIRCLE)
            .show(ui);
    }),
    ("badge-loading", 110.0, |ui| {
        ui.add(Badge::new(7));
        loading::show(ui, Some("Loading"));
    }),
    ("switch-checkbox", 120.0, |ui| {
        Switch::new(Id::unique("w"), false).show_row(ui, "Read receipts", None);
        Checkbox::new(Id::unique("x"), true, "Also delete files").show_row(ui, None);
    }),
    ("radio", 120.0, |ui| {
        let mut choice = 1;
        radio::show(ui, "r", &[(0, "Everyone"), (1, "Friends")], &mut choice);
    }),
    ("dropdown", 70.0, |ui| {
        let mut choice = 0;
        Dropdown::new("d", "Language").show(ui, &[(0, "English"), (1, "Tiếng Việt")], &mut choice);
    }),
    ("menu", 150.0, |ui| {
        egui::containers::menu::menu_style(ui.style_mut());
        crate::components::menu_body(ui, |ui| {
            let _ = menu::entry(ui, icons::PUSH_PIN, "Pin conversation");
            let _ = menu::entry(ui, icons::BELL_SLASH, "Mute notifications");
            ui.separator();
            let _ = menu::danger(ui, icons::X, "Delete conversation");
        });
    }),
    ("note", 90.0, |ui| {
        note::muted(ui, "Only you can see this.");
        note::error(ui, "Could not save. Try again.");
    }),
    ("toast", 100.0, |ui| {
        let mut toast = Toast::default();
        toast.say("Saved", ui.input(|i| i.time));
        toast.show(ui.ctx(), "g");
    }),
];

/// `draw` with a small margin on the window's own colour.
fn page(ui: &mut Ui, draw: fn(&mut Ui)) {
    let fill = crate::theme::palette(ui).surface;
    ui.painter().rect_filled(ui.max_rect(), 0.0, fill);
    egui::Frame::new()
        .inner_margin(egui::Margin::same(crate::tokens::pad::L))
        .show(ui, draw);
}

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
        let size = vec2(360.0, height);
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
        let mut canvas = Canvas::new([360, height as usize], fill);
        canvas.draw(&primitives, &textures);
        canvas.save(&dir.join(format!("{name}.png")));
    }
}
