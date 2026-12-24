//! New groups: created from this client, or the account added to one (docs/re/group-create.md).

use zalo_client::api::group_create::CreateGroup;
use zalo_client::http::Method;
use zalor_model::{ConversationKind, MessageBody, NewGroup};

use super::*;

fn g9() -> ConvId {
    ConvId::new("g:g9")
}

fn notices(h: &Harness, conv: &ConvId) -> Vec<String> {
    h.state
        .messages(conv)
        .map(|w| {
            w.iter()
                .filter_map(|m| match &m.body {
                    MessageBody::Notice(t) => Some(zalor_ui::system_line::resolve(t).into_owned()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn added_to_a_new_group_lists_it_at_once_then_refreshes_it() {
    let (mut h, conn) = restored();
    // The event's unknown people (`u5`) are looked up in the background. The scripted transport
    // answers in order whatever the URL, so without a route that lookup could take the group's
    // answer queued below.
    h.http
        .route(&url::<GetMiniProfiles>(), |_| Ok(reply(ok(&json!({})))));
    h.http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &encrypted(&json!({"gridInfoMap": {
            "g9": {"groupId": "g9", "name": "Bạn cũ", "totalMember": 4, "avt": "https://a.test/g9.jpg"}}})),
    );
    group_control(
        &conn,
        "join",
        &json!({"groupId": "g9", "creatorId": "u5", "sourceId": "u5", "groupName": "Bạn cũ",
                "totalMembers": 3,
                "updateMembers": [{"id": "u3", "dName": "Ba"}, {"id": UID, "dName": "Tôi"}]}),
    );
    h.run_until("the new group", |s, _| s.conversation(&g9()).is_some());
    let c = h.state.conversation(&g9()).unwrap();
    assert_eq!(c.name, "Bạn cũ");
    assert!(matches!(c.kind, ConversationKind::Group { .. }));
    h.run_until("its line", |s, _| {
        s.messages(&g9()).is_some_and(|w| w.iter().next().is_some())
    });
    assert_eq!(
        notices(&h, &g9()),
        ["You, Ba were added to the group by Someone"]
    );
    h.run_until("the refreshed row", |s, _| {
        s.conversation(&g9())
            .is_some_and(|c| c.avatar_url.as_deref() == Some("https://a.test/g9.jpg"))
    });
    assert_eq!(
        h.state.conversation(&g9()).unwrap().kind,
        ConversationKind::Group { member_count: 4 }
    );
    let asked = h.requests_to(&url::<GetGroupInfo>(), 2);
    assert!(
        params(asked.last().unwrap())["gridVerMap"]
            .as_str()
            .unwrap()
            .contains("g9")
    );
}

#[test]
fn others_joining_a_known_group_is_only_a_line() {
    let (mut h, conn) = restored();
    group_control(
        &conn,
        "join",
        &json!({"groupId": "g1", "creatorId": "u5", "sourceId": "u3",
                "updateMembers": [{"id": "u3", "dName": "Ba"}]}),
    );
    h.run_until("the line", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.iter().next().is_some())
    });
    assert_eq!(notices(&h, &g1()), ["Ba joined the group"]);
    assert_eq!(h.state.conversations().len(), 2);
}

#[test]
fn create_group_sends_the_bundle_shape_and_opens_the_group() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<CreateGroup>(),
        200,
        &encrypted(
            &json!({"groupId": "g9", "sucessMembers": ["u3", "u5"], "existGroup": false,
                           "error_data": {}}),
        ),
    );
    h.http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &encrypted(&json!({"gridInfoMap": {
            "g9": {"groupId": "g9", "name": "Ba, Năm", "totalMember": 3}}})),
    );
    let command = h
        .state
        .create_group(NewGroup {
            name: String::new(),
            members: vec![UserId::new("u3"), UserId::new("u5")],
            member_names: vec!["Ba".into(), "Năm".into()],
            avatar: None,
        })
        .unwrap();
    h.send(command);
    h.run_until("the group open", |s, _| s.active() == Some(&g9()));
    let c = h.state.conversation(&g9()).unwrap();
    assert_eq!(c.name, "Ba, Năm");
    assert_eq!(c.kind, ConversationKind::Group { member_count: 3 });
    h.run_until("the line", |s, _| {
        s.messages(&g9()).is_some_and(|w| w.iter().next().is_some())
    });
    assert_eq!(notices(&h, &g9()), ["You created the group"]);

    let sent = h.requests_to(&url::<CreateGroup>(), 1);
    assert_eq!(sent[0].method, Method::Get);
    let p = params(&sent[0]);
    assert_eq!(p["gname"], "Ba, Năm");
    assert_eq!(p["members"], json!(["u3", "u5"]));
    assert_eq!(p["memberTypes"], json!([-1, -1]));
    assert_eq!(p["nameChanged"], 0);
    assert_eq!(p["createLink"], 1);

    // Too few members never reach the client.
    assert!(
        h.state
            .create_group(NewGroup {
                members: vec![UserId::new("u3")],
                ..NewGroup::default()
            })
            .is_err()
    );
}

#[test]
fn a_group_line_names_its_actor_once_the_profile_arrives() {
    let (mut h, conn) = restored();
    // The event refetches the group at once (`getmg-v2`); not under test here.
    h.http.route(&url::<GetGroupInfo>(), |_| {
        Ok(reply(ok(&json!({"gridInfoMap": {}}))))
    });
    // The actor `u7` is nobody the client knows; the members carry their names.
    h.http.push_ok(
        &url::<GetMiniProfiles>(),
        200,
        &ok(&json!({"u7": {"userId": "u7", "zaloName": "Bảy", "type": 0}})),
    );
    group_control(
        &conn,
        "join",
        &json!({"groupId": "g1", "creatorId": "u5", "sourceId": "u7",
                "updateMembers": [{"id": "u3", "dName": "Ba"}, {"id": "u4", "dName": "Tư"}]}),
    );
    h.run_until("the line", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.iter().next().is_some())
    });
    // The payload's own names show at once, and are learned as profiles.
    h.run_until("the actor's name", |s, _| {
        s.messages(&g1()).is_some_and(|w| {
            w.iter().any(|m| {
                matches!(&m.body, MessageBody::Notice(t)
                    if zalor_ui::system_line::resolve(t)
                        == "Ba, Tư were added to the group by Bảy")
            })
        })
    });
    assert_eq!(h.state.display_name(&UserId::new("u3")), "Ba");
    assert_eq!(h.state.display_name(&UserId::new("u7")), "Bảy");
    assert_eq!(notices(&h, &g1()).len(), 1);
}
