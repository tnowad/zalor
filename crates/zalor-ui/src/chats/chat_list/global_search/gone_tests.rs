//! Results on screen lose what goes: recalled, deleted, disappeared, cleared, hidden.

use zalor_model::list_actions::{ListEvent, SearchScope, StoredHit};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
    MsgId, Reactions, State, Timestamp, UserId,
};

use crate::chat_list::ChatList;

const WORDS: &str = "secretword";

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("g"),
        ConversationKind::Group { member_count: 3 },
        "Nhóm",
    )]));
    s
}

/// What the history on disk answers with: a message no window holds.
fn found(s: &mut State, expires: i64) {
    s.apply(ClientEvent::List(ListEvent::StoredHits {
        query: WORDS.into(),
        hits: vec![StoredHit {
            conv: ConvId::new("g"),
            expires,
            message: IncomingMessage {
                server_id: MsgId::new("7"),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(5_000),
                body: MessageBody::Text(format!("the {WORDS} itself")),
                reactions: Reactions::default(),
            },
        }],
        scope: SearchScope::default(),
    }));
}

struct Screen {
    ctx: egui::Context,
    list: ChatList,
    time: f64,
}

impl Screen {
    fn new() -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let list = ChatList {
            search: WORDS.to_owned(),
            ..ChatList::default()
        };
        Self {
            ctx,
            list,
            time: 0.0,
        }
    }

    /// The words on screen after a few frames, a tenth of a second in all.
    fn draw(&mut self, s: &State) -> String {
        fn walk(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => out.push_str(t.galley.text()),
                egui::Shape::Vec(all) => all.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut shown = String::new();
        for _ in 0..4 {
            self.time += 0.025;
            let input = egui::RawInput {
                time: Some(self.time),
                ..Default::default()
            };
            let mut out = self.ctx.run_ui(input, |ui| {
                self.list.show(ui, s);
            });
            out.textures_delta.clear();
            shown.clear();
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut shown));
        }
        shown
    }
}

fn gone_after(name: &str, event: impl FnOnce(&mut State)) {
    let mut s = state();
    found(&mut s, 0);
    let mut screen = Screen::new();
    assert!(screen.draw(&s).contains("itself"), "{name}");
    event(&mut s);
    let shown = screen.draw(&s);
    assert!(!shown.contains("itself"), "{name}: {shown}");
    assert!(
        !screen.list.step_result(1, &s),
        "{name}: nothing to step to"
    );
    // A late answer made before it went does not bring it back.
    found(&mut s, 0);
    assert!(!screen.draw(&s).contains("itself"), "{name}: again");
}

#[test]
fn a_deleted_message_leaves_open_results() {
    gone_after("deleted", |s| {
        s.apply(ClientEvent::MessageDeleted {
            conv: ConvId::new("g"),
            msg: MsgId::new("7"),
        });
    });
}

#[test]
fn a_recalled_message_leaves_open_results() {
    gone_after("recalled", |s| {
        s.apply(ClientEvent::MessageRecalled {
            conv: ConvId::new("g"),
            msg: MsgId::new("7"),
        });
    });
}

#[test]
fn a_deleted_chat_leaves_open_results() {
    gone_after("chat deleted", |s| {
        let _ = s.delete_conversation(&ConvId::new("g"));
    });
}

#[test]
fn a_cleared_history_leaves_open_results() {
    gone_after("history deleted", |s| s.forget_found(Timestamp(9_000)));
}

#[test]
fn a_chat_hidden_meanwhile_leaves_open_results() {
    let mut s = state();
    found(&mut s, 0);
    let mut screen = Screen::new();
    assert!(screen.draw(&s).contains("itself"));
    s.apply(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
        "g",
    )])));
    // Before the list is drawn again, as on a single pane with another chat open.
    assert!(!screen.list.step_result(1, &s));
    assert!(!screen.draw(&s).contains("itself"));
}

#[test]
fn a_disappeared_message_leaves_open_results() {
    let mut s = state();
    found(&mut s, 60_000);
    let mut screen = Screen::new();
    assert!(screen.draw(&s).contains("itself"));
    assert_eq!(s.next_vanish_ms(), Some(60_000));
    let _ = s.sweep_vanished(59_999);
    assert!(screen.draw(&s).contains("itself"));
    let _ = s.sweep_vanished(60_000);
    assert!(!screen.draw(&s).contains("itself"));
    assert_eq!(s.next_vanish_ms(), None);
}

/// Closing the results forgets what was asked, so that they are asked anew.
#[test]
fn closed_results_are_asked_again() {
    let mut s = state();
    found(&mut s, 0);
    let mut screen = Screen::new();
    screen.draw(&s);
    screen.list.search.clear();
    screen.draw(&s);
    assert!(screen.list.stored_for.is_none() && screen.list.cached.is_none());
}
