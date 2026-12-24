//! The new parts of the composer under a finger at every window size, and pictures of them
//! (`ZALOR_SNAPSHOT_DIR=<dir> cargo test -p zalor-ui look_at_ -- --test-threads=1`).

use super::*;
use crate::conversation::composer::{Composer, Draft};
use crate::responsive_tests::fits_a_finger;
use crate::snapshot_tests::look_at;

/// Offline with one of each: waiting, sending, unconfirmed, held, asking and refused.
fn busy() -> State {
    let mut entries = vec![
        entry(1, OutboxState::Sending),
        entry(2, OutboxState::Waiting),
        entry(3, OutboxState::Unconfirmed),
        entry(4, OutboxState::Held),
        entry(6, OutboxState::AskTime(86_400_000)),
        entry(
            5,
            OutboxState::Failed("outbox.reason_quote_recalled".into()),
        ),
    ];
    for e in &mut entries {
        e.rows[0].body = MessageBody::Text(
            "Chiều nay mình qua lấy tài liệu nhé, khoảng năm giờ được không bạn?".into(),
        );
    }
    state(ConnectionState::Offline, entries)
}

/// The composer at the bottom of the window.
fn at_bottom(ui: &mut Ui, composer: &mut Composer, state: &State) {
    let height = ui.available_height();
    ui.add_space((height - 220.0).max(0.0));
    composer.show(ui, state, &conv());
}

fn open_sheet() -> Composer {
    let mut composer = Composer::default();
    composer.outbox.open = true;
    composer
}

fn asking() -> State {
    let mut s = busy();
    assert_eq!(s.retry_send(&conv(), LocalId(3)), None);
    assert!(s.outbox_question().is_some());
    s
}

fn selected() -> Composer {
    let mut composer = Composer::default();
    let draft = Draft::from_rich(&RichText::plain("Xin chào bạn, hẹn gặp lại"), None);
    composer.drafts.insert(conv(), draft);
    composer.held = Some((conv(), 0..8));
    composer
}

#[test]
fn the_state_line_and_the_sheet_fit_a_finger() {
    let state = busy();
    let mut composer = Composer::default();
    fits_a_finger("outbox line", |ui| {
        composer.show(ui, &state, &conv());
    });
    let mut composer = open_sheet();
    fits_a_finger("outbox sheet", |ui| {
        composer.show(ui, &state, &conv());
    });
}

#[test]
fn the_send_again_question_fits_a_finger() {
    let state = asking();
    let mut composer = Composer::default();
    fits_a_finger("send again", |ui| {
        composer.show(ui, &state, &conv());
    });
}

/// The line's words wrap and the format bar scrolls: neither pushes the composer out of the
/// window.
#[test]
fn the_state_line_and_the_format_bar_stay_inside_a_narrow_window() {
    let busy = busy();
    let calm = state(ConnectionState::Online, Vec::new());
    for (width, format) in [(320.0, false), (360.0, false), (320.0, true), (360.0, true)] {
        let state = if format { &calm } else { &busy };
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 568.0));
        let mut composer = if format {
            selected()
        } else {
            Composer::default()
        };
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(window),
                ..Default::default()
            };
            let mut used = 0.0;
            let mut out = ctx.run_ui(input, |ui| {
                composer.show(ui, state, &conv());
                used = ui.min_rect().right();
            });
            out.textures_delta.clear();
            assert!(used <= width + 0.5, "{width}: {used}");
        }
    }
}

#[test]
fn look_at_the_queue() {
    let busy = busy();
    let none = |_: usize, _: (f32, f32)| Vec::new();
    let mut composer = Composer::default();
    look_at("line", &none, &mut |ui| {
        at_bottom(ui, &mut composer, &busy);
    });
    let mut composer = open_sheet();
    look_at("sheet", &none, &mut |ui| {
        at_bottom(ui, &mut composer, &busy);
    });
    let asking = asking();
    let mut composer = Composer::default();
    look_at("again", &none, &mut |ui| {
        at_bottom(ui, &mut composer, &asking);
    });
    let calm = state(ConnectionState::Online, Vec::new());
    let mut composer = selected();
    look_at("selection", &none, &mut |ui| {
        at_bottom(ui, &mut composer, &calm);
    });
}

/// The emoji picker with a right click (a long press) on its first favourite.
#[test]
fn look_at_the_emoji_favourites_menu() {
    let mut picker = crate::emoji_picker::Picker::default();
    picker.used("\u{1f600}");
    picker.favorites = vec!["\u{2764}".to_owned()];
    let right_click = |frame: usize, _: (f32, f32)| {
        let pos = egui::pos2(36.0, 50.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        match frame {
            3 => vec![egui::Event::PointerMoved(pos)],
            4 => vec![button(true)],
            5 => vec![button(false)],
            _ => Vec::new(),
        }
    };
    look_at("favourite", &right_click, &mut |ui| {
        crate::emoji_picker::picker(ui, &mut picker);
    });
}

/// A chat that was left has no screen of its own: its messages are reached from the chat list.
#[test]
fn the_sheet_without_a_chat_fits_a_finger() {
    let mut state = busy();
    state.apply(ClientEvent::ConversationsLoaded(Vec::new()));
    let mut shown = 0;
    fits_a_finger("outbox without a chat", |ui| {
        crate::conversation::composer::open_alone(ui.ctx());
        shown += show_alone(ui, &state).len() + 1;
    });
    assert!(shown > 0);
}

#[test]
fn look_at_the_sheet_without_a_chat() {
    let mut entries = vec![entry(1, OutboxState::Failed("outbox.reason_left".into()))];
    entries[0].conv = ConvId::new("g:gone");
    let state = state(ConnectionState::Online, entries);
    let none = |_: usize, _: (f32, f32)| Vec::new();
    look_at("alone", &none, &mut |ui| {
        crate::conversation::composer::open_alone(ui.ctx());
        show_alone(ui, &state);
    });
}

#[test]
fn look_at_the_emoji_names_and_the_quick_message_placeholders() {
    let calm = state(ConnectionState::Online, Vec::new());
    let mut composer = Composer::default();
    let type_name = |frame: usize, _: (f32, f32)| match frame {
        2 => vec![egui::Event::Text(":smi".into())],
        _ => Vec::new(),
    };
    look_at("names", &type_name, &mut |ui| {
        if ui.input(|i| i.time) < 0.05 {
            composer = Composer::default();
            ui.memory_mut(|m| m.request_focus(crate::conversation::composer::input_id()));
        }
        at_bottom(ui, &mut composer, &calm);
    });
    let mut composer = Composer::default();
    composer.quick_manager.create_for_test(&calm);
    let none = |_: usize, _: (f32, f32)| Vec::new();
    look_at("quick", &none, &mut |ui| {
        at_bottom(ui, &mut composer, &calm);
    });
}
