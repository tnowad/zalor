use std::time::{Duration, Instant};

use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ListEvent, Profile, State, Timestamp, TopMember,
    UserId,
};

use super::*;
use crate::mobile_notify::{Board, Pictures};
use crate::shell::{MessageNotice, NoticeKind};

const ANN: &str = "https://s120-ava-talk.zadn.vn/ann.jpg";
const BINH: &str = "https://s120-ava-talk.zadn.vn/binh.jpg";
const ROOM: &str = "https://s120-ava-grp.zadn.vn/room.jpg";

fn nothing(_: &str) -> Option<String> {
    None
}

/// A group of two members who are nobody's friends: only the member list knows them.
fn state(avatar: Option<&str>) -> State {
    let mut state = State::default();
    let me = Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    };
    let _ = state.apply(ClientEvent::LoggedIn(me));
    let kind = ConversationKind::Group { member_count: 2 };
    let mut group = Conversation::new(ConvId::new("g"), kind, "Room");
    group.avatar_url = avatar.map(str::to_owned);
    let _ = state.apply(ClientEvent::ConversationsLoaded(vec![group]));
    let member = |id: &str, name: &str, url: &str| TopMember {
        user_id: UserId::new(id),
        name: name.into(),
        avatar_url: Some(url.to_owned()),
    };
    let _ = state.apply(ClientEvent::GroupTopMembers(vec![(
        ConvId::new("g"),
        vec![member("1", "Ann", ANN), member("2", "Binh", BINH)],
    )]));
    state
}

fn notice(sender: &str) -> MessageNotice {
    MessageNotice {
        conv: ConvId::new("g"),
        conv_name: "Room".into(),
        group: true,
        sender_name: "name".into(),
        sender: Some(UserId::new(sender)),
        preview: "hi".into(),
        ts: Timestamp(1),
        request: false,
        mention: false,
        everyone: false,
        reminder: false,
        msg: None,
        expires_ms: None,
        avatar_url: None,
        private: false,
        picture: None,
        kind: NoticeKind::Message,
    }
}

fn post(
    board: &mut Board,
    state: &State,
    sender: &str,
    preview: bool,
) -> crate::mobile_notify::Post {
    let notice = notice(sender);
    let faces = faces(state, &notice, false);
    let mut post = board.push(notice, preview, false, Instant::now());
    board.set_faces(&mut post, faces);
    post
}

#[test]
fn every_line_of_a_group_has_its_own_sender_s_picture() {
    let state = state(Some(ROOM));
    let mut board = Board::default();
    post(&mut board, &state, "1", true);
    let post = post(&mut board, &state, "2", true);
    let senders: Vec<_> = post
        .lines
        .iter()
        .map(|l| l.sender_face.as_ref().unwrap())
        .collect();
    assert_eq!(
        (senders[0].key.as_str(), senders[1].key.as_str()),
        ("1", "2")
    );
    assert!(senders[0].avatar.uses(&thumb(ANN)));
    assert!(senders[1].avatar.uses(&thumb(BINH)));
    assert!(post.face.unwrap().uses(&thumb(ROOM)));
}

#[test]
fn a_member_s_profile_picture_is_used_and_without_one_the_initials() {
    let mut state = state(None);
    let _ = state.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("3"),
        display_name: "Chi Dao".into(),
        avatar_url: None,
    }]));
    let sender = faces(&state, &notice("3"), false).unwrap().sender.unwrap();
    assert!(sender.avatar.missing(&nothing).is_empty());
    let drawn = sender.avatar.draw(&nothing);
    assert!(drawn.contains("\tCD\t"), "{drawn}");
}

#[test]
fn a_group_without_a_picture_is_the_composite_of_its_members() {
    let chat = faces(&state(None), &notice("1"), false).unwrap().chat;
    assert_eq!(chat.missing(&nothing), [thumb(ANN), thumb(BINH)]);
    let drawn = chat.draw(&nothing);
    // A background and two tiles.
    assert_eq!(drawn.lines().count(), 3, "{drawn}");
    // A picture that is on disk goes into its tile.
    let ann = |url: &str| (url == thumb(ANN)).then(|| "/cache/ann".to_owned());
    assert!(chat.draw(&ann).contains("\t/cache/ann\t"));
    assert_eq!(chat.missing(&ann), [thumb(BINH)]);
}

#[test]
fn a_picture_on_disk_in_any_size_is_used_and_not_fetched() {
    let chat = faces(&state(Some(ROOM)), &notice("1"), false).unwrap().chat;
    // Initials until it is here.
    assert!(chat.draw(&nothing).contains("\tR\t"));
    assert_eq!(chat.missing(&nothing), [thumb(ROOM)]);
    for size in [120.0, 160.0, 240.0] {
        let held = crate::media::avatar::thumb_url(ROOM, size).into_owned();
        let find = |url: &str| (url == held).then(|| "/cache/room".to_owned());
        assert_eq!(chat.draw(&find), "/cache/room");
        assert!(chat.missing(&find).is_empty());
    }
}

#[test]
fn hidden_locked_and_unnamed_chats_have_no_picture_and_no_id() {
    let mut state = state(Some(ROOM));
    assert!(faces(&state, &notice("1"), true).is_none(), "app lock");
    let private = MessageNotice {
        private: true,
        ..notice("1")
    };
    assert!(faces(&state, &private, false).is_none());

    // Previews off: nothing is named, and what an earlier line held is forgotten.
    let mut board = Board::default();
    post(&mut board, &state, "1", true);
    let unnamed = post(&mut board, &state, "1", false);
    assert!(!unnamed.named && unnamed.face.is_none() && unnamed.avatar_url.is_none());
    assert!(unnamed.lines.iter().all(|l| l.sender_face.is_none()));
    assert!(board.with_picture(&thumb(ANN)).is_empty());

    // A lock set between two messages takes the earlier line's too.
    post(&mut board, &state, "1", true);
    let mut locked = board.push(notice("2"), true, false, Instant::now());
    board.set_faces(&mut locked, None);
    assert!(locked.face.is_none());
    assert!(locked.lines.iter().all(|l| l.sender_face.is_none()));

    let hidden = [ConvId::new("g")].into();
    let _ = state.apply(ClientEvent::List(ListEvent::HiddenSet(hidden)));
    assert!(faces(&state, &notice("1"), false).is_none(), "hidden");
}

#[test]
fn a_late_picture_shows_quietly_and_never_brings_a_notification_back() {
    let state = state(None);
    let mut board = Board::default();
    let first = post(&mut board, &state, "1", true);
    assert!(first.alert);
    let again = board.with_picture(&thumb(ANN));
    assert_eq!(again.len(), 1);
    assert!(!again[0].alert);
    assert!(again[0].face.is_some());
    // A newer line meanwhile: it is shown with it.
    post(&mut board, &state, "2", true);
    assert_eq!(board.with_picture(&thumb(ANN))[0].lines.len(), 2);
    // Dismissed, or read.
    assert!(board.remove(&ConvId::new("g")));
    assert!(board.with_picture(&thumb(ANN)).is_empty());
}

#[test]
fn a_picture_is_not_waited_for_for_ever() {
    let mut pictures = Pictures::default();
    let start = Instant::now();
    assert!(pictures.want("a", start));
    pictures.expire(start + Duration::from_secs(30));
    assert_eq!(pictures.waiting(), ["a"]);
    pictures.expire(start + Duration::from_secs(61));
    assert!(pictures.waiting().is_empty());
}
