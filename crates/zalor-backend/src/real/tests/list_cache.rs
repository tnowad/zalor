//! The persisted chat-list cache against the scripted server: a second start asks only for
//! what the PC client's rules (docs/re/cache-system.md) say is stale.

use std::fs;
use std::path::Path;

use zalo_client::api::{
    GetFriends, GetGroupInfo, GetGroupList, GetGroupMembers, GetLastMsgs, ListHidden,
};

use super::*;
use crate::real::map::now_ms;

pub(super) fn cache_file(dir: &Path) -> std::path::PathBuf {
    dir.join("list-cache").join(format!("{UID}.json"))
}

/// The cache is written in the background after the list loads.
pub(super) fn wait_for_cache(dir: &Path) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(bytes) = fs::read(cache_file(dir))
            && let Ok(v) = serde_json::from_slice::<Value>(&bytes)
            && v["groups_listed_ms"].as_u64().unwrap_or(0) != 0
        {
            return v;
        }
        assert!(
            Instant::now() < deadline,
            "the list cache was never written"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn last_msgs_reply(http: &ScriptedTransport) {
    http.push_ok(
        &url::<GetLastMsgs>(),
        200,
        &ok(&json!({
            "groupMsgs": [{"msgId": "50", "cliMsgId": "1", "uidFrom": "u2", "idTo": "g1",
                "dName": "Bình", "msgType": "webchat", "content": "chào cả nhà",
                "ts": "1700000000050", "paramsExt": {"countUnread": 2}}],
            "msgs": [{"msgId": "60", "cliMsgId": "2", "uidFrom": "u3", "idTo": UID,
                "msgType": "webchat", "content": "hi", "ts": "1700000000060"}],
        })),
    );
}

/// A second start whose data directory holds `cache`.
pub(super) fn warm(cache: &Value, script: impl FnOnce(&ScriptedTransport)) -> Harness {
    let device = device();
    let cache = cache.clone();
    Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            http.push_ok(
                &url::<ListHidden>(),
                200,
                &encrypted(&json!({"pin": null, "threads": []})),
            );
            script(http);
        },
        move |dir| {
            let file = cache_file(dir);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, serde_json::to_vec(&cache).unwrap()).unwrap();
        },
    )
}

pub(super) fn first_cache() -> Value {
    let (h, _conn) = restored();
    wait_for_cache(h.dir.path())
}

#[test]
fn a_warm_start_skips_the_group_list_group_info_and_friends() {
    let cache = first_cache();
    assert_eq!(cache["group_ids"], json!({"g1": "3"}));
    assert_eq!(cache["groups"]["g1"]["name"], "Nhóm");
    let mut h = warm(&cache, last_msgs_reply);
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert_eq!(h.state.conversation(&g1()).unwrap().name, "Nhóm");
    assert_eq!(h.state.conversation(&u3()).unwrap().name, "Ba");
    for prefix in [
        url::<GetGroupList>(),
        url::<GetGroupInfo>(),
        url::<GetFriends>(),
    ] {
        assert!(h.http.requests_to(&prefix).is_empty(), "{prefix} was asked");
    }
}

#[test]
fn an_expired_group_list_is_read_and_only_changed_groups_are_fetched() {
    let mut cache = first_cache();
    cache["groups_listed_ms"] = json!(1); // long ago
    // Unchanged: the list is read, no group info is.
    let mut h = warm(&cache, |http| {
        http.push_ok(
            &url::<GetGroupList>(),
            200,
            &ok(&json!({"version": "1", "gridVerMap": {"g1": "3"}})),
        );
        last_msgs_reply(http);
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert_eq!(h.http.requests_to(&url::<GetGroupList>()).len(), 1);
    assert!(h.http.requests_to(&url::<GetGroupInfo>()).is_empty());
    drop(h);

    // g1 is now at version 4: that group, and only it, is fetched.
    let mut h = warm(&cache, |http| {
        http.push_ok(
            &url::<GetGroupList>(),
            200,
            &ok(&json!({"version": "2", "gridVerMap": {"g1": "4"}})),
        );
        http.push_ok(
            &url::<GetGroupInfo>(),
            200,
            &ok(
                &json!({"gridInfoMap": {"g1": {"groupId": "g1", "name": "Nhóm mới",
                "totalMember": 4}}}),
            ),
        );
        last_msgs_reply(http);
    });
    h.run_until("the new name", |s, _| {
        s.conversation(&g1()).is_some_and(|c| c.name == "Nhóm mới")
    });
    let sent = h.requests_to(&url::<GetGroupInfo>(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(params(&sent[0])["gridVerMap"].as_str().unwrap()).unwrap(),
        json!({"g1": 0})
    );
    assert!(h.http.requests_to(&url::<GetFriends>()).is_empty());
}

#[test]
fn a_group_in_the_last_messages_that_the_cache_lacks_makes_the_list_be_read() {
    let cache = first_cache();
    let mut h = warm(&cache, |http| {
        http.push_ok(
            &url::<GetLastMsgs>(),
            200,
            &ok(
                &json!({"groupMsgs": [{"msgId": "70", "uidFrom": "u2", "idTo": "g9",
                "dName": "Bình", "msgType": "webchat", "content": "mới", "ts": "1700000000070"}]}),
            ),
        );
        http.push_ok(
            &url::<GetGroupList>(),
            200,
            &ok(&json!({"version": "2", "gridVerMap": {"g1": "3", "g9": "1"}})),
        );
        http.push_ok(
            &url::<GetGroupInfo>(),
            200,
            &ok(
                &json!({"gridInfoMap": {"g9": {"groupId": "g9", "name": "Mới",
                "totalMember": 2}}}),
            ),
        );
    });
    h.run_until("the new group", |s, _| {
        s.conversation(&ConvId::new("g:g9"))
            .is_some_and(|c| c.name == "Mới")
    });
    let sent = h.requests_to(&url::<GetGroupInfo>(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(params(&sent[0])["gridVerMap"].as_str().unwrap()).unwrap(),
        json!({"g9": 0}),
        "g1 is cached"
    );
}

fn read_cache(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(cache_file(dir)).unwrap()).unwrap()
}

fn group_event(conn: &ServerConn, act: &str) {
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": "group", "act": act,
                "data": json!({"groupId": "g1"}).to_string()}}]}),
    ));
}

#[test]
fn a_group_event_refetches_that_group_at_once() {
    let (h, conn) = restored();
    wait_for_cache(h.dir.path());
    h.http.push_ok(
        &url::<GetGroupInfo>(),
        200,
        &ok(
            &json!({"gridInfoMap": {"g1": {"groupId": "g1", "name": "Đổi tên",
            "version": "4", "totalMember": 3}}}),
        ),
    );
    group_event(&conn, "update");
    let sent = h.requests_to(&url::<GetGroupInfo>(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(params(&sent[1])["gridVerMap"].as_str().unwrap()).unwrap(),
        json!({"g1": 0}),
        "only that group, at version 0"
    );
    let deadline = Instant::now() + WAIT;
    loop {
        let v = read_cache(h.dir.path());
        if v["groups"]["g1"]["name"] == "Đổi tên" {
            assert!(v["groups_listed_ms"].as_u64().unwrap() != 0, "list kept");
            assert_eq!(v["groups_at"]["g1"], "3", "read at the list's version");
            break;
        }
        assert!(Instant::now() < deadline, "the group was not refetched");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_group_event_whose_refetch_fails_leaves_the_group_to_the_next_load() {
    let (h, conn) = restored();
    wait_for_cache(h.dir.path());
    // Nothing scripted: the refetch fails.
    group_event(&conn, "update");
    let deadline = Instant::now() + WAIT;
    loop {
        let v = read_cache(h.dir.path());
        if v["groups_at"].get("g1").is_none() {
            assert_eq!(v["groups"]["g1"]["name"], "Nhóm", "stale but kept");
            break;
        }
        assert!(Instant::now() < deadline, "the entry stayed current");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn opening_a_group_with_info_over_a_day_old_refreshes_it_once() {
    let mut cache = first_cache();
    cache["groups_updated_ms"] = json!({"g1": now_ms() - 2 * 86_400_000});
    let mut h = warm(&cache, |http| {
        last_msgs_reply(http);
        http.route(&url::<GetGroupInfo>(), |_| {
            Ok(reply(ok(
                &json!({"gridInfoMap": {"g1": {"groupId": "g1", "name": "Mới mở",
                "version": "3", "totalMember": 3}}}),
            )))
        });
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert!(h.http.requests_to(&url::<GetGroupInfo>()).is_empty());
    for _ in 0..2 {
        h.send(Command::LoadHistory {
            conv: g1(),
            before: None,
            limit: 20,
        });
    }
    let sent = h.requests_to(&url::<GetGroupInfo>(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(params(&sent[0])["gridVerMap"].as_str().unwrap()).unwrap(),
        json!({"g1": 0})
    );
    let deadline = Instant::now() + WAIT;
    while read_cache(h.dir.path())["groups"]["g1"]["name"] != "Mới mở" {
        assert!(Instant::now() < deadline, "the refresh was not stored");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(h.http.requests_to(&url::<GetGroupInfo>()).len(), 1, "once");
}

#[test]
fn a_group_opened_with_recent_info_is_not_refreshed() {
    let cache = first_cache();
    let mut h = warm(&cache, last_msgs_reply);
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    h.send(Command::LoadHistory {
        conv: g1(),
        before: None,
        limit: 20,
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(h.http.requests_to(&url::<GetGroupInfo>()).is_empty());
}

#[test]
fn the_daily_check_reads_the_list_and_fetches_only_changed_groups() {
    let mut cache = first_cache();
    // Listed two days ago: inside the 7 days (start-up reads nothing), past the 1-day check.
    cache["groups_listed_ms"] = json!(now_ms() - 2 * 86_400_000);
    let mut h = warm(&cache, |http| {
        last_msgs_reply(http);
        http.route(&url::<GetGroupList>(), |_| {
            Ok(reply(ok(
                &json!({"version": "2", "gridVerMap": {"g1": "4"}}),
            )))
        });
        http.route(&url::<GetGroupInfo>(), |_| {
            Ok(reply(ok(
                &json!({"gridInfoMap": {"g1": {"groupId": "g1", "name": "Sau một ngày",
                "version": "4", "totalMember": 3}}}),
            )))
        });
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);

    let sent = h.requests_to(&url::<GetGroupInfo>(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(params(&sent[0])["gridVerMap"].as_str().unwrap()).unwrap(),
        json!({"g1": 0})
    );
    assert_eq!(h.http.requests_to(&url::<GetGroupList>()).len(), 1);
    let deadline = Instant::now() + WAIT;
    loop {
        let v = read_cache(h.dir.path());
        if v["groups"]["g1"]["name"] == "Sau một ngày" && v["group_ids"]["g1"] == "4" {
            break;
        }
        assert!(Instant::now() < deadline, "the check was not stored");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn member_profiles_are_cached_per_version() {
    let mut cache = first_cache();
    cache["groups"]["g1"]["memVerList"] = json!(["u2_5", "u4_7"]);
    let mut h = warm(&cache, |http| {
        last_msgs_reply(http);
        // Avatars of the group without a picture, then the member list opened by the user.
        http.route(&url::<GetGroupMembers>(), |_| {
            Ok(reply(ok(
                &json!({"profiles": {"u2": {"displayName": "Bình", "avatar": "https://x/2.jpg"},
                "u4": {"displayName": "Dũng", "avatar": ""}}}),
            )))
        });
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    h.requests_to(&url::<GetGroupMembers>(), 1);
    let deadline = Instant::now() + WAIT;
    let stored = loop {
        let v = read_cache(h.dir.path());
        if v["members"]["u2"]["name"] == "Bình" {
            assert_eq!(v["members"]["u2"]["version"], "5");
            assert_eq!(v["members"]["u4"]["version"], "7");
            break v;
        }
        assert!(Instant::now() < deadline, "the members were not stored");
        std::thread::sleep(Duration::from_millis(5));
    };
    drop(h);
    // A new start with the stored members at the same versions asks for none.
    let mut h = warm(&stored, last_msgs_reply);
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    std::thread::sleep(Duration::from_millis(300));
    assert!(h.http.requests_to(&url::<GetGroupMembers>()).is_empty());
    drop(h);
    // One member's version moved: only that one is asked for.
    let mut changed = stored.clone();
    changed["groups"]["g1"]["memVerList"] = json!(["u2_5", "u4_8"]);
    let mut h = warm(&changed, |http| {
        last_msgs_reply(http);
        http.route(&url::<GetGroupMembers>(), |_| {
            Ok(reply(ok(
                &json!({"profiles": {"u4": {"displayName": "Dũng mới"}}}),
            )))
        });
    });
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    let sent = h.requests_to(&url::<GetGroupMembers>(), 1);
    assert_eq!(params(&sent[0])["friend_pversion_map"], json!(["u4_8"]));
}

#[test]
fn signing_out_removes_the_cache() {
    let (mut h, _conn) = restored();
    wait_for_cache(h.dir.path());
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| s.account().is_none());
    let deadline = Instant::now() + WAIT;
    while cache_file(h.dir.path()).exists() {
        assert!(Instant::now() < deadline, "the cache stayed after sign-out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_models_groups_are_listed_and_a_check_asked_for_reads_the_list_again() {
    fn listed(seen: &[ClientEvent]) -> Vec<(Vec<String>, bool)> {
        seen.iter()
            .filter_map(|e| match e {
                ClientEvent::GroupsListed { groups, fresh } => Some((
                    groups.iter().map(|g| g.as_str().to_owned()).collect(),
                    *fresh,
                )),
                _ => None,
            })
            .collect()
    }
    let cache = first_cache();
    let mut h = warm(&cache, |http| {
        last_msgs_reply(http);
        http.route(&url::<GetGroupList>(), |_| {
            Ok(reply(ok(&json!({"version": "2", "gridVerMap": {}}))))
        });
    });
    h.run_until("the kept list", |_, seen| !listed(seen).is_empty());
    assert_eq!(listed(&h.seen), [(vec!["g:g1".to_owned()], false)]);
    assert!(h.http.requests_to(&url::<GetGroupList>()).is_empty());
    h.send(Command::CheckGroups);
    h.run_until("the fresh list", |_, seen| listed(seen).len() == 2);
    assert_eq!(listed(&h.seen)[1], (Vec::new(), true));
}

#[test]
fn loads_from_the_kept_list_check_the_groups_once_in_a_run() {
    let cache = first_cache();
    let mut h = warm(&cache, |http| {
        http.route(&url::<GetLastMsgs>(), |_| {
            Ok(reply(ok(&json!({"groupMsgs": [], "msgs": []}))))
        });
        http.route(&url::<GetGroupList>(), |_| {
            Ok(reply(ok(
                &json!({"version": "1", "gridVerMap": {"g1": "3"}}),
            )))
        });
    });
    // A reminder of a group, as the device's cache holds it.
    h.run_until("the sign-in", |s, _| s.account().is_some());
    h.state.apply(ClientEvent::GroupTools(
        zalor_model::ToolEvent::ReminderUpdated(zalor_model::group_tools::Reminder {
            id: "r".into(),
            conv: g1(),
            start: zalor_model::Timestamp(i64::MAX / 4),
            ..Default::default()
        }),
    ));
    let lists = |seen: &[ClientEvent], wanted: bool| {
        seen.iter()
            .filter(|e| matches!(e, ClientEvent::GroupsListed { fresh, .. } if *fresh == wanted))
            .count()
    };
    h.run_until("the check's list", |_, seen| lists(seen, true) == 1);
    for loads in 2..=4 {
        h.send(Command::LoadConversations);
        h.run_until("another load", |_, seen| lists(seen, false) == loads);
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(h.http.requests_to(&url::<GetGroupList>()).len(), 1);
}
