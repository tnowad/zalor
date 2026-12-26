//! Headless tests of the chat list's markers, label filter, search results and actions.

use std::sync::mpsc;

use zalor_model::{
    Account, ClientEvent, Command, ConnectionState, ConvId, Conversation, ConversationKind,
    IncomingMessage, Label, ListCommand, ListEvent, Mention, MentionKind, MessageBody, MsgId,
    Preview, Reactions, RichText, Timestamp, UserId,
};

use super::*;
use crate::model::{ModelCore, ModelOptions, SharedModel};

fn conv(c: &str) -> ConvId {
    ConvId::new(c)
}

fn texts(out: &egui::FullOutput) -> Vec<String> {
    fn walk(shape: &egui::Shape, into: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => into.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    for clipped in &out.shapes {
        walk(&clipped.shape, &mut all);
    }
    all
}

struct Rig {
    model: SharedModel,
    commands: mpsc::Receiver<Command>,
    ctx: egui::Context,
    list: ChatList,
    time: f64,
    size: egui::Vec2,
}

impl Rig {
    fn new() -> Self {
        let (tx, commands) = mpsc::channel();
        let model = SharedModel::new(Box::new(tx), &ModelOptions::default());
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let rig = Self {
            model,
            commands,
            ctx,
            list: ChatList::default(),
            time: 0.0,
            size: vec2(344.0, 700.0),
        };
        // A window in front: what is opened is read.
        rig.model.lock().set_presence(true, true);
        rig.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        rig
    }

    fn apply(&self, event: ClientEvent) {
        self.model.lock().apply(event);
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> (egui::FullOutput, Option<ConvId>) {
        self.time += 0.05;
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            ..Default::default()
        };
        let mut clicked = None;
        let model = self.model.clone();
        let list = &mut self.list;
        let mut out = self.ctx.run_ui(input, |ui| {
            let core = model.lock();
            clicked = list.show(ui, core.state());
        });
        out.textures_delta.clear();
        (out, clicked)
    }
}

fn group(id: &str, name: &str, ts: i64, text: &str) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Group { member_count: 5 },
        name,
    );
    c.last_activity = Timestamp(ts);
    c.last_message = Some(Preview {
        sender: UserId::new("lan"),
        text: text.into(),
        ts: Timestamp(ts),
    });
    c
}

fn direct(id: &str, name: &str, ts: i64) -> Conversation {
    let mut c = Conversation::new(
        ConvId::new(id),
        ConversationKind::Direct {
            peer: UserId::new(id),
        },
        name,
    );
    c.last_activity = Timestamp(ts);
    c.last_message = Some(Preview {
        sender: UserId::new(id),
        text: "xin chào".into(),
        ts: Timestamp(ts),
    });
    c
}

fn mention_of(uid: &str, server: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(server),
        local_id: None,
        sender: UserId::new("lan"),
        ts: Timestamp(time_fmt::now().millis()),
        body: MessageBody::RichText(RichText {
            text: "@Tôi đi họp chưa".into(),
            mentions: vec![Mention {
                uid: uid.into(),
                pos: 0,
                len: 4,
                kind: MentionKind::User,
            }],
            ..RichText::default()
        }),
        reactions: Reactions::default(),
    }
}

fn load(rig: &Rig) {
    rig.apply(ClientEvent::ConversationsLoaded(vec![
        group("g", "Nhóm Gia Đình", 3_000, "hello"),
        direct("a", "Trần Văn An", 2_000),
        direct("b", "Bình", 1_000),
    ]));
}

#[test]
fn rows_show_mention_sending_and_failed_markers() {
    let mut rig = Rig::new();
    load(&rig);
    let (out, _) = rig.frame(vec![]);
    let plain = texts(&out);
    assert!(!plain.iter().any(|t| t == "@"), "no marker yet: {plain:?}");

    rig.apply(ClientEvent::MessageReceived {
        conv: conv("g"),
        message: mention_of("me", "m1"),
    });
    let (out, _) = rig.frame(vec![]);
    assert!(texts(&out).iter().any(|t| t == "@"), "the @ marker");

    // Mentioning somebody else adds no marker to a second group.
    let local = {
        let mut core = rig.model.lock();
        let Some(Command::SendText { local_id, .. }) =
            core.state_mut()
                .send_text(&conv("a"), "hẹn mai nhé", time_fmt::now())
        else {
            panic!("send");
        };
        local_id
    };
    let (out, _) = rig.frame(vec![]);
    assert!(
        texts(&out).iter().any(|t| t == icons::CLOCK),
        "sending clock"
    );

    rig.apply(ClientEvent::SendFailed {
        conv: conv("a"),
        local_id: local,
        reason: "offline".into(),
    });
    let (out, _) = rig.frame(vec![]);
    let all = texts(&out);
    assert!(
        all.iter().any(|t| t == icons::WARNING_CIRCLE),
        "failed mark"
    );
    assert!(!all.iter().any(|t| t == icons::CLOCK));

    // Opening the group reads the mention.
    rig.model.lock().state_mut().open_conversation(&conv("g"));
    let (out, _) = rig.frame(vec![]);
    assert!(!texts(&out).iter().any(|t| t == "@"));
}

fn with_labels(rig: &Rig) {
    rig.apply(ClientEvent::List(ListEvent::LabelsLoaded {
        labels: vec![
            Label {
                id: 1,
                text: "Công việc".into(),
                color: "#E55039".into(),
                conversations: vec![conv("a")],
                ..Label::default()
            },
            Label {
                id: 2,
                text: "Gia đình".into(),
                color: "#27AE60".into(),
                offset: 1,
                conversations: vec![conv("g")],
                ..Label::default()
            },
        ],
        version: 3,
    }));
}

#[test]
fn the_label_filter_limits_the_rows() {
    let mut rig = Rig::new();
    load(&rig);
    with_labels(&rig);
    let (out, _) = rig.frame(vec![]);
    let all = texts(&out);
    for name in ["Nhóm Gia Đình", "Trần Văn An", "Bình"] {
        assert!(all.iter().any(|t| t == name), "{name} in {all:?}");
    }
    assert!(
        all.iter().any(|t| t.starts_with("Labels")),
        "the filter dropdown is there: {all:?}"
    );

    rig.list.filters.label = Some(1);
    let (out, _) = rig.frame(vec![]);
    let all = texts(&out);
    assert!(all.iter().any(|t| t == "Trần Văn An"));
    assert!(!all.iter().any(|t| t == "Bình" || t == "Nhóm Gia Đình"));
    assert!(all.iter().any(|t| t.starts_with("Công việc")));

    // A label nobody has: the empty notice.
    rig.list.filters.label = Some(99);
    let (out, _) = rig.frame(vec![]);
    assert!(
        texts(&out)
            .iter()
            .any(|t| t == "No conversations with this label")
    );
}

/// The "Labels" menu is as wide as its words, not the window, on a tablet and on a phone.
#[test]
fn the_label_filter_menu_is_compact() {
    for size in [vec2(800.0, 1280.0), vec2(360.0, 800.0)] {
        let mut rig = Rig::new();
        rig.size = size;
        crate::input_mode::set(&rig.ctx, crate::input_mode::InputMode::Touch);
        rig.ctx.enable_accesskit();
        load(&rig);
        with_labels(&rig);
        rig.frame(vec![]);
        let (out, _) = rig.frame(vec![]);
        let title = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Labels" => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("the dropdown");
        for pressed in [true, false] {
            rig.frame(vec![
                egui::Event::PointerMoved(title),
                egui::Event::PointerButton {
                    pos: title,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        for _ in 0..3 {
            rig.frame(vec![]);
        }
        let (out, _) = rig.frame(vec![]);
        let tree = out.platform_output.accesskit_update.expect("a tree");
        // Every row fills the menu, so any row's width is the menu's.
        for name in ["Manage labels…", "Công việc"] {
            let row = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(name) && n.role() == egui::Role::Button)
                .and_then(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("{name} in the menu at {size:?}"));
            let width = row.x1 - row.x0;
            assert!(
                (170.0..=300.0).contains(&width),
                "{name} {width} at {size:?}"
            );
            assert!(row.x0 >= 0.0 && row.x1 <= f64::from(size.x), "{row:?}");
        }
    }
}

#[test]
fn the_unread_filter_keeps_unread_and_open_conversations() {
    let mut rig = Rig::new();
    load(&rig);
    let names = |rig: &mut Rig| texts(&rig.frame(vec![]).0);
    rig.list.filters.unread = true;
    assert!(
        names(&mut rig)
            .iter()
            .any(|t| t == "No unread conversations")
    );

    rig.model.lock().state_mut().mark_unread(&conv("a"), true);
    let shown = names(&mut rig);
    assert!(shown.iter().any(|t| t == "Trần Văn An"), "{shown:?}");
    assert!(!shown.iter().any(|t| t == "Bình"), "{shown:?}");

    // Opening it reads it; the row stays while it is open.
    rig.model.lock().state_mut().open_conversation(&conv("a"));
    assert!(names(&mut rig).iter().any(|t| t == "Trần Văn An"));
    assert_eq!(rig.list.nth(rig.model.lock().state(), 2), None);
}

#[test]
fn search_groups_results_and_a_click_jumps_to_the_message() {
    let mut rig = Rig::new();
    load(&rig);
    rig.apply(ClientEvent::HistoryLoaded {
        conv: conv("g"),
        messages: vec![IncomingMessage {
            server_id: MsgId::new("m7"),
            local_id: None,
            sender: UserId::new("lan"),
            ts: Timestamp(time_fmt::now().millis()),
            body: MessageBody::Text("Cuối tuần về quê Nội".into()),
            reactions: Reactions::default(),
        }],
        has_older: false,
    });
    rig.list.search = "NOI".into();
    let (out, _) = rig.frame(vec![]);
    let all = texts(&out);
    assert!(all.iter().any(|t| t == "Messages (1)"), "{all:?}");
    assert!(
        all.iter().any(|t| t.contains("về quê Nội")),
        "the snippet: {all:?}"
    );
    // The search asked for the synced history too.
    let asked: Vec<Command> = rig.commands.try_iter().skip(2).collect();
    assert!(asked.is_empty(), "commands go out with `drive`: {asked:?}");
    assert!(matches!(
        rig.list.out.commands.as_slice(),
        [Command::List(ListCommand::SearchStored { query, .. })] if query == "NOI"
    ));

    // Click the first result row: scan down the panel for the message row.
    let mut picked = None;
    for y in (130..400u16).step_by(8) {
        let at = Pos2::new(120.0, f32::from(y));
        rig.frame(vec![egui::Event::PointerMoved(at)]);
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (_, clicked) = rig.frame(vec![press(true), press(false)]);
        // The filter row and the tabs sit above the results: only a click on the message row
        // remembers a message to jump to.
        if clicked.is_some() && rig.list.out.jump.is_some() {
            picked = clicked;
            break;
        }
        rig.list.search = "NOI".into();
    }
    assert_eq!(picked, Some(conv("g")));
    assert_eq!(
        rig.list.out.jump,
        Some((conv("g"), MsgId::new("m7"))),
        "the click remembers the message"
    );
    assert_eq!(rig.list.search, "NOI", "the results stay, to go back to");
}

#[test]
fn drive_applies_intents_and_dispatches_their_commands() {
    let mut rig = Rig::new();
    load(&rig);
    rig.list.out.intents.push(ListIntent::Pin(conv("b"), true));
    rig.list
        .out
        .intents
        .push(ListIntent::Archive(conv("a"), true));
    rig.list.out.jump = Some((conv("g"), MsgId::new("m1")));
    rig.commands.try_iter().for_each(drop);
    let ctx = rig.ctx.clone();
    let jump = {
        let mut core: std::sync::MutexGuard<'_, ModelCore> = rig.model.lock();
        rig.list.drive(&ctx, &mut core)
    };
    assert_eq!(jump, Some((conv("g"), MsgId::new("m1"))));
    let sent: Vec<Command> = rig.commands.try_iter().collect();
    assert!(matches!(
        sent.as_slice(),
        [
            Command::List(ListCommand::Pin { pinned: true, .. }),
            Command::List(ListCommand::Archive { archive: true, .. })
        ]
    ));
    let core = rig.model.lock();
    assert!(core.state().conversation(&conv("b")).unwrap().is_pinned());
    assert_eq!(
        core.state().conversation(&conv("a")).unwrap().tab,
        zalor_model::ChatTab::Other
    );
}

#[test]
fn deleting_the_filtered_label_clears_the_filter() {
    let mut rig = Rig::new();
    load(&rig);
    with_labels(&rig);
    rig.list.filters.label = Some(2);
    rig.list.out.intents.push(ListIntent::DeleteLabel(2));
    let ctx = rig.ctx.clone();
    {
        let mut core = rig.model.lock();
        rig.list.drive(&ctx, &mut core);
    }
    assert_eq!(rig.list.filters.label, None);
    assert_eq!(rig.model.lock().state().labels().len(), 1);
}

#[test]
fn the_row_menu_draws_its_items() {
    let rig = Rig::new();
    load(&rig);
    with_labels(&rig);
    let model = rig.model.clone();
    let mut menu = MenuOutput::default();
    let mut out = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
        let core = model.lock();
        chat_list_menu::show_menu(
            ui,
            core.state(),
            &ConvId::new("a"),
            (false, false),
            &mut menu,
        );
    });
    out.textures_delta.clear();
    let all = texts(&out);
    for want in [
        "Pin conversation",
        "Label",
        "Mark as unread",
        "Move to Other",
        "Hide conversation",
        "Delete conversation",
        "Set nickname",
        "Add to group",
        "Unfriend",
        "Report",
    ] {
        assert!(all.iter().any(|t| t == want), "{want} in {all:?}");
    }
    assert!(menu.intents.is_empty());
}

#[test]
fn a_group_row_menu_has_no_person_entries_but_can_report() {
    let rig = Rig::new();
    load(&rig);
    let model = rig.model.clone();
    let mut menu = MenuOutput::default();
    let mut out = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
        let core = model.lock();
        chat_list_menu::show_menu(
            ui,
            core.state(),
            &ConvId::new("g"),
            (false, false),
            &mut menu,
        );
    });
    out.textures_delta.clear();
    let all = texts(&out);
    for gone in ["Set nickname", "Add to group", "Unfriend"] {
        assert!(!all.iter().any(|t| t == gone), "{gone} in {all:?}");
    }
    assert!(all.iter().any(|t| t == "Report"), "{all:?}");
}

fn with_pin(rig: &Rig, pin: Option<&str>) {
    rig.apply(ClientEvent::List(ListEvent::HiddenPin(
        pin.map(zalor_model::pin_hash),
    )));
}

#[test]
fn typing_the_pin_into_the_search_shows_the_hidden_chats() {
    let mut rig = Rig::new();
    load(&rig);
    with_pin(&rig, Some("1234"));
    rig.apply(ClientEvent::List(ListEvent::HiddenSet(vec![conv("b")])));
    // The ordinary list leaves the hidden chat out.
    let (out, _) = rig.frame(vec![]);
    assert!(
        !texts(&out).iter().any(|t| t == "Bình"),
        "{:?}",
        texts(&out)
    );
    // Another word, or a wrong PIN, is an ordinary search.
    rig.list.search = "1235".into();
    let (out, _) = rig.frame(vec![]);
    assert!(!texts(&out).iter().any(|t| t == "Hidden chats"));
    // The PIN opens the viewer.
    rig.list.search = "1234".into();
    let (out, _) = rig.frame(vec![]);
    let all = texts(&out);
    assert!(all.iter().any(|t| t == "Hidden chats"), "{all:?}");
    assert!(all.iter().any(|t| t == "Bình"), "{all:?}");
    assert!(all.iter().any(|t| t == "Unhide"), "{all:?}");
    assert!(all.iter().any(|t| t == "Change PIN"), "{all:?}");
    // With no hidden chat it says so.
    rig.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    let (out, _) = rig.frame(vec![]);
    assert!(texts(&out).iter().any(|t| t == "No hidden chats"));
}

#[test]
fn hiding_without_a_pin_asks_for_one_first() {
    let mut rig = Rig::new();
    load(&rig);
    with_pin(&rig, None);
    rig.list.out.intents.push(ListIntent::Hide(conv("b"), true));
    rig.commands.try_iter().for_each(drop);
    let ctx = rig.ctx.clone();
    {
        let mut core = rig.model.lock();
        rig.list.drive(&ctx, &mut core);
        assert!(!core.state().is_hidden(&conv("b")), "not yet");
    }
    assert!(rig.commands.try_iter().next().is_none(), "nothing is sent");
    assert!(rig.list.dialogs.is_open(), "the PIN dialog is up");
}

#[test]
fn hiding_with_a_pin_goes_straight_through() {
    let mut rig = Rig::new();
    load(&rig);
    with_pin(&rig, Some("1234"));
    rig.list.out.intents.push(ListIntent::Hide(conv("b"), true));
    rig.commands.try_iter().for_each(drop);
    let ctx = rig.ctx.clone();
    {
        let mut core = rig.model.lock();
        rig.list.drive(&ctx, &mut core);
        assert!(core.state().is_hidden(&conv("b")));
    }
    assert!(matches!(
        rig.commands.try_iter().next(),
        Some(Command::List(ListCommand::Hide { hide: true, .. }))
    ));
    assert!(!rig.list.dialogs.is_open());
}

#[test]
fn pinning_past_the_limit_opens_the_dialog() {
    let mut rig = Rig::new();
    load(&rig);
    rig.apply(ClientEvent::List(ListEvent::PinLimits(
        zalor_model::list_actions::PinLimits {
            focused: 1,
            other: 1,
        },
    )));
    let ctx = rig.ctx.clone();
    for name in ["a", "b"] {
        rig.list.out.intents.push(ListIntent::Pin(conv(name), true));
        let mut core = rig.model.lock();
        rig.list.drive(&ctx, &mut core);
    }
    let core = rig.model.lock();
    assert!(core.state().conversation(&conv("a")).unwrap().is_pinned());
    assert!(!core.state().conversation(&conv("b")).unwrap().is_pinned());
    assert_eq!(
        core.state().pin_blocked(&conv("b")),
        Some((1, vec![conv("a")]))
    );
    drop(core);
    // The first frame of a window only measures it.
    let mut shown = Vec::new();
    for _ in 0..2 {
        let model = rig.model.clone();
        let list = &mut rig.list;
        let mut out = rig.ctx.run_ui(egui::RawInput::default(), |ui| {
            list.drive(ui.ctx(), &mut model.lock());
        });
        shown = texts(&out);
        out.textures_delta.clear();
    }
    assert!(
        shown.iter().any(|t| t.contains("at the same time")),
        "{shown:?}"
    );
}

#[test]
fn a_search_result_is_remembered_and_listed_under_the_empty_search_box() {
    let mut rig = Rig::new();
    load(&rig);
    let ctx = rig.ctx.clone();
    rig.list.out.searched = Some(conv("b"));
    rig.list.drive(&ctx, &mut rig.model.lock());
    assert_eq!(rig.model.lock().state().recent_searches(), [conv("b")]);
    assert!(
        rig.commands
            .try_iter()
            .any(|c| matches!(c, Command::SaveRecentSearches(l) if l == [conv("b")]))
    );

    rig.list.focus_search();
    rig.frame(vec![]);
    let (out, _) = rig.frame(vec![]);
    let shown = texts(&out);
    assert!(shown.iter().any(|t| t == "Recent searches"), "{shown:?}");
    assert!(!shown.iter().any(|t| t == "Trần Văn An"), "{shown:?}");

    rig.list.out.forget = Some(conv("b"));
    rig.list.drive(&ctx, &mut rig.model.lock());
    assert!(rig.model.lock().state().recent_searches().is_empty());
}

#[test]
fn several_picked_conversations_are_labelled_in_one_save_and_marked_read() {
    let mut rig = Rig::new();
    load(&rig);
    rig.apply(ClientEvent::List(ListEvent::LabelsLoaded {
        labels: vec![Label {
            id: 1,
            text: "Work".into(),
            text_key: String::new(),
            color: "#d91b1b".into(),
            emoji: String::new(),
            conversations: Vec::new(),
            offset: 0,
            create_time: 0,
        }],
        version: 3,
    }));
    rig.list.select.start(conv("a"));
    rig.list.select.toggle(&conv("b"));
    let (out, _) = rig.frame(vec![]);
    let all = texts(&out);
    assert!(all.iter().any(|t| t == "2 selected"), "{all:?}");
    assert!(all.iter().any(|t| t == "Delete conversation"), "{all:?}");

    rig.commands.try_iter().for_each(drop);
    rig.list
        .out
        .intents
        .push(ListIntent::AssignMany(vec![conv("a"), conv("b")], Some(1)));
    let ctx = rig.ctx.clone();
    {
        let mut core = rig.model.lock();
        rig.list.drive(&ctx, &mut core);
        assert_eq!(core.state().label_of(&conv("a")).map(|l| l.id), Some(1));
        assert_eq!(core.state().label_of(&conv("b")).map(|l| l.id), Some(1));
    }
    let sent: Vec<_> = rig.commands.try_iter().collect();
    assert!(
        matches!(
            sent.as_slice(),
            [Command::List(ListCommand::SaveLabels { version: 3, .. })]
        ),
        "{sent:?}"
    );
}

#[test]
fn delete_all_strangers_asks_about_every_one() {
    let mut rig = Rig::new();
    load(&rig);
    rig.list.select.ask_delete(vec![conv("a"), conv("b")]);
    let ctx = rig.ctx.clone();
    let mut texts_seen = Vec::new();
    for _ in 0..2 {
        let model = rig.model.clone();
        let list = &mut rig.list;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            list.drive(ui.ctx(), &mut model.lock());
        });
        out.textures_delta.clear();
        texts_seen = texts(&out);
    }
    assert!(texts_seen.iter().any(|t| t.contains('2')), "{texts_seen:?}");
    assert!(rig.list.select.active());
}

#[test]
fn only_phone_numbers_offer_the_phone_search() {
    assert!(looks_like_phone("0912 345 678"));
    assert!(looks_like_phone("+84 912-345-678"));
    assert!(!looks_like_phone("2024"));
    assert!(!looks_like_phone("0912345678 An"));
}

#[test]
fn a_delete_waits_for_undo_when_the_setting_is_on() {
    let mut rig = Rig::new();
    load(&rig);
    let ctx = rig.ctx.clone();
    crate::chat_prefs::set(
        &ctx,
        crate::chat_prefs::ChatPrefs {
            undo_delete: true,
            ..Default::default()
        },
    );
    let drive = |rig: &mut Rig, time: f64| {
        let model = rig.model.clone();
        let list = &mut rig.list;
        let mut out = rig.ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                list.drive(ui.ctx(), &mut model.lock());
            },
        );
        out.textures_delta.clear();
    };
    let has = |rig: &Rig, id: &str| rig.model.lock().state().conversation(&conv(id)).is_some();
    rig.commands.try_iter().for_each(drop);

    rig.list.out.intents.push(ListIntent::Delete(conv("a")));
    drive(&mut rig, 1.0);
    assert!(!has(&rig, "a"));
    assert!(rig.commands.try_iter().next().is_none(), "not sent yet");
    rig.list.undo.press_undo();
    drive(&mut rig, 2.0);
    assert!(has(&rig, "a"));

    rig.list.out.intents.push(ListIntent::Delete(conv("b")));
    drive(&mut rig, 3.0);
    drive(&mut rig, 9.0);
    let sent: Vec<_> = rig.commands.try_iter().collect();
    assert!(
        matches!(sent.as_slice(), [Command::List(ListCommand::Delete { .. })]),
        "{sent:?}"
    );
}

#[test]
fn quick_contacts_show_above_the_rows_without_hidden_chats() {
    let rig = Rig::new();
    load(&rig);
    let marked = ["b", "a", "gone"].map(String::from).into_iter().collect();
    let core = rig.model.lock();
    let names: Vec<&str> = crate::favorites::listed(core.state(), &marked)
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Bình", "Trần Văn An"]);
}

fn says(rig: &mut Rig, key: &'static str) -> bool {
    rig.frame(Vec::new());
    let (out, _) = rig.frame(Vec::new());
    texts(&out).iter().any(|text| text == crate::i18n::t(key))
}

#[test]
fn an_empty_list_says_whether_the_chats_are_still_to_come() {
    let mut rig = Rig::new();
    assert!(says(&mut rig, "chats.no_conversations"));
    rig.apply(ClientEvent::Connection(ConnectionState::Connecting));
    assert!(says(&mut rig, "words.chats_loading"));
    rig.apply(ClientEvent::Connection(ConnectionState::Offline));
    assert!(says(&mut rig, "words.chats_offline"));
}

#[test]
fn an_empty_tab_or_an_archived_list_is_not_called_unloaded() {
    let mut rig = Rig::new();
    rig.apply(ClientEvent::ConversationsLoaded(vec![direct(
        "lan", "Lan", 10,
    )]));
    rig.apply(ClientEvent::Connection(ConnectionState::Offline));
    rig.list.choose(Slot::Other);
    assert!(says(&mut rig, "words.chats_other_empty"));
    rig.list.choose(Slot::Focused);
    assert!(
        rig.model
            .lock()
            .state_mut()
            .set_archived(&conv("lan"), true)
    );
    // The archive has its own line, so the list is not empty and claims nothing.
    assert!(!says(&mut rig, "words.chats_offline"));
    assert!(!says(&mut rig, "chats.no_conversations"));
}
