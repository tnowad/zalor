//! The persisted chat-list cache against the scripted server: a second start asks only for
//! what the PC client's rules (docs/re/cache-system.md) say is stale.

use std::fs;
use std::path::Path;

use zalo_client::api::{GetFriends, GetGroupInfo, GetGroupList, GetLastMsgs};

use super::*;

pub(super) fn cache_file(dir: &Path) -> std::path::PathBuf {
    dir.join("list-cache").join(format!("{UID}.json"))
}

/// The cache is written in the background after the list loads.
fn wait_for_cache(dir: &Path) -> Value {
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

#[test]
fn a_group_event_makes_the_next_start_read_the_group_list() {
    let (h, conn) = restored();
    wait_for_cache(h.dir.path());
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": "group", "act": "update",
                "data": json!({"groupId": "g1"}).to_string()}}]}),
    ));
    let deadline = Instant::now() + WAIT;
    loop {
        let v: Value =
            serde_json::from_slice(&fs::read(cache_file(h.dir.path())).unwrap()).unwrap();
        if v["groups_listed_ms"] == 0 && v["groups"].get("g1").is_none() {
            break;
        }
        assert!(Instant::now() < deadline, "the group's cache entry stayed");
        std::thread::sleep(Duration::from_millis(5));
    }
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
