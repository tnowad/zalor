//! The member avatars of groups without a picture: kept per conversation, merged, and carried
//! through the chat-cache snapshot.

use crate::*;

fn account() -> Account {
    Account {
        user_id: UserId::new("me"),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }
}

fn group(id: &str, members: u32) -> Conversation {
    Conversation::new(
        ConvId::new(id),
        ConversationKind::Group {
            member_count: members,
        },
        "Team",
    )
}

fn top(id: &str, url: Option<&str>) -> TopMember {
    TopMember {
        user_id: UserId::new(id),
        name: format!("name {id}"),
        avatar_url: url.map(str::to_owned),
    }
}

fn state_with(groups: Vec<Conversation>) -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(account()));
    s.apply(ClientEvent::ConversationsLoaded(groups));
    s
}

fn members<'a>(s: &'a State, id: &str) -> &'a [TopMember] {
    &s.conversation(&ConvId::new(id)).unwrap().top_members
}

#[test]
fn members_are_kept_per_group_and_unknown_groups_are_ignored() {
    let mut s = state_with(vec![group("g:1", 3), group("g:2", 5)]);
    let rev = s.conversation(&ConvId::new("g:1")).unwrap().rev;
    s.apply(ClientEvent::GroupTopMembers(vec![
        (
            ConvId::new("g:1"),
            vec![top("1", Some("https://cdn.test/1.jpg")), top("2", None)],
        ),
        (ConvId::new("g:missing"), vec![top("3", None)]),
    ]));
    assert_eq!(members(&s, "g:1").len(), 2);
    assert_eq!(
        members(&s, "g:1")[0].avatar_url.as_deref(),
        Some("https://cdn.test/1.jpg")
    );
    assert!(members(&s, "g:2").is_empty());
    assert!(s.conversation(&ConvId::new("g:missing")).is_none());
    let after = s.conversation(&ConvId::new("g:1")).unwrap().rev;
    assert!(after > rev, "views caching by rev see the change");

    // The same members again change nothing.
    s.apply(ClientEvent::GroupTopMembers(vec![(
        ConvId::new("g:1"),
        members(&s, "g:1").to_vec(),
    )]));
    assert_eq!(s.conversation(&ConvId::new("g:1")).unwrap().rev, after);
}

#[test]
fn a_list_refresh_keeps_the_members_unless_it_brings_its_own() {
    let mut s = state_with(vec![group("g:1", 3)]);
    s.apply(ClientEvent::GroupTopMembers(vec![(
        ConvId::new("g:1"),
        vec![top("1", None)],
    )]));
    // The list comes without members: kept.
    s.apply(ClientEvent::ConversationsLoaded(vec![group("g:1", 4)]));
    assert_eq!(members(&s, "g:1").len(), 1);
    // With members: replaced.
    let mut fresh = group("g:1", 4);
    fresh.top_members = vec![top("7", None), top("8", None)];
    s.apply(ClientEvent::ConversationsLoaded(vec![fresh]));
    assert_eq!(members(&s, "g:1")[0].user_id, UserId::new("7"));
}

#[test]
fn members_survive_the_snapshot_round_trip() {
    let mut s = state_with(vec![group("g:1", 9)]);
    s.apply(ClientEvent::GroupTopMembers(vec![(
        ConvId::new("g:1"),
        vec![
            top("1", Some("https://cdn.test/1.jpg")),
            top("2", None),
            top("3", None),
        ],
    )]));
    let json = serde_json::to_string(&s.snapshot(10).unwrap()).unwrap();
    let snapshot: Snapshot = serde_json::from_str(&json).unwrap();
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(snapshot)));
    assert_eq!(members(&fresh, "g:1"), members(&s, "g:1"));
}

#[test]
fn a_cache_written_before_member_avatars_still_loads() {
    let s = state_with(vec![group("g:1", 3)]);
    let mut json: serde_json::Value = serde_json::to_value(s.snapshot(10).unwrap()).unwrap();
    for c in json["conversations"].as_array_mut().unwrap() {
        assert!(c.as_object_mut().unwrap().remove("top_members").is_some());
    }
    let snapshot: Snapshot = serde_json::from_value(json).unwrap();
    let mut fresh = State::new();
    fresh.apply(ClientEvent::Restored(Box::new(snapshot)));
    assert!(members(&fresh, "g:1").is_empty());
}

fn avatar<'a>(s: &'a State, id: &str) -> Option<&'a str> {
    s.profile(&UserId::new(id))?.avatar_url.as_deref()
}

fn profile(id: &str, url: Option<&str>) -> Profile {
    Profile {
        user_id: UserId::new(id),
        display_name: format!("name {id}"),
        avatar_url: url.map(str::to_owned),
    }
}

fn roster(s: &mut State, profiles: Vec<Profile>) {
    s.apply(ClientEvent::GroupMembersLoaded {
        conv: ConvId::new("g:1"),
        members: GroupMembers::default(),
        profiles,
    });
}

#[test]
fn the_roster_gives_a_sender_known_by_name_their_picture() {
    let mut s = state_with(vec![group("g:1", 6)]);
    // A message's `dName` comes first, without a picture.
    s.apply(ClientEvent::ProfilesLoaded(vec![profile("1", None)]));
    roster(&mut s, vec![profile("1", Some("https://cdn.test/1.jpg"))]);
    assert_eq!(avatar(&s, "1"), Some("https://cdn.test/1.jpg"));
}

#[test]
fn a_record_without_a_picture_never_erases_one() {
    let mut s = state_with(vec![group("g:1", 6)]);
    roster(&mut s, vec![profile("1", Some("https://cdn.test/1.jpg"))]);
    s.apply(ClientEvent::ProfilesLoaded(vec![profile("1", None)]));
    s.apply(ClientEvent::ProfilesLoaded(vec![profile("1", Some(""))]));
    assert_eq!(avatar(&s, "1"), Some("https://cdn.test/1.jpg"));
    s.apply(ClientEvent::ProfilesLoaded(vec![profile(
        "1",
        Some("https://cdn.test/new.jpg"),
    )]));
    assert_eq!(avatar(&s, "1"), Some("https://cdn.test/new.jpg"));
}

#[test]
fn the_composite_pictures_are_the_members_pictures() {
    let mut s = state_with(vec![group("g:1", 6)]);
    s.apply(ClientEvent::ProfilesLoaded(vec![profile("1", None)]));
    s.apply(ClientEvent::GroupTopMembers(vec![(
        ConvId::new("g:1"),
        vec![
            top("1", Some("https://cdn.test/1.jpg")),
            top("2", Some("https://cdn.test/2.jpg")),
        ],
    )]));
    assert_eq!(avatar(&s, "1"), Some("https://cdn.test/1.jpg"));
    assert_eq!(avatar(&s, "2"), Some("https://cdn.test/2.jpg"));
    // A later lookup that found no picture keeps the known one.
    s.apply(ClientEvent::GroupTopMembers(vec![(
        ConvId::new("g:1"),
        vec![top("1", None)],
    )]));
    assert_eq!(
        members(&s, "g:1")[0].avatar_url.as_deref(),
        Some("https://cdn.test/1.jpg")
    );
}
