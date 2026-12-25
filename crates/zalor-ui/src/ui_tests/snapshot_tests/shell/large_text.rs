//! The app's main ways on small phones with large system text, as Android hands them to the UI:
//! the zoom stops where 320 points of width are left, the text grows on. With
//! `ZALOR_SNAPSHOT_DIR` set the pictures are saved.

use super::{Shell, add_members, contacts, empty, group, login, manage_group, members, settings};

/// A phone's window in points and the factor its text grows by.
pub(super) const PHONES: [(&str, [usize; 2], f32); 3] = [
    ("320-150", [320, 568], 1.5),
    ("320-200", [320, 568], 2.0),
    ("360-200", [320, 711], 2.0 / 1.125),
];

fn as_phone(shell: &mut Shell, size: [usize; 2], scale: f32) {
    shell.size = size;
    crate::input_mode::set(&shell.ctx, crate::input_mode::InputMode::Touch);
    crate::layout::set_system_text_rest(&shell.ctx, scale);
    shell.frames(8);
}

fn save(shell: &Shell, name: &str) {
    if let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") {
        shell.canvas().save(&std::path::Path::new(&dir).join(name));
    }
}

#[test]
fn the_main_ways_draw_on_small_phones_with_large_text() {
    if std::env::var_os("ZALOR_SNAPSHOT_DIR").is_none() {
        return;
    }
    let scenes: [(&str, fn() -> Shell); 7] = [
        ("signin", login),
        ("chats", empty),
        ("chat", group),
        ("settings", settings),
        ("contacts", contacts),
        ("add-members", add_members),
        ("manage-group", manage_group),
    ];
    let _ = members;
    for (phone, size, scale) in PHONES {
        for (scene, build) in scenes {
            let mut shell = build();
            as_phone(&mut shell, size, scale);
            save(&shell, &format!("{scene}-{phone}.png"));
        }
        crate::theme::set_text_scale(&egui::Context::default(), 1.0);
    }
}
