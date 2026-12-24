mod layout;

use super::*;
use zalor_model::outbox::OutboxRow;
use zalor_model::{
    Account, ClientEvent, Conversation, ConversationKind, MessageBody, RichText, Timestamp, UserId,
};

fn conv() -> ConvId {
    ConvId::new("u:1")
}

fn entry(id: u64, state: OutboxState) -> OutboxEntry {
    OutboxEntry {
        conv: conv(),
        queued_at: Timestamp(1),
        state,
        rows: vec![OutboxRow {
            local_id: LocalId(id),
            body: MessageBody::Text("x".into()),
        }],
        editable: Some(Box::new((RichText::plain("x"), None))),
    }
}

fn state(connection: ConnectionState, entries: Vec<OutboxEntry>) -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv(),
        ConversationKind::Direct {
            peer: UserId::new("1"),
        },
        "A",
    )]));
    s.apply(ClientEvent::Connection(connection));
    s.apply(ClientEvent::Outbox(entries));
    s
}

#[test]
fn the_line_is_silent_when_all_is_well_and_patient_with_a_blip() {
    let online = state(ConnectionState::Online, Vec::new());
    assert_eq!(line(&online, &conv(), false), None);
    let one = state(
        ConnectionState::Online,
        vec![entry(1, OutboxState::Sending)],
    );
    assert_eq!(line(&one, &conv(), false), None, "one on its way");
    let off = state(ConnectionState::Offline, Vec::new());
    assert_eq!(line(&off, &conv(), true), None);
    assert_eq!(line(&off, &conv(), false).as_deref(), Some("Offline"));
}

#[test]
fn it_says_what_waits_how_far_it_got_and_what_needs_the_user() {
    use OutboxState::{Sending, Waiting};
    let off = state(
        ConnectionState::Offline,
        vec![entry(1, Waiting), entry(2, Waiting)],
    );
    assert_eq!(
        line(&off, &conv(), true).as_deref(),
        Some("Offline · 2 waiting to be sent")
    );
    let going = state(
        ConnectionState::Online,
        vec![entry(1, Sending), entry(2, Waiting), entry(3, Waiting)],
    );
    assert_eq!(
        line(&going, &conv(), false).as_deref(),
        Some("Sending 1 of 3")
    );
    let stuck = state(
        ConnectionState::Online,
        vec![entry(1, OutboxState::Failed(WAITING_FOR_PHONE.into()))],
    );
    assert_eq!(
        line(&stuck, &conv(), false).as_deref(),
        Some("Waiting for your phone · 1 not sent")
    );
}
