use zalor_model::{ClientEvent, ListEvent, MessageBody, MsgId, Timestamp, UserId};

use super::*;
use crate::responsive_tests::{SYSTEMS, command};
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
    let model = bench.app.model().clone();
    bench
        .app
        .popouts
        .close_all(&mut bench.app.conversation, &mut model.lock());
    assert_eq!(typed(&bench.app.conversation), "chưa gửi");
}

fn active(bench: &Bench) -> Option<ConvId> {
    bench.app.model().lock().state().active().cloned()
}

fn open_in_main(bench: &mut Bench, conv: &ConvId) {
    let model = bench.app.model().clone();
    let commands = model.lock().state_mut().open_conversation(conv);
    model.lock().dispatch_all(commands);
    bench.frame(Vec::new());
}

fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The main window draws after this pass's look at what is open: choosing a popped-out chat
/// there must bring its window forward, not take it away.
#[test]
fn choosing_a_popped_out_chat_in_the_palette_keeps_its_window() {
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    bench.app.toggle_palette();
    bench.frame(Vec::new());
    bench.frame(vec![egui::Event::Text("Cuộc trò chuyện 0 Gia".into())]);
    bench.frame(vec![press(egui::Key::Enter)]);
    bench.frame(Vec::new());
    assert_eq!(bench.app.popouts.open_convs(), [&big_conv()]);
    assert_eq!(active(&bench), None);
}

#[test]
fn popping_another_chat_out_leaves_the_open_one_open() {
    let mut bench = bench();
    let other = ConvId::new("u:1");
    open_in_main(&mut bench, &other);
    // Embedded windows (tests) share the main one: keep its message box off screen.
    bench.app.section = Section::Contacts;
    pop_out(&mut bench, &big_conv());
    assert_eq!(active(&bench), Some(other));
    assert_eq!(bench.app.popouts.open_convs(), [&big_conv()]);
}

/// Cursor and undo history belong to one window: the message box has the same id in all.
#[test]
fn a_window_leaves_the_main_message_boxes_cursor_alone() {
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    let id = crate::composer::input_id();
    bench.ctx.memory_mut(|m| m.request_focus(id));
    bench.frame(Vec::new());
    bench.frame(vec![egui::Event::Text("xyz".into())]);
    let cursor =
        egui::text_edit::TextEditState::load(&bench.ctx, id).and_then(|s| s.cursor.char_range());
    assert!(cursor.is_none(), "the window's cursor stayed behind");
}

/// What a window draws asks which conversation is open: it must be the window's, or a picture
/// opened there is judged by another chat's rules (and a card replies to another chat).
#[test]
fn a_picture_opened_in_a_window_belongs_to_its_chat() {
    let mut bench = bench();
    let model = bench.app.model().clone();
    model.lock().apply(ClientEvent::MessageReceived {
        conv: big_conv(),
        message: zalor_model::IncomingMessage {
            server_id: MsgId::new("photo"),
            local_id: None,
            sender: UserId::new("u1"),
            ts: Timestamp(1_800_000_000_000),
            body: MessageBody::Attachment(zalor_model::Attachment {
                kind: zalor_model::AttachmentKind::Image {
                    width: 1200,
                    height: 900,
                },
                url: Some("https://example.invalid/a.jpg".into()),
                ..zalor_model::Attachment::default()
            }),
            reactions: zalor_model::Reactions::default(),
        },
    });
    open_in_main(&mut bench, &ConvId::new("u:1"));
    bench.app.section = Section::Contacts;
    pop_out(&mut bench, &big_conv());
    bench.settle(20);
    let click = |bench: &mut Bench, at: egui::Pos2| {
        for pressed in [true, false] {
            bench.frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
    };
    let mut y = 40.0;
    while y < 700.0 {
        for x in [60.0, 120.0, 180.0, 240.0] {
            click(&mut bench, egui::pos2(x, y));
            if let Some(item) = crate::image_viewer::current(&bench.ctx) {
                let conv = item.origin.map(|o| o.conv);
                assert_eq!(conv, Some(big_conv()));
                return;
            }
        }
        y += 25.0;
    }
    panic!("no picture was clicked");
}

#[test]
fn a_locked_app_reads_nothing_for_a_window() {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    let model = bench.app.model().clone();
    model.lock().set_watched(Some(big_conv()));
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    bench.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(bench.app.lock.lock_now("me", &store));
    // No frame is drawn: the window may be in the tray.
    bench.app.sync();
    assert_eq!(model.lock().status().active, None);
}

#[test]
fn a_window_with_a_recording_asks_before_it_closes() {
    let mut view = ConversationView::default();
    assert!(!holds_recording(&mut view));
    view.composer_mut().record_for_test(&big_conv());
    assert!(holds_recording(&mut view));
    assert!(view.composer().asking_discard());
}

/// A dialog that comes up in the main window while the user is in a conversation's window.
#[test]
fn the_main_window_comes_forward_for_its_dialogs() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut popouts = Popouts::default();
    popouts.open(
        &big_conv(),
        &mut ConversationView::default(),
        &AttachUi::new(
            crate::attach::store::PrefsStore::memory(),
            Box::new(crate::attach::capture::NoCapture),
        ),
    );
    let pass = |popouts: &mut Popouts, dialog: bool| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if dialog {
                crate::modal::show(ui.ctx(), "t", "Title", 300.0, true, |_| {});
            }
            popouts.show_main_for_dialogs(ui.ctx());
        });
        out.textures_delta.clear();
        out.viewport_output
            .values()
            .any(|v| v.commands.contains(&ViewportCommand::Focus))
    };
    popouts.set_focused();
    assert!(!pass(&mut popouts, false));
    let came = pass(&mut popouts, true) | pass(&mut popouts, true);
    assert!(came);
    assert!(!pass(&mut popouts, true), "once");
}

#[test]
fn what_was_typed_just_before_a_window_closes_is_saved() {
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    let model = bench.app.model().clone();
    let window = &mut bench.app.popouts.windows[0];
    window
        .view
        .composer_mut()
        .type_text(&big_conv(), "chưa kịp lưu");
    hand_back(window, &mut bench.app.conversation, &mut model.lock());
    let core = model.lock();
    let saved = core.state().draft(&big_conv()).expect("saved on close");
    assert_eq!(saved.text.text, "chưa kịp lưu");
    assert_eq!(
        bench.app.conversation.composer().typed(&big_conv()),
        "chưa kịp lưu"
    );
}

#[test]
fn ctrl_w_deletes_a_word_while_typing_and_closes_otherwise() {
    for os in SYSTEMS {
        let ctx = egui::Context::default();
        ctx.set_os(os);
        for typing in [true, false] {
            // Command+W closes a window on a Mac, typing or not: Control+W deletes the word
            // there, and is not the command key.
            let closes = !typing || os.is_mac();
            let input = egui::RawInput {
                events: vec![egui::Event::Key {
                    key: Key::W,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: command(os),
                }],
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.input_mut(|i| {
                    assert_eq!(close_key(i, typing), closes, "{os:?} {typing}");
                    // Left for the input when it does not close.
                    assert_eq!(i.key_pressed(Key::W), !closes, "{os:?} {typing}");
                });
            });
            out.textures_delta.clear();
        }
    }
}

/// A window of a chat's own is no way round the question a link from outside asks first.
#[test]
fn a_link_still_asks_with_a_chat_in_its_own_window() {
    let mut bench = bench();
    pop_out(&mut bench, &big_conv());
    let link = crate::shell::link_intent("https://zalo.me/0912345678").expect("a link");
    bench.app.launches.push(link);
    bench.frame(Vec::new());
    bench.frame(Vec::new());
    let model = bench.app.model().clone();
    assert_eq!(
        *model.lock().state().contacts().lookup(),
        zalor_model::Lookup::Idle
    );
    assert!(!matches!(bench.app.section, Section::Contacts));
}

/// Every line of text in a pass.
fn texts(output: &egui::FullOutput) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    output.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

/// The crash offer and "What's new" are the main window's: a chat's own window, a real second
/// one here, draws neither.
#[test]
fn a_chats_own_window_shows_no_offer() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::diagnostics::{crash, save_in, welcome};
    use crate::i18n::t;

    for (name, offered) in [("crash", t("crash.title")), ("news", t("whatsnew.text"))] {
        let dir = std::env::temp_dir().join(format!("zalor-popout-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        save_in(&dir, welcome::WELCOMED, "1");
        if name == "crash" {
            save_in(&dir, welcome::SEEN_VERSION, &welcome::mark());
            crash::record(&dir, true, &crash::describe("main", None, "boom", ""));
            crash::keep_previous(&dir);
        } else {
            save_in(&dir, welcome::SEEN_VERSION, "0.0.1");
        }
        let (model, _commands) = model_with(20);
        model
            .lock()
            .apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let mut bench = Bench::new(model, egui::vec2(1280.0, 800.0));
        bench.app.keep_marks_in(dir.clone());
        let in_window = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&in_window);
        bench.ctx.set_embed_viewports(false);
        egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let id = viewport.ids.this;
            let input = egui::RawInput {
                viewport_id: id,
                viewports: std::iter::once((id, egui::ViewportInfo::default())).collect(),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(520.0, 680.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
            output.textures_delta.clear();
            seen.borrow_mut().extend(texts(&output));
        });
        pop_out(&mut bench, &big_conv());
        // The chat left the main window, so nothing keeps the offer back there.
        let main = texts(&bench.run(Vec::new()).0);
        assert!(main.iter().any(|l| l == offered), "{name}: {main:?}");
        let window = in_window.borrow();
        assert!(!window.is_empty(), "the second window was drawn");
        assert!(!window.iter().any(|l| l == offered), "{name}: {window:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Counts how often a chat's window was asked for.
struct Asked(std::sync::Arc<std::sync::Mutex<usize>>);

impl crate::host::ChatWindows for Asked {
    fn offered(&self) -> bool {
        true
    }
    fn open(&self, _: &str, _: &str) -> bool {
        *self.0.lock().unwrap() += 1;
        true
    }
}

/// A call link to a chat with a window of its own: the call is made in the app, and the window
/// does not come forward over it.
#[test]
fn a_call_shortcut_to_a_chat_with_a_window_calls_from_the_app() {
    // A person's chat: a group has no call shortcut.
    let conv = ConvId::new("u:1");
    let mut bench = bench();
    let asked = std::sync::Arc::<std::sync::Mutex<usize>>::default();
    crate::host::set_chat_windows(Box::new(Asked(asked.clone())));
    let model = bench.app.model().clone();
    let account = model.lock().state().account().unwrap().user_id.clone();
    crate::host::windows::holds(31, account.as_str(), &conv);
    model.lock().state_mut().close_conversation();
    bench
        .app
        .launches
        .push(crate::shell::LaunchIntent::CallChat(conv.clone()));
    crate::ui_tests::support::frames(&mut bench, 3);
    crate::ui_tests::support::click(&mut bench, crate::i18n::t("phone.call_confirm"));
    for _ in 0..3 {
        bench.frame(Vec::new());
    }
    assert!(model.lock().state().call().is_some(), "no call");
    assert_eq!(model.lock().state().active(), Some(&conv));
    assert_eq!(*asked.lock().unwrap(), 0, "the window came forward");
    crate::host::windows::dropped(31);
}
