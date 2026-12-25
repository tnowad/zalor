//! The app's main ways on small phones with large system text, as Android hands them to the UI:
//! the zoom stops where 320 points of width are left, the text grows on. With
//! `ZALOR_SNAPSHOT_DIR` set the pictures are saved.

use zalor_model::{CallUpdate, ClientEvent, ConvId, Timestamp, UserId};

use super::{Shell, add_members, contacts, empty, group, login, manage_group, settings};

/// A phone's window in points and the factor its text grows by.
pub(super) const PHONES: [(&str, [usize; 2], f32); 3] = [
    ("320-150", [320, 568], 1.5),
    ("320-200", [320, 568], 2.0),
    ("360-200", [320, 711], 2.0 / 1.125),
];

type Scene = (&'static str, fn() -> Shell);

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
    let scenes: [Scene; 7] = [
        ("signin", login),
        ("chats", empty),
        ("chat", group),
        ("settings", settings),
        ("contacts", contacts),
        ("add-members", add_members),
        ("manage-group", manage_group),
    ];
    for (phone, size, scale) in PHONES {
        for (scene, build) in scenes {
            let mut shell = build();
            as_phone(&mut shell, size, scale);
            save(&shell, &format!("{scene}-{phone}.png"));
        }
        message_menu(phone, size, scale);
        keyboard_open(phone, size, scale);
        incoming_call(phone, size, scale);
        lock_screen(phone, size, scale);
        crate::theme::set_text_scale(&egui::Context::default(), 1.0);
    }
}

fn message_menu(phone: &str, size: [usize; 2], scale: f32) {
    let mut shell = group();
    as_phone(&mut shell, size, scale);
    let middle = egui::pos2(150.0, size[1] as f32 / 2.0);
    shell.right_click_at(middle);
    save(&shell, &format!("message-menu-{phone}.png"));
}

/// The chat in what a keyboard leaves of the window, with a long message being written.
fn keyboard_open(phone: &str, size: [usize; 2], scale: f32) {
    let mut shell = group();
    as_phone(&mut shell, [size[0], size[1] * 11 / 20], scale);
    let field = egui::pos2(100.0, shell.size[1] as f32 - 24.0);
    shell.click_at(field);
    let words = "A long message that goes on over several lines. ".repeat(6);
    shell.frame(vec![egui::Event::Text(words)]);
    shell.frames(10);
    save(&shell, &format!("chat-keyboard-{phone}.png"));
}

fn incoming_call(phone: &str, size: [usize; 2], scale: f32) {
    let mut shell = empty();
    shell
        .model
        .lock()
        .apply(ClientEvent::CallUpdate(CallUpdate::GroupIncoming {
            call_id: 7,
            conv: ConvId::new("g:1"),
            title: "Weekend hiking club".into(),
            inviter: "Lan Pham".into(),
            video: true,
            members: Vec::new(),
        }));
    as_phone(&mut shell, size, scale);
    save(&shell, &format!("call-incoming-{phone}.png"));
}

/// The lock screen under the bar of a video call, as the app stacks them.
fn lock_screen(phone: &str, size: [usize; 2], scale: f32) {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let entry = LockEntry::with_iterations("1234", [3; 16], 20);
    let mut store = LockStore::default();
    store.set("me", entry.clone());
    let mut lock = crate::app_lock_ui::AppLock::new(&LockStore::default());
    assert!(lock.lock_now("me", &store));
    let call = zalor_model::Call {
        call_id: Some(1),
        conv: ConvId::new("u:1"),
        peer: UserId::new("1"),
        peer_name: "Lan".into(),
        outgoing: true,
        video: true,
        phase: zalor_model::CallPhase::Connected,
        connected_at: Some(Timestamp(0)),
        muted: true,
        peer_muted: false,
        camera_on: true,
        peer_camera_on: false,
        held: false,
        peer_held: false,
        link: zalor_model::CallLink::default(),
        sharing: false,
        group: None,
    };
    let state = crate::responsive_tests::signed_in_state();
    let mut shell = empty();
    shell.instead = Some(Box::new(move |ui| {
        crate::call_bar::locked(ui, &call, Timestamp(65_000), false);
        lock.screen(ui, &state, Some(&entry));
    }));
    as_phone(&mut shell, size, scale);
    save(&shell, &format!("lock-{phone}.png"));
}
