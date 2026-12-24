//! A hidden chat is in none of the pickers, the starred messages or the recent searches.

use egui::Ui;
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, ListEvent,
    MessageBody, MsgId, Reactions, State, Timestamp, UserId,
};

const SHOWN: &str = "Shown";
const SECRET: &str = "Secret";

/// A person and a group each, shown and hidden.
fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let chat = |name: &str, group: bool| {
        let kind = if group {
            ConversationKind::Group { member_count: 3 }
        } else {
            ConversationKind::Direct {
                peer: UserId::new(name),
            }
        };
        let label = if group {
            format!("{name} group")
        } else {
            name.to_owned()
        };
        let mut c = Conversation::new(id(name, group), kind, label);
        c.pin_ts = Some(1);
        c
    };
    s.apply(ClientEvent::ConversationsLoaded(vec![
        chat(SHOWN, false),
        chat(SECRET, false),
        chat(SHOWN, true),
        chat(SECRET, true),
        Conversation::new(
            ConvId::new("u:extra"),
            ConversationKind::Direct {
                peer: UserId::new("extra"),
            },
            "Unpinned",
        ),
    ]));
    for group in [false, true] {
        for name in [SHOWN, SECRET] {
            let conv = id(name, group);
            s.apply(ClientEvent::HistoryLoaded {
                conv: conv.clone(),
                messages: vec![IncomingMessage {
                    server_id: MsgId::new("1"),
                    local_id: None,
                    sender: UserId::new(name),
                    ts: Timestamp(1),
                    body: MessageBody::Text(format!("{name} words")),
                    reactions: Reactions::default(),
                }],
                has_older: false,
            });
            let uid = s
                .messages(&conv)
                .unwrap()
                .by_server_id(&MsgId::new("1"))
                .unwrap()
                .uid;
            assert!(s.set_starred(&conv, uid, true, Timestamp(2)));
            s.add_recent_search(&conv);
        }
    }
    s.apply(ClientEvent::List(ListEvent::HiddenSet(vec![
        id(SECRET, false),
        id(SECRET, true),
    ])));
    s
}

fn id(name: &str, group: bool) -> ConvId {
    let kind = if group { 'g' } else { 'u' };
    ConvId::new(format!("{kind}:{name}"))
}

/// Every text `draw` paints.
fn painted(mut draw: impl FnMut(&mut Ui)) -> String {
    fn walk(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 2000.0),
        )),
        ..egui::RawInput::default()
    };
    let mut out = String::new();
    // Twice: a window sizes itself in the first pass and paints in the second.
    for _ in 0..3 {
        out.clear();
        let mut frame = ctx.run_ui(input.clone(), &mut draw);
        frame.textures_delta.clear();
        frame.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    }
    out
}

fn only_shown(what: &str, names: &str) {
    assert!(names.contains(SHOWN), "{what} draws nothing: {names}");
    assert!(
        !names.contains(SECRET),
        "{what} names a hidden chat: {names}"
    );
}

fn row_names(rows: &[crate::picker::PickRow]) -> String {
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    names.join("\n")
}

#[test]
fn recent_searches() {
    let s = state();
    let names: Vec<&str> = crate::recent_panel::known(&s)
        .map(|c| c.name.as_str())
        .collect();
    only_shown("recent", &names.join("\n"));
}

#[test]
fn starred_messages() {
    let s = state();
    let mut list = crate::starred_list::StarredList::default();
    only_shown(
        "starred",
        &painted(|ui| {
            list.show(ui, &s);
        }),
    );
}

#[test]
fn people_and_group_pickers() {
    let s = state();
    let rows = crate::forward_dialog::candidates(&s, "");
    only_shown("forward", &row_names(&rows));
    let invite = crate::group_invite::groups_for(&s, &UserId::new("x"), "");
    only_shown("add to group (invite)", &row_names(&invite));
    let people: Vec<String> = crate::new_group::candidates(&s, "")
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    only_shown("new group", &people.join("\n"));

    let mut picked = Vec::new();
    only_shown(
        "auto reply",
        &painted(|ui| crate::autoreply_ui::picker(ui, &s, &mut picked)),
    );
    let (mut search, mut picked) = (String::new(), Vec::new());
    only_shown(
        "add to group (row menu)",
        &painted(|ui| {
            let peer = UserId::new("x");
            crate::row_dialogs::add_to_group_body(ui, &s, &peer, &mut search, &mut picked);
        }),
    );
    let mut view = crate::privacy_ui::PrivacyView {
        adding: Some("s".into()),
        ..crate::privacy_ui::PrivacyView::default()
    };
    let mut actions = Vec::new();
    only_shown(
        "block",
        &painted(|ui| crate::privacy_ui::add_blocked(ui, &s, &mut view, &mut actions)),
    );
}

#[test]
fn the_pin_limit_names_no_hidden_chat() {
    let s = state();
    let mut dialog = crate::pin_limit::PinLimitDialog::default();
    dialog.open(ConvId::new("u:extra"));
    only_shown(
        "pin limit",
        &painted(|ui| {
            dialog.show(ui.ctx(), &s);
        }),
    );
}
