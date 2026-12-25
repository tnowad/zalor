mod desktop;
mod first_steps;
mod gallery;
mod mutes;
mod places;
mod seen;
use desktop::{conv, with_desktop};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
    MsgId, Timestamp, UserId,
};

use super::*;
use crate::model::ModelOptions;
use crate::shell::{DesktopHooks, ShellRequest, ShellSender, shell_channel};
use crate::wiring::{EventSink, Waker, event_channel};

pub(super) struct Rig {
    pub(super) app: UiApp,
    pub(super) events: EventSink,
    rx: mpsc::Receiver<ClientEvent>,
    pub(super) commands: mpsc::Receiver<Command>,
}

impl Rig {
    pub(super) fn new() -> Self {
        let (cmd_tx, commands) = mpsc::channel();
        let model = SharedModel::new(Box::new(cmd_tx), &ModelOptions::default());
        let (events, rx) = event_channel();
        Self {
            app: UiApp::new(model),
            events,
            rx,
            commands,
        }
    }

    /// What the model thread does, on this thread.
    pub(super) fn pump(&self) {
        self.app.model().pump(&self.rx, &mut Vec::new());
    }

    pub(super) fn signed_in(&self) {
        self.events.send(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
    }
}

/// Runs frames of a [`UiApp`]'s window content without a window or GPU.
struct Headless {
    ctx: egui::Context,
    time: f64,
}

impl Headless {
    fn new() -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        Self { ctx, time: 0.0 }
    }

    fn frame(&mut self, rig: &mut Rig, events: Vec<egui::Event>) {
        rig.pump();
        self.time += 0.05;
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            time: Some(self.time),
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| rig.app.draw(ui));
        // No renderer here; the fork asserts that texture deltas are consumed.
        output.textures_delta.clear();
    }

    /// The texts of one more frame, with the middle of each.
    fn painted(&mut self, rig: &mut Rig) -> std::collections::HashMap<String, egui::Pos2> {
        fn walk(shape: &egui::Shape, out: &mut std::collections::HashMap<String, egui::Pos2>) {
            match shape {
                egui::Shape::Text(t) => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    out.insert(t.galley.text().to_owned(), rect.center());
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        rig.pump();
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            time: Some(self.time),
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| rig.app.draw(ui));
        output.textures_delta.clear();
        let mut out = std::collections::HashMap::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    fn click(&mut self, rig: &mut Rig, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(rig, vec![egui::Event::PointerMoved(pos), button(true)]);
        self.frame(rig, vec![button(false)]);
    }
}

/// Back on the lock screen leaves the app; what is behind the lock stays as it was.
#[test]
fn back_reaches_nothing_behind_the_lock() {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("a", 1)]));
    rig.pump();
    let a = ConvId::new("a");
    rig.app.model().lock().state_mut().open_conversation(&a);
    rig.app.section = Section::Contacts;
    rig.app.info_drawer = true;
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    assert!(rig.app.lock.lock_now("me", &store));
    let ctx = egui::Context::default();
    assert_eq!(rig.app.back_depth(&ctx), 0);
    assert_eq!(rig.app.back(&ctx), Back::Leave);
    assert_eq!(rig.app.section, Section::Contacts);
    assert!(rig.app.info_drawer);
    assert_eq!(rig.app.model().lock().state().active(), Some(&a));
}

/// The privacy page goes under the lock with everything else, and no question of it stays up.
#[test]
fn the_privacy_page_is_under_the_app_lock() {
    use zalor_model::app_lock::{LockEntry, LockStore};
    let mut rig = Rig::new();
    let mut h = Headless::new();
    rig.signed_in();
    rig.pump();
    rig.app.dialog = Some(crate::dialogs::Dialog::Settings(
        crate::dialogs::Page::Privacy,
    ));
    let title = crate::i18n::t("hub.overview");
    for _ in 0..3 {
        h.frame(&mut rig, Vec::new());
    }
    assert!(h.painted(&mut rig).contains_key(title));
    let mut store = LockStore::default();
    store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
    rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
    assert!(rig.app.lock.lock_now("me", &store));
    for _ in 0..3 {
        h.frame(&mut rig, Vec::new());
    }
    let painted = h.painted(&mut rig);
    for key in [
        "hub.overview",
        "hub.data",
        "leaves.title",
        "privacy.personal",
    ] {
        assert!(!painted.contains_key(crate::i18n::t(key)), "{key}");
    }
}

fn older_pages(commands: &mpsc::Receiver<Command>) -> Vec<Command> {
    commands
        .try_iter()
        .filter(|c| {
            matches!(
                c,
                Command::LoadHistory {
                    before: Some(_),
                    ..
                }
            )
        })
        .collect()
}

#[test]
fn login_screens_draw_headless() {
    use zalor_model::QrImage;

    let mut h = Headless::new();
    let mut rig = Rig::new();
    assert_eq!(rig.commands.try_recv(), Ok(Command::StartQrLogin));
    h.frame(&mut rig, Vec::new());
    rig.events.send(ClientEvent::QrReady {
        image: QrImage::Modules {
            size: 21,
            dark: (0..21 * 21).map(|i| i % 3 == 0).collect(),
        },
        expires_at: Some(Timestamp(i64::MAX / 2)),
    });
    h.frame(&mut rig, Vec::new());
    rig.events.send(ClientEvent::QrScanned {
        display_name: "Lan".into(),
        avatar_url: None,
    });
    h.frame(&mut rig, Vec::new());
    rig.events.send(ClientEvent::QrExpired);
    h.frame(&mut rig, Vec::new());
    rig.signed_in();
    h.frame(&mut rig, Vec::new());
    assert!(rig.app.model().lock().state().account().is_some());
    // The account settings are asked for after the chat list.
    assert_eq!(
        rig.commands
            .try_iter()
            .filter(|c| !matches!(c, Command::Privacy(_)))
            .last(),
        Some(Command::LoadConversations)
    );
}

/// The login screen's language links are stored in the app preferences like the Settings
/// switch (English is already the process language, so the click changes nothing else).
#[test]
fn login_language_link_is_stored_in_the_preferences() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut time = 0.0;
    let mut rig = Rig::new();
    assert_eq!(rig.app.app_prefs.language, None);
    // The first pass lays the stack out; the second centres it.
    frame_shapes(&ctx, &mut rig, time, Vec::new());
    click(&ctx, &mut rig, &mut time, "English");
    assert_eq!(rig.app.app_prefs.language, Some(Lang::En));
}

/// An expired session draws its prompt over the chats; "Log in" (what its button does)
/// leads to the QR screen.
#[test]
fn expired_session_prompt_draws_headless() {
    let mut h = Headless::new();
    let mut rig = Rig::new();
    rig.signed_in();
    h.frame(&mut rig, Vec::new());
    rig.events.send(ClientEvent::SessionExpired);
    h.frame(&mut rig, Vec::new());
    h.frame(&mut rig, Vec::new());
    assert!(rig.app.model().lock().state().session_expired());
    // The button's effect.
    let command = rig.app.model().lock().state_mut().log_in_again();
    assert_eq!(command, Some(Command::LogInAgain));
    h.frame(&mut rig, Vec::new());
    assert!(matches!(
        rig.app.model().lock().state().session(),
        Session::QrLogin(_)
    ));
}

/// "Log out" on the prompt asks first; Back (an Escape) and "No" close the
/// question only, and "Logout" signs out. With a mouse, and with a finger on a small phone.
#[test]
fn expired_session_prompt_logs_out_after_asking() {
    use crate::i18n::t;
    for (size, touch) in [
        (egui::vec2(320.0, 568.0), true),
        (egui::vec2(1000.0, 700.0), false),
    ] {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        if touch {
            crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
        }
        let mut rig = Rig::new();
        let mut time = 0.0;
        let mut frame = |rig: &mut Rig, events: Vec<egui::Event>| {
            rig.pump();
            time += 0.05;
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
            output.textures_delta.clear();
            output.shapes
        };
        // Presses the button painted as `label`, which must be on the screen.
        let mut press = |rig: &mut Rig, label: &str| {
            frame(rig, Vec::new());
            let shapes = frame(rig, Vec::new());
            let at = text_center(&shapes, label)
                .unwrap_or_else(|| panic!("{label:?}: {:?}", painted_texts(&shapes)));
            assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains(at));
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(rig, vec![egui::Event::PointerMoved(at), button(true)]);
            frame(rig, vec![button(false)]);
            frame(rig, Vec::new())
        };
        rig.signed_in();
        rig.events.send(ClientEvent::SessionExpired);
        rig.pump();
        while rig.commands.try_recv().is_ok() {}

        press(&mut rig, t("account.log_out"));
        assert!(rig.app.expired_logout, "asked");
        assert_eq!(rig.app.back(&ctx), Back::Escape);
        press(&mut rig, t("applock.logout_no"));
        assert!(!rig.app.expired_logout);

        // The prompt and the question over it take a Back each.
        press(&mut rig, t("account.log_out"));
        assert_eq!(rig.app.back_depth(&ctx), 2);
        let mut time = 100.0;
        frame_shapes(&ctx, &mut rig, time, vec![crate::app::escape_key(true)]);
        time += 0.05;
        frame_shapes(&ctx, &mut rig, time, Vec::new());
        assert!(!rig.app.expired_logout, "Back closes the question");
        assert_eq!(rig.app.back_depth(&ctx), 1);
        assert!(rig.app.model().lock().state().session_expired());
        assert!(rig.commands.try_iter().all(|c| c != Command::Logout));
    }
}

/// The confirmation's "Logout" sends the command that removes the account's files.
#[test]
fn expired_session_prompt_confirmed_sends_logout() {
    use crate::i18n::t;
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut rig = Rig::new();
    rig.signed_in();
    rig.events.send(ClientEvent::SessionExpired);
    rig.pump();
    while rig.commands.try_recv().is_ok() {}
    let mut time = 0.0;
    frame_shapes(&ctx, &mut rig, time, Vec::new());
    click(&ctx, &mut rig, &mut time, t("account.log_out"));
    frame_shapes(&ctx, &mut rig, time, Vec::new());
    confirm(&ctx, &mut rig, &mut time, t("applock.logout_yes"));
    assert!(rig.commands.try_iter().any(|c| c == Command::Logout));
    assert!(!rig.app.expired_logout);
}

/// Every sign-out asks, says what stays, and takes the imported messages only when ticked.
#[test]
fn signing_out_keeps_the_imported_messages_unless_ticked() {
    use crate::i18n::t;
    for tick in [false, true] {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut rig = Rig::new();
        rig.signed_in();
        while rig.commands.try_recv().is_ok() {}
        rig.app.dialog = Some(Dialog::Account);
        let mut time = 0.0;
        frame_shapes(&ctx, &mut rig, time, Vec::new());
        let log_out = format!("{} {}", crate::icons::SIGN_OUT, t("account.log_out"));
        click(&ctx, &mut rig, &mut time, &log_out);
        frame_shapes(&ctx, &mut rig, time, Vec::new());
        assert!(
            rig.commands.try_iter().all(|c| c != Command::Logout),
            "asked"
        );
        if tick {
            click(&ctx, &mut rig, &mut time, t("applock.logout_imported"));
        }
        confirm(&ctx, &mut rig, &mut time, t("applock.logout_yes"));
        let sent: Vec<Command> = rig
            .commands
            .try_iter()
            .filter(|c| matches!(c, Command::Logout | Command::DeleteImportedHistory))
            .collect();
        let mut wanted = vec![Command::Logout];
        if tick {
            wanted.insert(0, Command::DeleteImportedHistory);
        }
        assert_eq!(sent, wanted, "{tick}");
    }
}

/// Draws the chat list and a long conversation, then scrolls the log to the top.
#[test]
fn message_log_pages_on_scroll_to_top() {
    let mut h = Headless::new();
    let mut rig = Rig::new();
    rig.signed_in();
    let conv = ConvId::new("g");
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "Nhóm Gia Đình",
        )]));
    h.frame(&mut rig, Vec::new());
    assert!(
        !rig.app
            .model()
            .lock()
            .state_mut()
            .open_conversation(&conv)
            .is_empty()
    );
    rig.events.send(ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: (0..200)
            .map(|i| IncomingMessage {
                server_id: MsgId::new(format!("m{i}")),
                local_id: None,
                sender: UserId::new(if i % 2 == 0 { "me" } else { "lan" }),
                ts: Timestamp(1_700_000_000_000 + i * 600_000),
                body: MessageBody::Text(format!("Tiếng Việt ổ ạ ữ #{i}")),
                reactions: zalor_model::Reactions::default(),
            })
            .collect(),
        has_older: true,
    });
    for _ in 0..5 {
        h.frame(&mut rig, Vec::new());
    }
    // The log starts pinned to the bottom, so it does not page older history on its own.
    assert_eq!(older_pages(&rig.commands), []);

    let wheel_up = || {
        vec![
            egui::Event::PointerMoved(egui::pos2(650.0, 350.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 100_000.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    for _ in 0..10 {
        h.frame(&mut rig, wheel_up());
    }
    // One page, even though the view stays at the top for several frames.
    assert_eq!(
        older_pages(&rig.commands),
        [Command::LoadHistory {
            conv: conv.clone(),
            before: Some(MsgId::new("m0")),
            limit: zalor_model::HISTORY_PAGE,
        }]
    );

    assert!(
        rig.app
            .model()
            .lock()
            .state_mut()
            .send_text(&conv, "xin chào", Timestamp(1_800_000_000_000))
            .is_some()
    );
    h.frame(&mut rig, Vec::new());
}

/// Texts of the galleys painted in `shapes` (recursively).
fn painted_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &mut out);
    }
    out
}

/// The To-do section paints its tabs and the tasks, and a `chat.todo` line is a card.
/// Syncs `task`, and with it a copy from a hidden chat, which the board neither lists nor
/// counts.
fn send_tasks(rig: &Rig, task: &zalor_model::Task) {
    let secret = zalor_model::Task {
        id: "8".into(),
        content: "Việc kín".into(),
        conv: Some(ConvId::new("g:hidden")),
        ..task.clone()
    };
    let hidden = vec![ConvId::new("g:hidden")];
    rig.events
        .send(ClientEvent::List(zalor_model::ListEvent::HiddenSet(hidden)));
    rig.events
        .send(ClientEvent::Todo(zalor_model::TodoEvent::Synced {
            tasks: vec![task.clone(), secret],
            deleted: vec![],
        }));
}

#[test]
fn todo_section_and_task_card_are_painted() {
    use zalor_model::{Assignee, Task, TaskCard, TodoStatus};
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let mut rig = Rig::new();
    rig.signed_in();
    let conv = ConvId::new("g:1");
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "Nhóm",
        )]));
    let task = Task {
        id: "7".into(),
        creator: UserId::new("lan"),
        assignees: vec![Assignee {
            user: UserId::new("me"),
            status: TodoStatus::Waiting,
        }],
        content: "Gửi báo cáo tuần".into(),
        conv: Some(conv.clone()),
        ..Task::default()
    };
    send_tasks(&rig, &task);
    rig.pump();
    rig.app.section = Section::Todo;
    let frames = |rig: &mut Rig, from: i32| {
        let mut texts = Vec::new();
        for i in from..from + 4 {
            rig.pump();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                time: Some(f64::from(i) * 0.05),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
            output.textures_delta.clear();
            texts = painted_texts(&output.shapes);
        }
        texts
    };
    let texts = frames(&mut rig, 0);
    for want in [
        "To-Do",
        "Assigned",
        "Received",
        "Following",
        "Doing: 1",
        "Gửi báo cáo tuần",
    ] {
        assert!(
            texts.iter().any(|t| t == want),
            "{want:?} not painted; painted: {texts:?}"
        );
    }
    // The board asked the service for its tasks once.
    let loads = rig
        .commands
        .try_iter()
        .filter(|c| matches!(c, Command::Todo(zalor_model::TodoCommand::Load)))
        .count();
    assert_eq!(loads, 0, "the board was already loaded");
    // A line about the task in its chat is a card.
    rig.app.section = Section::Messages;
    rig.app.model().lock().state_mut().open_conversation(&conv);
    rig.events.send(ClientEvent::MessageReceived {
        conv,
        message: IncomingMessage {
            server_id: MsgId::new("9"),
            local_id: None,
            sender: UserId::new("lan"),
            ts: Timestamp(1_700_000_100_000),
            body: MessageBody::Task(Box::new(TaskCard {
                action: "todo.create".into(),
                task,
                names: vec!["Tôi".into()],
            })),
            reactions: zalor_model::Reactions::default(),
        },
    });
    let texts = frames(&mut rig, 10);
    for want in ["Gửi báo cáo tuần", "Task assigned"] {
        assert!(
            texts.iter().any(|t| t == want),
            "{want:?} not painted; painted: {texts:?}"
        );
    }
}

/// A short conversation (history plus a live message) is painted, text included.
#[test]
fn open_conversation_paints_its_messages() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let mut rig = Rig::new();
    rig.signed_in();
    let conv = ConvId::new("g:1");
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            conv.clone(),
            ConversationKind::Group { member_count: 3 },
            "Nhóm",
        )]));
    rig.pump();
    let open = rig.app.model().lock().state_mut().open_conversation(&conv);
    assert!(!open.is_empty());
    let msg = |id: &str, text: &str, ts: i64| IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new("lan"),
        ts: Timestamp(ts),
        body: MessageBody::Text(text.into()),
        reactions: zalor_model::Reactions::default(),
    };
    rig.events.send(ClientEvent::HistoryLoaded {
        conv: conv.clone(),
        messages: vec![msg("1", "lịch sử một", 1_700_000_000_000)],
        has_older: false,
    });
    rig.events.send(ClientEvent::MessageReceived {
        conv: conv.clone(),
        message: msg("2", "tin mới hai", 1_700_000_100_000),
    });
    let mut texts = Vec::new();
    for i in 0..4 {
        rig.pump();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            time: Some(f64::from(i) * 0.05),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
        output.textures_delta.clear();
        texts = painted_texts(&output.shapes);
    }
    for want in ["lịch sử một", "tin mới hai"] {
        assert!(
            texts.iter().any(|t| t == want),
            "{want:?} not painted; painted: {texts:?}"
        );
    }
}

#[derive(Default)]
struct Recorded {
    statuses: Vec<ShellStatus>,
    started: u32,
    exiting: u32,
}

struct Record {
    seen: Rc<RefCell<Recorded>>,
    close_to_tray: bool,
}

impl DesktopHooks for Record {
    fn started(&mut self) {
        self.seen.borrow_mut().started += 1;
    }
    fn status_changed(&mut self, status: &ShellStatus) {
        self.seen.borrow_mut().statuses.push(status.clone());
    }
    fn close_to_tray(&mut self) -> bool {
        self.close_to_tray
    }
    fn exiting(&mut self) {
        self.seen.borrow_mut().exiting += 1;
    }
}

/// The centre of the first painted text equal to `want`.
/// The last place `want` is painted as a whole text.
fn last_text_center(shapes: &[egui::epaint::ClippedShape], want: &str) -> Option<egui::Pos2> {
    fn walk(shape: &egui::Shape, want: &str, out: &mut Option<egui::Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                *out = Some(t.pos + t.galley.rect.center().to_vec2());
            }
            egui::Shape::Vec(v) => {
                for s in v {
                    walk(s, want, out);
                }
            }
            _ => {}
        }
    }
    let mut out = None;
    for s in shapes {
        walk(&s.shape, want, &mut out);
    }
    out
}

fn text_center(shapes: &[egui::epaint::ClippedShape], want: &str) -> Option<egui::Pos2> {
    fn walk(shape: &egui::Shape, want: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == want => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
            _ => None,
        }
    }
    shapes.iter().find_map(|s| walk(&s.shape, want))
}

/// Runs one frame and returns what it painted.
fn frame_shapes(
    ctx: &egui::Context,
    rig: &mut Rig,
    time: f64,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::ClippedShape> {
    rig.pump();
    let input = egui::RawInput {
        events,
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 700.0),
        )),
        time: Some(time),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
    output.textures_delta.clear();
    output.shapes
}

/// Clicks the painted text `label` over two frames; returns the shapes after.
fn click(
    ctx: &egui::Context,
    rig: &mut Rig,
    time: &mut f64,
    label: &str,
) -> Vec<egui::epaint::ClippedShape> {
    let shapes = frame_shapes(ctx, rig, *time, Vec::new());
    let pos = text_center(&shapes, label)
        .unwrap_or_else(|| panic!("{label:?} not painted: {:?}", painted_texts(&shapes)));
    click_at(ctx, rig, time, pos)
}

/// [`click`] on the last `label` painted: a question's button, which its title may repeat.
fn confirm(ctx: &egui::Context, rig: &mut Rig, time: &mut f64, label: &str) {
    let shapes = frame_shapes(ctx, rig, *time, Vec::new());
    let pos = shapes
        .iter()
        .rev()
        .find_map(|s| text_center(std::slice::from_ref(s), label))
        .unwrap_or_else(|| panic!("{label:?} not painted: {:?}", painted_texts(&shapes)));
    click_at(ctx, rig, time, pos);
}

fn click_at(
    ctx: &egui::Context,
    rig: &mut Rig,
    time: &mut f64,
    pos: egui::Pos2,
) -> Vec<egui::epaint::ClippedShape> {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    *time += 0.05;
    frame_shapes(
        ctx,
        rig,
        *time,
        vec![egui::Event::PointerMoved(pos), button(true)],
    );
    *time += 0.05;
    frame_shapes(ctx, rig, *time, vec![button(false)])
}

/// The call button dials; the call bar shows ringing, then the duration with mute and
/// hang up; a call line is left in the chat. An incoming call shows accept and decline.
#[test]
#[allow(clippy::too_many_lines)] // one scripted call, step by step
fn call_bar_headless() {
    use zalor_model::{CallOutcome, CallPhase};

    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let mut time = 0.0;
    let mut rig = Rig::new();
    rig.signed_in();
    let lan = ConvId::new("u:lan");
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            lan.clone(),
            ConversationKind::Direct {
                peer: UserId::new("lan"),
            },
            "Lan",
        )]));
    rig.pump();
    rig.app.model().lock().state_mut().open_conversation(&lan);
    rig.commands.try_iter().for_each(drop);

    // The header's call button.
    let shapes = click(&ctx, &mut rig, &mut time, crate::icons::PHONE);
    assert_eq!(
        // The open chat's board loads too (group tools).
        rig.commands
            .try_iter()
            .filter(|c| {
                !matches!(
                    c,
                    Command::GroupTools(_) | Command::LoadLastOnline { .. } | Command::Privacy(_)
                )
            })
            .collect::<Vec<_>>(),
        [Command::StartCall {
            conv: lan.clone(),
            peer: UserId::new("lan"),
            video: false
        }]
    );
    let _ = shapes;
    time += 0.05;
    let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    assert!(texts.iter().any(|t| t == "Calling…"), "{texts:?}");

    rig.events.send(ClientEvent::CallStarted {
        call_id: 42,
        conv: lan.clone(),
        peer: UserId::new("lan"),
        video: false,
    });
    rig.events.send(ClientEvent::CallPhase {
        call_id: 42,
        phase: CallPhase::Ringing,
        at: time_fmt::now(),
    });
    time += 0.05;
    let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    assert!(texts.iter().any(|t| t == "Ringing…"), "{texts:?}");

    rig.events.send(ClientEvent::CallPhase {
        call_id: 42,
        phase: CallPhase::Connected,
        at: Timestamp(time_fmt::now().millis() - 65_000),
    });
    let shapes = click(&ctx, &mut rig, &mut time, "Mute");
    assert_eq!(
        rig.commands.try_iter().collect::<Vec<_>>(),
        [Command::SetCallMuted { muted: true }]
    );
    let texts = painted_texts(&shapes);
    assert!(
        texts.iter().any(|t| t.starts_with("1:0")),
        "no duration: {texts:?}"
    );
    click(&ctx, &mut rig, &mut time, "Hang up");
    assert_eq!(
        rig.commands.try_iter().collect::<Vec<_>>(),
        [Command::HangUpCall]
    );
    rig.events.send(ClientEvent::CallEnded {
        call_id: Some(42),
        conv: lan.clone(),
        peer: UserId::new("lan"),
        outgoing: true,
        video: false,
        outcome: CallOutcome::Completed,
        duration_s: 65,
        ts: time_fmt::now(),
    });
    let mut texts = Vec::new();
    for _ in 0..3 {
        time += 0.05;
        texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    }
    assert!(
        // The log draws its own call icon before the text.
        texts.iter().any(|t| t.ends_with("Outgoing call · 1:05")),
        "no call line: {texts:?}"
    );
    assert!(!texts.iter().any(|t| t == "Hang up"));

    // Incoming: accept and decline; Accept answers.
    rig.events.send(ClientEvent::CallIncoming {
        call_id: 43,
        conv: lan.clone(),
        peer: UserId::new("lan"),
        peer_name: String::new(),
        video: false,
    });
    // The prompt is a modal: its first frame only measures it.
    let mut texts = Vec::new();
    for _ in 0..2 {
        time += 0.05;
        texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    }
    for want in ["Incoming call", "Accept", "Decline"] {
        assert!(texts.iter().any(|t| t == want), "{want:?}: {texts:?}");
    }
    click(&ctx, &mut rig, &mut time, "Accept");
    assert_eq!(
        rig.commands.try_iter().collect::<Vec<_>>(),
        [Command::AnswerCall]
    );
    let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time + 0.05, Vec::new()));
    assert!(texts.iter().any(|t| t == "Connecting…"), "{texts:?}");
}

/// The rail switches to contacts and back, the header toggles the info panel, and the
/// rail's settings tile opens the settings dialog.
#[test]
fn rail_info_panel_and_dialogs_headless() {
    use zalor_model::Profile;

    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut time = 0.0;
    let mut rig = Rig::new();
    rig.signed_in();
    let g = ConvId::new("g:1");
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
            g.clone(),
            ConversationKind::Group { member_count: 7 },
            "Nhóm",
        )]));
    rig.events.send(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("lan"),
        display_name: "Nguyễn Lan".into(),
        avatar_url: None,
    }]));
    rig.pump();
    rig.app.model().lock().state_mut().open_conversation(&g);

    // 1000 px leave too little room: the panel starts hidden; the header's toggle opens it,
    // and closes it again.
    let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    assert!(!texts.iter().any(|t| t == "Group Info"), "{texts:?}");
    // The click lands while the panels are laid out; the next frame shows the change.
    let toggle = |rig: &mut Rig, time: &mut f64| {
        // The rail has one too; the header's is painted last.
        let shapes = frame_shapes(&ctx, rig, *time, Vec::new());
        let pos = last_text_center(&shapes, crate::icons::SIDEBAR_SIMPLE).expect("toggle");
        click_at(&ctx, rig, time, pos);
        *time += 0.05;
        painted_texts(&frame_shapes(&ctx, rig, *time, Vec::new()))
    };
    let texts = toggle(&mut rig, &mut time);
    assert!(texts.iter().any(|t| t == "Group Info"), "{texts:?}");
    assert!(texts.iter().any(|t| t.ends_with("7 members")), "{texts:?}");
    let texts = toggle(&mut rig, &mut time);
    assert!(!texts.iter().any(|t| t == "Group Info"), "{texts:?}");

    click(&ctx, &mut rig, &mut time, crate::icons::ADDRESS_BOOK);
    time += 0.05;
    let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    assert!(texts.iter().any(|t| t == "Friends (1)"), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Nguyễn Lan"), "{texts:?}");
    click(&ctx, &mut rig, &mut time, crate::icons::CHAT_CIRCLE_DOTS);
    assert_eq!(rig.app.section, Section::Messages);

    // The list header's add-friend button opens the find-by-phone page in Contacts.
    click(&ctx, &mut rig, &mut time, crate::icons::USER_PLUS);
    assert_eq!(rig.app.section, Section::Contacts);
    time += 0.05;
    let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    assert!(
        texts.iter().any(|t| t == "Add friend by phone number"),
        "{texts:?}"
    );
    click(&ctx, &mut rig, &mut time, crate::icons::CHAT_CIRCLE_DOTS);
    assert_eq!(rig.app.section, Section::Messages);

    click(&ctx, &mut rig, &mut time, crate::icons::GEAR_SIX);
    assert_eq!(rig.app.dialog, Some(Dialog::Settings(Page::General)));
    let mut texts = Vec::new();
    for _ in 0..2 {
        time += 0.05;
        texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
    }
    for want in ["Settings", "Appearance", "Theme"] {
        assert!(texts.iter().any(|t| t == want), "{want:?}: {texts:?}");
    }
    click(&ctx, &mut rig, &mut time, "Sync & backup");
    assert_eq!(rig.app.dialog, Some(Dialog::Settings(Page::Sync)));
}

#[test]
fn the_sign_in_screen_has_the_saved_look_from_the_first_frame() {
    use crate::look::Accent;

    for (accent, high_contrast) in [(Accent::Rose, false), (Accent::Rose, true)] {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut rig = Rig::new();
        let mut prefs = crate::app_prefs::AppPrefs::default();
        prefs.look.accent = accent;
        prefs.access.high_contrast = high_contrast;
        let hooks = Box::new(Record {
            seen: Rc::default(),
            close_to_tray: false,
        });
        let (_sender, requests) = shell_channel(&Waker::default());
        rig.app = std::mem::replace(&mut rig.app, Rig::new().app)
            .with_app_prefs(prefs)
            .with_desktop(crate::Desktop { hooks, requests });
        rig.app.shell_logic(&ctx);
        frame_shapes(&ctx, &mut rig, 0.0, Vec::new());
        let style = ctx.global_style();
        let dark = style.visuals.dark_mode;
        // High contrast keeps its own colours, so the accent gives way to it.
        let shown = if high_contrast { Accent::Blue } else { accent };
        assert_eq!(
            style.visuals.text_cursor.stroke.color,
            crate::theme::palette_with(dark, shown).primary,
            "high contrast {high_contrast}"
        );
        assert_eq!(crate::look::choices(&ctx).high_contrast, high_contrast);
    }
}

/// The warning says where to choose: it is whole on the narrowest phone, in both languages.
#[test]
fn the_history_limits_warning_is_not_cut_off() {
    use crate::i18n::{Lang, with_lang};
    fn elided(shape: &egui::Shape, of: &str) -> Option<bool> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == of => Some(t.galley.elided),
            egui::Shape::Vec(v) => v.iter().find_map(|s| elided(s, of)),
            _ => None,
        }
    }
    for lang in [Lang::En, Lang::Vi] {
        with_lang(lang, || {
            let message = crate::i18n::t("history.limits_ask");
            let mut rig = Rig::new();
            let h = Headless::new();
            rig.signed_in();
            rig.events
                .send(ClientEvent::ConversationsLoaded(Vec::new()));
            rig.events.send(ClientEvent::Error {
                message: message.into(),
            });
            let mut cut = None;
            for _ in 0..3 {
                rig.pump();
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 568.0),
                    )),
                    ..Default::default()
                };
                let mut out = h.ctx.run_ui(input, |ui| rig.app.draw(ui));
                out.textures_delta.clear();
                cut = out.shapes.iter().find_map(|s| elided(&s.shape, message));
            }
            assert_eq!(cut, Some(false), "{lang:?}");
        });
    }
}

/// Signed out (not expired) and in again as the same account: the views start fresh.
#[test]
fn a_sign_out_resets_the_views_even_for_the_same_account() {
    let mut rig = Rig::new();
    let mut ui = Headless::new();
    for (expired, reset) in [(true, false), (false, true)] {
        rig.signed_in();
        rig.pump();
        ui.frame(&mut rig, Vec::new());
        rig.app.noti_open = true;
        rig.events.send(if expired {
            ClientEvent::SessionExpired
        } else {
            ClientEvent::LoggedOut { reason: None }
        });
        rig.pump();
        ui.frame(&mut rig, Vec::new());
        rig.signed_in();
        rig.pump();
        ui.frame(&mut rig, Vec::new());
        assert_eq!(!rig.app.noti_open, reset);
    }
}

#[test]
fn coming_back_opens_the_same_chat_unless_it_is_hidden_now() {
    use crate::resume::{Place, restore, saved};
    for hidden in [false, true] {
        let mut rig = Rig::new();
        rig.signed_in();
        let conv = ConvId::new("u:2");
        rig.events.send(ClientEvent::ConversationsLoaded(vec![
            zalor_model::Conversation::new(
                conv.clone(),
                zalor_model::ConversationKind::Direct {
                    peer: UserId::new("2"),
                },
                "Lan",
            ),
        ]));
        if hidden {
            rig.events
                .send(ClientEvent::List(zalor_model::ListEvent::HiddenSet(vec![
                    conv.clone(),
                ])));
        }
        rig.pump();
        restore(
            Place {
                account: "me".into(),
                conv: "u:2".into(),
                at: None,
            }
            .write(),
        );
        let ctx = egui::Context::default();
        rig.app.resume_frame(&ctx);
        let open = rig.app.model().lock().state().active().cloned();
        assert_eq!(open, (!hidden).then_some(conv));
        assert_eq!(saved().is_empty(), hidden, "{:?}", saved());
    }
}

#[test]
fn what_was_stopped_is_asked_to_be_saved_before_anything_else() {
    let rig = Rig::new();
    rig.signed_in();
    rig.events
        .send(ClientEvent::ConversationsLoaded(vec![conv("2", 0)]));
    rig.events.send(ClientEvent::WritingLoaded(Box::default()));
    rig.pump();
    let conv = ConvId::new("2");
    let plan = zalor_model::writing::WritingOp::Plan {
        conv,
        text: zalor_model::RichText::plain("chào"),
        quote: None,
        at: i64::MAX,
    };
    let mut core = rig.app.model().lock();
    let commands = core.state_mut().writing_op(plan, Timestamp(0));
    core.dispatch_all(commands);
    while rig.commands.try_recv().is_ok() {}
    let block = core.state_mut().block_user(&UserId::new("2")).unwrap();
    core.dispatch(block);
    assert!(matches!(
        rig.commands.try_recv(),
        Ok(Command::SaveWriting { .. })
    ));
    assert!(matches!(rig.commands.try_recv(), Ok(Command::Contacts(_))));
}

#[test]
fn a_held_planned_message_is_told_of_without_its_words_or_a_hidden_chats_name() {
    for hidden in [false, true] {
        let rig = Rig::new();
        rig.signed_in();
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![conv("2", 0)]));
        rig.events.send(ClientEvent::WritingLoaded(Box::default()));
        rig.pump();
        let id = ConvId::new("2");
        let plan = zalor_model::writing::WritingOp::Plan {
            conv: id.clone(),
            text: zalor_model::RichText::plain("bí mật"),
            quote: None,
            at: 1,
        };
        let mut core = rig.app.model().lock();
        let commands = core.state_mut().writing_op(plan, Timestamp(0));
        core.dispatch_all(commands);
        if hidden {
            core.state_mut().hide_conversation(&id, true);
        }
        assert!(core.due_notices(Timestamp(10_000_000)).is_empty());
        let saves: Vec<u64> = std::iter::from_fn(|| rig.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::SaveWriting { seq, .. } => Some(seq),
                _ => None,
            })
            .collect();
        let seq = *saves.last().unwrap();
        let answer = core.state_mut().apply(ClientEvent::WritingSaved {
            seq,
            ok: true,
            at: Timestamp(0),
        });
        core.dispatch_all(answer);
        let notices = core.due_notices(Timestamp(10_000_000));
        assert_eq!(notices.len(), 1);
        let notice = &notices[0];
        assert!(!notice.preview.contains("bí mật"));
        assert_eq!(notice.private, hidden);
        assert_eq!(notice.conv_name.is_empty(), hidden);
        assert_eq!(notice.preview.is_empty(), hidden);
    }
}
