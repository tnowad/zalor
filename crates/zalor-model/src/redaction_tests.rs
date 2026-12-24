//! What the model's types print is safe to log.

use crate::list_actions::{HiddenPin, ListCommand, ListEvent, pin_hash};
use crate::{
    Account, ClientEvent, Command, ConvId, IncomingMessage, LocalId, MessageBody, MsgId, State,
    Timestamp, UserId,
};

const SECRET: &str = "hẹn gặp ở quán cũ";

fn assert_silent(what: &dyn std::fmt::Debug) {
    let text = format!("{what:?} {what:#?}");
    for secret in [SECRET, "0900000000", &pin_hash("1234")] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[test]
fn commands_and_events_print_no_contents() {
    let conv = ConvId::new("u:1");
    assert_silent(&Command::SendText {
        conv: conv.clone(),
        local_id: LocalId(1),
        text: SECRET.into(),
    });
    assert_silent(&Command::List(ListCommand::SetHiddenPin {
        ticket: 1,
        hash: pin_hash("1234"),
    }));
    assert_silent(&HiddenPin::Set(pin_hash("1234")));
    assert_silent(&ClientEvent::List(ListEvent::HiddenPin(Some(pin_hash(
        "1234",
    )))));
    assert_silent(&ClientEvent::Error {
        message: SECRET.into(),
    });
    let message = IncomingMessage {
        server_id: MsgId::new("2"),
        local_id: None,
        sender: UserId::new("1"),
        ts: Timestamp(3),
        body: MessageBody::Text(SECRET.into()),
        reactions: crate::Reactions::default(),
    };
    assert_silent(&message);
    assert_silent(&ClientEvent::MessageReceived { conv, message });
}

#[test]
fn the_account_and_the_state_print_no_names_or_numbers() {
    let account = Account {
        user_id: UserId::new("1"),
        display_name: SECRET.into(),
        phone: Some("0900000000".into()),
        avatar_url: None,
    };
    assert_silent(&account);
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(account));
    assert_silent(&state);
}
