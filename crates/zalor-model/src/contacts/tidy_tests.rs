use super::*;
use crate::contacts::{parse_vcards, write_vcards};
use crate::{Account, ClientEvent, ContactsEvent, ConvId};

fn profile(id: &str, name: &str) -> Profile {
    Profile {
        user_id: UserId::new(id),
        display_name: name.into(),
        avatar_url: None,
    }
}

fn state() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ProfilesLoaded(vec![
        profile("1", "An"),
        profile("2", "Bình"),
        profile("3", "Chi"),
    ]));
    s.apply(ClientEvent::Contacts(ContactsEvent::PhonesLoaded(vec![
        (UserId::new("1"), "0912 345 678".into()),
        (UserId::new("2"), "+84912345678".into()),
        (UserId::new("3"), "84987654321".into()),
    ])));
    s
}

#[test]
fn quiet_and_duplicate_friends_are_found() {
    let s = state();
    assert_eq!(s.quiet_friends(Timestamp(1_800_000_000_000)).len(), 3);
    let same = s.duplicate_phones();
    assert_eq!(same.len(), 1);
    assert_eq!(same[0].0, "84912345678");
    assert_eq!(same[0].1.len(), 2);
}

#[test]
fn hidden_chats_stay_out_of_the_export() {
    let mut s = state();
    s.apply(ClientEvent::List(crate::ListEvent::HiddenSet(vec![
        ConvId::new("u:1"),
    ])));
    let names: Vec<String> = s.export_cards().into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["Bình", "Chi"]);
}

#[test]
fn cards_round_trip_and_bring_notes_only_to_friends() {
    let mut s = state();
    assert!(s.organize(|o| o.set_note(&UserId::new("3"), "hẹn; thứ Ba, 9h\nở quán")));
    let text = write_vcards(&s.export_cards());
    let cards = parse_vcards(&text);
    assert_eq!(cards.len(), 3);
    assert_eq!(cards[2].note, "hẹn; thứ Ba, 9h\nở quán");

    let mut other = state();
    let mut all = cards;
    all.extend(parse_vcards(
        "BEGIN:VCARD\r\nVERSION:2.1\r\nFN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:L=C3=\r\n\
         =AA\r\nTEL;CELL:0900 000 000\r\nBDAY:--0305\r\nEND:VCARD\r\n",
    ));
    assert_eq!(all[3].name, "Lê");
    assert_eq!(all[3].birthday.map(|b| (b.day, b.month)), Some((5, 3)));
    let done = other.import_cards(&all);
    assert_eq!((done.friends, done.notes), (3, 1));
    assert_eq!(done.others, [("Lê".to_owned(), "0900 000 000".to_owned())]);
    assert_eq!(
        other.organizer().note(&UserId::new("3")),
        Some("hẹn; thứ Ba, 9h\nở quán")
    );
}
