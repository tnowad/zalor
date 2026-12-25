use super::*;
use crate::{Account, ClientEvent, Conversation, UserId};

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("1"),
        display_name: "Me".into(),
        avatar_url: None,
        phone: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("a"),
        crate::ConversationKind::Direct {
            peer: UserId::new("a"),
        },
        "An",
    )]));
    s.apply(ClientEvent::Connection(ConnectionState::Online));
    s.apply(ClientEvent::WritingLoaded(Box::default()));
    s
}

fn plan(s: &mut State, at: i64) -> u64 {
    let commands = s.writing_op(
        WritingOp::Plan {
            conv: ConvId::new("a"),
            text: RichText::plain("chào"),
            quote: None,
            at,
        },
        Timestamp(0),
    );
    assert!(matches!(commands[..], [Command::SaveWriting(_)]));
    s.writing().planned.last().unwrap().id
}

#[test]
fn a_planned_message_goes_once_at_its_time_and_the_save_goes_first() {
    let mut s = state();
    plan(&mut s, 1_000);
    assert!(s.run_planned(Timestamp(999)).is_empty());
    let commands = s.run_planned(Timestamp(1_000));
    assert!(matches!(
        commands[..],
        [Command::SaveWriting(_), Command::SendText { .. }]
    ));
    assert!(s.writing().planned.is_empty());
    assert!(s.run_planned(Timestamp(1_001)).is_empty());
}

#[test]
fn a_late_one_waits_for_the_person() {
    let mut s = state();
    let id = plan(&mut s, 1_000);
    let commands = s.run_planned(Timestamp(1_001 + LATE_MS));
    assert!(matches!(commands[..], [Command::SaveWriting(_)]));
    assert_eq!(s.writing().planned[0].state, PlanState::Missed);
    let commands = s.writing_op(WritingOp::SendPlanNow(id), Timestamp(2_000_000));
    assert!(matches!(commands[..], [_, Command::SendText { .. }]));
}

#[test]
fn offline_it_waits_and_is_then_missed() {
    let mut s = state();
    plan(&mut s, 1_000);
    s.apply(ClientEvent::Connection(ConnectionState::Offline));
    assert!(s.run_planned(Timestamp(5_000)).is_empty());
    assert_eq!(s.writing().planned[0].state, PlanState::Waiting);
    s.apply(ClientEvent::Connection(ConnectionState::Online));
    assert_eq!(s.run_planned(Timestamp(6_000)).len(), 2);
}

#[test]
fn a_gone_chat_or_a_changed_timer_holds_it() {
    let mut s = state();
    plan(&mut s, 1_000);
    s.writing.data.planned[0].ttl = 86_400_000;
    s.run_planned(Timestamp(1_000));
    assert_eq!(s.writing().planned[0].state, PlanState::TimerChanged);
    s.writing.data.planned[0].state = PlanState::Waiting;
    s.writing.data.planned[0].conv = ConvId::new("gone");
    s.run_planned(Timestamp(1_000));
    assert_eq!(s.writing().planned[0].state, PlanState::CannotSend);
}

#[test]
fn an_encrypted_message_never_goes_plain() {
    let mut s = state();
    let id = plan(&mut s, 1_000);
    s.writing.data.planned[0].encrypted = true;
    // Whether the chat is encrypted is not known yet: it waits.
    assert!(s.run_planned(Timestamp(1_000)).is_empty());
    let commands = s.writing_op(WritingOp::SendPlanNow(id), Timestamp(1_000));
    assert!(matches!(commands[..], [Command::SaveWriting(_)]));
    assert_eq!(
        s.writing().planned[0].state,
        PlanState::NoLongerEncrypted
    );
}

#[test]
fn nothing_is_kept_or_sent_signed_out() {
    let mut s = state();
    plan(&mut s, 1_000);
    s.apply(ClientEvent::LoggedOut {
        reason: None,
    });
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
    assert_eq!((quick[0].keyword.as_str(), quick[0].text.as_str()), ("chao", "2"));
    for n in 0..30 {
        s.writing_op(
            WritingOp::KeepVersion {
                conv: ConvId::new("a"),
                text: RichText::plain(format!("v{n}")),
            },
            Timestamp(n),
        );
    }
    assert_eq!(s.writing().versions.len(), MAX_VERSIONS_PER_CHAT);
}

#[test]
fn a_deleted_chat_takes_its_planned_messages_back_also_when_it_returns() {
    let mut s = state();
    plan(&mut s, 1_000);
    s.delete_conversation(&ConvId::new("a"));
    let commands = s.run_planned(Timestamp(10));
    assert!(matches!(commands[..], [Command::SaveWriting(_)]));
    assert_eq!(s.writing().planned[0].state, PlanState::CannotSend);
    assert!(s.run_planned(Timestamp(1_000)).is_empty());
}
