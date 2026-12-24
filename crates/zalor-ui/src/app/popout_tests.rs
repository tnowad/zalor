use zalor_model::{ClientEvent, ListEvent, MessageBody, MsgId, Timestamp, UserId};

use super::*;
use crate::ui_tests::perf_tests::{Bench, big_conv, model_with};

fn bench() -> Bench {
    let (model, _commands) = model_with(20);
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    let mut bench = Bench::new(model, egui::vec2(1280.0, 800.0));
    bench.frame(Vec::new());
    bench
}

fn pop_out(bench: &mut Bench, conv: &ConvId) {
    let model = bench.app.model().clone();
    bench.app.pop_out(&mut model.lock(), conv);
    bench.frame(Vec::new());
    bench.frame(Vec::new());
}

#[test]
fn a_popped_out_chat_leaves_the_main_window_and_asking_for_it_does_not_bring_it_back() {
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    assert_eq!(bench.app.popouts.open_convs(), [&big_conv()]);
    let model = bench.app.model().clone();
    assert_eq!(model.lock().state().active(), None);
    let commands = model.lock().state_mut().open_conversation(&big_conv());
    model.lock().dispatch_all(commands);
    bench.frame(Vec::new());
    assert_eq!(model.lock().state().active(), None);
    assert_eq!(bench.app.popouts.open_convs(), [&big_conv()]);
}

#[test]
fn what_arrives_in_the_watched_window_is_read() {
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    let model = bench.app.model().clone();
    let arrive = |n: i64| {
        model.lock().apply(ClientEvent::MessageReceived {
            conv: big_conv(),
            message: zalor_model::IncomingMessage {
                server_id: MsgId::new(format!("new{n}")),
                local_id: None,
                sender: UserId::new("u1"),
                ts: Timestamp(1_800_000_000_000 + n),
                body: MessageBody::Text("chào".into()),
                reactions: zalor_model::Reactions::default(),
            },
        });
    };
    let unread = || {
        model
            .lock()
            .state()
            .conversation(&big_conv())
            .unwrap()
            .unread
    };
    arrive(1);
    assert_eq!(unread(), 1);
    model.lock().set_watched(Some(big_conv()));
    assert_eq!(unread(), 0);
    arrive(2);
    assert_eq!(unread(), 0);
    let status = model.lock().status();
    assert_eq!(status.active, Some(big_conv()));
    assert!(status.attended());
    model.lock().set_watched(None);
    arrive(3);
    assert_eq!(unread(), 1);
}

#[test]
fn hiding_a_chat_and_locking_close_its_window() {
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    let model = bench.app.model().clone();
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(vec![big_conv()])));
    bench.frame(Vec::new());
    assert!(bench.app.popouts.open_convs().is_empty());
    // And a hidden chat gets none.
    pop_out(&mut bench, &big_conv());
    assert!(bench.app.popouts.open_convs().is_empty());
}

#[test]
fn the_app_lock_closes_the_windows() {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    bench.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(bench.app.lock.lock_now("me", &store));
    bench.frame(Vec::new());
    assert!(bench.app.popouts.open_convs().is_empty());
}

#[test]
fn what_was_typed_moves_with_the_conversation_and_comes_back() {
    let mut bench = bench();
    let id = crate::composer::input_id();
    bench.ctx.memory_mut(|m| m.request_focus(id));
    bench.frame(Vec::new());
    bench.frame(vec![egui::Event::Text("chưa gửi".into())]);
    let typed = |view: &ConversationView| view.composer().typed(&big_conv()).to_owned();
    assert_eq!(typed(&bench.app.conversation), "chưa gửi");
    pop_out(&mut bench, &big_conv());
    assert_eq!(typed(&bench.app.conversation), "");
    bench.app.popouts.close_all(&mut bench.app.conversation);
    assert_eq!(typed(&bench.app.conversation), "chưa gửi");
}
