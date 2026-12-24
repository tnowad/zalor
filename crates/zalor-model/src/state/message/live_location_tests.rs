use super::*;
use crate::content::Live;
use crate::domain::{Account, Conversation, ConversationKind};
use crate::event::ClientEvent;

fn conv() -> ConvId {
    ConvId::new("c")
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv(),
        ConversationKind::Direct {
            peer: UserId::new("lan"),
        },
        "Lan",
    )]));
    s
}

fn message(id: &str, from: &str, ts: i64, live: Live, lat: &str) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(id),
        local_id: None,
        sender: UserId::new(from),
        ts: Timestamp(ts),
        body: MessageBody::Location(Location {
            lat: lat.into(),
            lng: "105.8".into(),
            live: Some(live),
            ..Location::default()
        }),
        reactions: crate::Reactions::default(),
    }
}

fn start(id: &str, from: &str) -> IncomingMessage {
    message(id, from, 10, Live::default(), "21")
}

fn end(id: &str, from: &str, target: &str, lat: &str) -> IncomingMessage {
    let live = Live {
        ended_at: None,
        update_of: Some(MsgId::new(target)),
    };
    message(id, from, 20, live, lat)
}

fn receive(s: &mut State, message: IncomingMessage) {
    s.apply(ClientEvent::MessageReceived {
        conv: conv(),
        message,
    });
}

fn places(s: &State) -> Vec<(String, Option<Timestamp>)> {
    s.messages(&conv())
        .into_iter()
        .flat_map(crate::MessageWindow::iter)
        .filter_map(|m| match &m.body {
            MessageBody::Location(l) => Some((l.lat.clone(), l.live.as_ref()?.ended_at)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_end_changes_the_message_in_place_and_adds_no_line() {
    let mut s = state();
    receive(&mut s, start("1", "lan"));
    let unread = s.conversation(&conv()).unwrap().unread;
    receive(&mut s, end("2", "lan", "1", "22"));
    assert_eq!(places(&s), [("22".to_owned(), Some(Timestamp(20)))]);
    assert_eq!(s.messages(&conv()).unwrap().len(), 1);
    assert_eq!(s.conversation(&conv()).unwrap().unread, unread);
    // A second end changes nothing.
    receive(&mut s, end("3", "lan", "1", "23"));
    assert_eq!(places(&s), [("22".to_owned(), Some(Timestamp(20)))]);
}

#[test]
fn an_end_that_arrives_first_applies_when_its_message_does() {
    let mut s = state();
    receive(&mut s, end("2", "lan", "1", "NaN"));
    assert!(places(&s).is_empty());
    receive(&mut s, start("1", "lan"));
    // A position that is no place keeps the one there was.
    assert_eq!(places(&s), [("21".to_owned(), Some(Timestamp(20)))]);
}

#[test]
fn only_the_sharer_can_end_it_and_only_a_live_location() {
    let mut s = state();
    receive(&mut s, start("1", "lan"));
    receive(&mut s, end("2", "mallory", "1", "1"));
    receive(&mut s, end("3", "lan", "", "1"));
    assert_eq!(places(&s), [("21".to_owned(), None)]);
    assert_eq!(s.messages(&conv()).unwrap().len(), 1);
}

#[test]
fn a_plain_list_is_folded_the_same_way() {
    let mut list = vec![start("1", "lan"), end("2", "lan", "1", "22")];
    fold_live_updates(&mut list);
    assert_eq!(list.len(), 1);
    assert!(matches!(&list[0].body, MessageBody::Location(l)
        if l.lat == "22" && l.live.as_ref().is_some_and(|v| v.ended_at.is_some())));
}

#[test]
fn coordinates_that_are_no_place_are_refused() {
    let at = |lat: &str, lng: &str| Location {
        lat: lat.into(),
        lng: lng.into(),
        ..Location::default()
    };
    for (lat, lng) in [
        ("NaN", "1"),
        ("1", "inf"),
        ("90.1", "1"),
        ("1", "-180.5"),
        ("", "1"),
        ("javascript:alert(1)", "1"),
        ("1e999", "1"),
        ("0000000000000000000000000000000000001", "1"),
    ] {
        let place = at(lat, lng);
        assert_eq!(place.coords(), None, "{lat} {lng}");
        assert_eq!((place.geo_url(), place.osm_url()), (None, None));
    }
    let place = at(" 21.02851100 ", "1.05e2");
    assert_eq!(place.coords_text().as_deref(), Some("21.028511, 105"));
    assert_eq!(
        place.geo_url().as_deref(),
        Some("geo:21.028511,105?q=21.028511,105")
    );
}
