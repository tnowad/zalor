use super::*;
use crate::contacts::{BlockedUser, ContactsCommand, ContactsEvent};
use crate::group_admin::AdminEvent;
use crate::{Account, ClientEvent, Conversation, IncomingMessage};

/// The client's side of it: the disk and the server's block list.
struct World {
    disk: WritingData,
    disk_works: bool,
    blocked: Vec<&'static str>,
    sent: Vec<Command>,
}

impl World {
    fn new() -> Self {
        Self {
            disk: WritingData::default(),
            disk_works: true,
            blocked: Vec::new(),
            sent: Vec::new(),
        }
    }

    /// Answers one command; returns what follows from it.
    fn answer(&mut self, s: &mut State, command: Command) -> Vec<Command> {
        match command {
            Command::SaveWriting { data, seq } => {
                if self.disk_works {
                    self.disk = *data;
                }
                s.apply(ClientEvent::WritingSaved {
                    seq,
                    ok: self.disk_works,
                    at: Timestamp(1_000),
                })
            }
            Command::Contacts(ContactsCommand::LoadBlocked) => {
                let list = self.blocked.iter().map(|u| BlockedUser {
                    user: UserId::new(*u),
                    name: (*u).to_owned(),
                    avatar_url: None,
                });
                s.apply(ClientEvent::Contacts(ContactsEvent::BlockedLoaded(
                    list.collect(),
                )))
            }
            send => {
                self.sent.push(send);
                Vec::new()
            }
        }
    }

    fn run(&mut self, s: &mut State, mut commands: Vec<Command>) {
        while !commands.is_empty() {
            let command = commands.remove(0);
            let more = self.answer(s, command);
            commands.extend(more);
        }
    }

    fn tick(&mut self, s: &mut State, now: i64) {
        let commands = s.run_planned(Timestamp(now));
        self.run(s, commands);
    }

    fn now(&mut self, s: &mut State, id: u64) {
        let commands = s.writing_op(WritingOp::SendPlanNow(id), Timestamp(1_000));
        self.run(s, commands);
    }
}

fn a() -> ConvId {
    crate::direct_conv_id(&UserId::new("a"))
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("1"),
        display_name: "Me".into(),
        avatar_url: None,
        phone: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![
        Conversation::new(
            a(),
            ConversationKind::Direct {
                peer: UserId::new("a"),
            },
            "An",
        ),
        Conversation::new(
            ConvId::new("g:7"),
            ConversationKind::Group { member_count: 3 },
            "Team",
        ),
    ]));
    s.apply(ClientEvent::Connection(ConnectionState::Online));
    s.apply(ClientEvent::WritingLoaded(Box::default()));
    s
}

fn quote() -> Quote {
    Quote {
        msg: MsgId::new("55"),
        cli_msg_id: 0,
        owner: UserId::new("a"),
        ts: Timestamp(1),
        msg_type: 1,
        text: "hi".into(),
        preview: "hi".into(),
        partial: None,
    }
}

fn plan_in(s: &mut State, w: &mut World, conv: ConvId, quote: Option<Quote>) -> u64 {
    let commands = s.writing_op(
        WritingOp::Plan {
            conv,
            text: RichText::plain("chào"),
            quote,
            at: 1_000,
        },
        Timestamp(0),
    );
    w.run(s, commands);
    s.writing().planned.last().unwrap().id
}

fn plan(s: &mut State, w: &mut World) -> u64 {
    plan_in(s, w, a(), None)
}

fn states(s: &State) -> Vec<PlanState> {
    s.writing().planned.iter().map(|p| p.state).collect()
}

#[test]
fn goes_once_only_after_the_disk_and_the_block_list_answered() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    assert!(s.run_planned(Timestamp(999)).is_empty());
    let mut commands = s.run_planned(Timestamp(1_000));
    assert!(matches!(
        commands[..],
        [
            Command::SaveWriting { .. },
            Command::Contacts(ContactsCommand::LoadBlocked)
        ]
    ));
    assert!(s.run_planned(Timestamp(1_000)).is_empty());
    let block_list = commands.pop().unwrap();
    assert!(w.answer(&mut s, commands.pop().unwrap()).is_empty());
    assert_eq!(w.disk.planned[0].state, PlanState::Going);
    let after = w.answer(&mut s, block_list);
    assert!(matches!(
        after[..],
        [Command::SaveWriting { .. }, Command::SendText { .. }]
    ));
    w.run(&mut s, after);
    w.tick(&mut s, 1_001);
    assert_eq!(w.sent.len(), 1);
    assert!(w.disk.planned.is_empty());
}

#[test]
fn a_late_one_waits_for_the_person() {
    let mut s = state();
    let mut w = World::new();
    let id = plan(&mut s, &mut w);
    w.tick(&mut s, 1_001 + LATE_MS);
    assert_eq!(states(&s), [PlanState::Missed]);
    w.now(&mut s, id);
    assert_eq!(w.sent.len(), 1);
}

#[test]
fn offline_it_waits_and_goes_when_back() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    s.apply(ClientEvent::Connection(ConnectionState::Offline));
    w.tick(&mut s, 5_000);
    assert_eq!(states(&s), [PlanState::Waiting]);
    s.apply(ClientEvent::Connection(ConnectionState::Online));
    w.tick(&mut s, 6_000);
    assert_eq!(w.sent.len(), 1);
}

/// Each with no stop having arrived: the check right before the send has to find it.
#[test]
fn what_changed_is_found_right_before_the_send() {
    type Change = fn(&mut State, &mut World);
    let cases: [(ConvId, Change, PlanState); 8] = [
        (a(), |_, w| w.blocked = vec!["a"], PlanState::CannotSend),
        (
            ConvId::new("g:7"),
            |s, _| {
                s.group_admin.entry(&ConvId::new("g:7")).removed = true;
            },
            PlanState::CannotSend,
        ),
        (
            a(),
            |s, _| s.writing.data.planned[0].conv = ConvId::new("u:deleted"),
            PlanState::CannotSend,
        ),
        (
            a(),
            |s, _| s.writing.data.planned[0].account = "2".into(),
            PlanState::CannotSend,
        ),
        (
            a(),
            |s, _| s.writing.data.planned[0].ttl = 86_400_000,
            PlanState::TimerChanged,
        ),
        (
            a(),
            |s, _| s.writing.data.planned[0].quote = Some(quote()),
            PlanState::QuoteUnknown,
        ),
        (
            a(),
            |s, _| {
                s.writing.data.planned[0].quote = Some(quote());
                s.recalled_early.push_back((a(), MsgId::new("55")));
            },
            PlanState::QuoteRecalled,
        ),
        (
            a(),
            |s, _| s.writing.data.planned[0].conv = ConvId::new("a"),
            PlanState::CannotSend,
        ),
    ];
    for (n, (conv, change, expected)) in cases.into_iter().enumerate() {
        let mut s = state();
        let mut w = World::new();
        plan_in(&mut s, &mut w, conv, None);
        change(&mut s, &mut w);
        w.tick(&mut s, 1_000);
        assert_eq!(states(&s), [expected], "case {n}");
        assert!(w.sent.is_empty(), "case {n}");
    }
}

#[test]
fn a_reply_goes_with_its_quote_only_while_the_message_is_there() {
    let mut s = state();
    let mut w = World::new();
    s.apply(ClientEvent::MessageReceived {
        conv: a(),
        message: IncomingMessage {
            server_id: MsgId::new("55"),
            local_id: None,
            sender: UserId::new("a"),
            ts: Timestamp(1),
            body: MessageBody::Text("hi".into()),
            reactions: crate::Reactions::default(),
        },
    });
    plan_in(&mut s, &mut w, a(), Some(quote()));
    w.tick(&mut s, 1_000);
    assert!(matches!(
        w.sent[..],
        [Command::SendRich { quote: Some(_), .. }]
    ));

    // Not found: the person decides, and it goes without the reply.
    let mut s = state();
    let mut w = World::new();
    let id = plan_in(&mut s, &mut w, a(), Some(quote()));
    w.tick(&mut s, 1_000);
    assert!(w.sent.is_empty());
    w.now(&mut s, id);
    assert!(matches!(w.sent[..], [Command::SendText { .. }]));
}

#[test]
fn a_block_that_cannot_be_checked_holds_it() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    let mut commands = s.run_planned(Timestamp(1_000));
    commands.pop();
    w.run(&mut s, commands);
    let after = s.apply(ClientEvent::Contacts(ContactsEvent::BlockedFailed));
    w.run(&mut s, after);
    assert_eq!(states(&s), [PlanState::Unchecked]);
    assert!(w.sent.is_empty());
}

#[test]
fn an_encrypted_message_never_goes_plain() {
    let mut s = state();
    let mut w = World::new();
    let id = plan(&mut s, &mut w);
    s.writing.data.planned[0].encrypted = true;
    // Whether the chat is encrypted is not known yet: it waits.
    assert!(s.run_planned(Timestamp(1_000)).is_empty());
    w.now(&mut s, id);
    assert_eq!(states(&s), [PlanState::NoLongerEncrypted]);
    assert!(w.sent.is_empty());
}

#[test]
fn blocking_stops_it_and_the_stop_is_on_disk_at_once() {
    // Through the person's own intent: the chat of a person is `u:<uid>`.
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    s.block_user(&UserId::new("a")).unwrap();
    assert!(!s.writing_on_disk(), "not yet to be shown as stopped");
    let commands = s.writing_flush().into_iter().collect();
    w.run(&mut s, commands);
    assert_eq!(w.disk.planned[0].state, PlanState::CannotSend);
    assert!(s.writing_on_disk());

    // A block made on another device: the event brings its own save.
    for event in [
        ContactsEvent::BlockChanged {
            user: UserId::new("a"),
            blocked: true,
            who: None,
        },
        ContactsEvent::BlockedLoaded(vec![BlockedUser {
            user: UserId::new("a"),
            name: "An".into(),
            avatar_url: None,
        }]),
    ] {
        let mut s = state();
        let mut w = World::new();
        plan(&mut s, &mut w);
        let commands = s.apply(ClientEvent::Contacts(event));
        w.run(&mut s, commands);
        assert_eq!(w.disk.planned[0].state, PlanState::CannotSend);
    }
}

#[test]
fn a_recall_and_a_deleted_chat_are_saved_and_survive_a_restart() {
    let mut s = state();
    let mut w = World::new();
    plan_in(&mut s, &mut w, a(), Some(quote()));
    let commands = s.apply(ClientEvent::MessageRecalled {
        conv: a(),
        msg: MsgId::new("55"),
    });
    w.run(&mut s, commands);
    assert_eq!(w.disk.planned[0].state, PlanState::QuoteRecalled);
    assert!(w.disk.planned[0].quote.is_none());

    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    s.delete_conversation(&a());
    w.tick(&mut s, 10);
    assert_eq!(w.disk.planned[0].state, PlanState::CannotSend);
    let mut again = state();
    again.apply(ClientEvent::WritingLoaded(Box::new(w.disk.clone())));
    w.tick(&mut again, 1_000);
    assert!(w.sent.is_empty());
}

#[test]
fn nothing_planned_goes_while_saving_fails_and_it_is_said() {
    let mut s = state();
    let mut w = World::new();
    let id = plan(&mut s, &mut w);
    w.disk_works = false;
    w.tick(&mut s, 1_000);
    assert_eq!(states(&s), [PlanState::NotSaved]);
    assert!(s.writing_failed());
    assert!(s.last_error().is_some());
    w.now(&mut s, id);
    assert!(w.sent.is_empty(), "not even by hand");
    // Tried again later; once it works the person can send it.
    w.disk_works = true;
    w.tick(&mut s, 1_000 + RETRY_MS);
    assert!(!s.writing_failed());
    w.now(&mut s, id);
    assert_eq!(w.sent.len(), 1);
}

#[test]
fn one_found_going_at_a_start_is_asked_about() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    let mut commands = s.run_planned(Timestamp(1_000));
    commands.pop();
    w.run(&mut s, commands);
    let mut again = state();
    again.apply(ClientEvent::WritingLoaded(Box::new(w.disk.clone())));
    w.tick(&mut again, 1_001);
    assert_eq!(states(&again), [PlanState::Unsure]);
    assert!(w.sent.is_empty());
}

#[test]
fn cancelled_while_it_is_saved_it_does_not_go() {
    let mut s = state();
    let mut w = World::new();
    let id = plan(&mut s, &mut w);
    let going = s.run_planned(Timestamp(1_000));
    let commands = s.writing_op(WritingOp::CancelPlan(id), Timestamp(1_000));
    w.run(&mut s, going);
    w.run(&mut s, commands);
    assert!(w.sent.is_empty() && w.disk.planned.is_empty());
}

#[test]
fn deleting_the_history_takes_planned_texts_and_versions() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    let commands = s.writing_op(
        WritingOp::KeepVersion {
            conv: a(),
            text: RichText::plain("nháp"),
        },
        Timestamp(1),
    );
    w.run(&mut s, commands);
    let commands = s.writing_op(WritingOp::ForgetHistory, Timestamp(2));
    w.run(&mut s, commands);
    assert!(w.disk.planned.is_empty() && w.disk.versions.is_empty());
}

#[test]
fn nothing_is_kept_or_sent_signed_out() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.writing().planned.is_empty());
    assert!(s.run_planned(Timestamp(1_000)).is_empty());
}

#[test]
fn quick_messages_and_versions_are_bounded() {
    let mut s = state();
    for (keyword, text) in [("Chào", "1"), ("chao", "2"), ("!!", "3"), ("x", " ")] {
        s.writing_op(
            WritingOp::PutQuick(LocalQuick {
                keyword: keyword.into(),
                text: text.into(),
                ..LocalQuick::default()
            }),
            Timestamp(0),
        );
    }
    let quick = &s.writing().quick;
    assert_eq!(quick.len(), 1);
    assert_eq!(
        (quick[0].keyword.as_str(), quick[0].text.as_str()),
        ("chao", "2")
    );
    for n in 0..30 {
        s.writing_op(
            WritingOp::KeepVersion {
                conv: a(),
                text: RichText::plain(format!("v{n}")),
            },
            Timestamp(n),
        );
    }
    assert_eq!(s.writing().versions.len(), MAX_VERSIONS_PER_CHAT);
}

#[test]
fn leaving_the_group_stops_it_for_good() {
    for removed in [false, true] {
        let mut s = state();
        let mut w = World::new();
        let g = ConvId::new("g:7");
        plan_in(&mut s, &mut w, g.clone(), None);
        let event = if removed {
            AdminEvent::MembersRemoved {
                conv: g,
                users: vec![UserId::new("1")],
                blocked: false,
            }
        } else {
            AdminEvent::Disbanded { conv: g }
        };
        let commands = s.apply(ClientEvent::GroupAdmin(event));
        w.run(&mut s, commands);
        // At once, not only when its time comes: being let in again must not send it.
        assert_eq!(states(&s), [PlanState::CannotSend], "removed: {removed}");
        assert!(w.sent.is_empty());
    }
}

#[test]
fn a_held_one_is_told_of_once_and_after_it_is_saved() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    let commands = s.run_planned(Timestamp(1_001 + LATE_MS));
    assert!(s.take_held_planned().is_empty(), "not on disk yet");
    w.run(&mut s, commands);
    let held = s.take_held_planned();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].state, PlanState::Missed);
    let commands = s.writing_flush().into_iter().collect();
    w.run(&mut s, commands);
    assert!(s.take_held_planned().is_empty());
    let mut again = state();
    again.apply(ClientEvent::WritingLoaded(Box::new(w.disk.clone())));
    assert!(again.take_held_planned().is_empty(), "not after a restart");
}

#[test]
fn one_that_is_never_answered_is_given_up() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    s.run_planned(Timestamp(1_000));
    assert_eq!(s.next_planned(), Some(1_001 + LATE_MS));
    w.tick(&mut s, 1_001 + LATE_MS);
    assert_eq!(states(&s), [PlanState::Unchecked]);
    assert!(w.sent.is_empty());
}

#[test]
fn what_a_newer_version_wrote_is_kept() {
    let file = br#"{"next_id":3,"later":{"a":1},
        "quick":[{"id":1,"keyword":"a","text":"b"},{"id":"new kind"}],
        "planned":[{"id":2,"conv":"u:a","at":1,"text":{"text":"x","styles":[],"mentions":[]},
                    "quote":null,"encrypted":false,"ttl":0,"state":"SomethingNew"}]}"#;
    let data = WritingData::from_file(file).unwrap();
    assert_eq!(data.quick.len(), 1);
    assert_eq!(data.planned[0].state, PlanState::Unsure);
    let written: serde_json::Value = serde_json::from_slice(&data.to_file().unwrap()).unwrap();
    assert_eq!(written["later"]["a"], 1);
    assert_eq!(written["quick"][1]["id"], "new kind");
    assert_eq!(
        WritingData::from_file(&data.to_file().unwrap()).unwrap(),
        data
    );
}

#[test]
fn what_comes_from_a_backup_never_sends_by_itself() {
    let mut s = state();
    let mut w = World::new();
    plan(&mut s, &mut w);
    let file = w.disk.to_file().unwrap();
    // The same device: what is here stays as it is.
    let commands = s.writing_op(
        WritingOp::Merge(Box::new(WritingData::from_file(&file).unwrap())),
        Timestamp(0),
    );
    assert!(commands.is_empty());
    let mut other = state();
    let mut w = World::new();
    let commands = other.writing_op(
        WritingOp::Merge(Box::new(WritingData::from_file(&file).unwrap())),
        Timestamp(0),
    );
    w.run(&mut other, commands);
    assert_eq!(states(&other), [PlanState::Moved]);
    w.tick(&mut other, 1_000);
    assert!(w.sent.is_empty());
    assert!(other.take_held_planned().is_empty());
    let id = other.writing().planned[0].id;
    w.now(&mut other, id);
    assert_eq!(w.sent.len(), 1);
}
