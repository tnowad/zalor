//! The versioned friend and settings caches against the scripted server
//! (docs/re/cache-system.md, 3.4 and 3.5): `friend/verify` after 24 hours, the label version
//! gate (`extra_ver.conv_label`), and the files' lifecycle.

use std::fs;
use std::path::Path;

use zalo_client::api::chat_actions::{GetLabels, LabelItem, Labels};
use zalo_client::api::{GetFriends, GetLastMsgs, IntOrStr, JsonString, ListHidden, VerifyFriends};
use zalo_client::versions::VersionCache;

use super::*;
use crate::real::map::now_ms;

const HOUR: u64 = 3_600_000;

fn list_cache_file(dir: &Path) -> std::path::PathBuf {
    dir.join("list-cache").join(format!("{UID}.json"))
}

fn settings_file(dir: &Path) -> std::path::PathBuf {
    dir.join("settings-cache").join(format!("{UID}.json"))
}

fn last_msgs_reply(http: &ScriptedTransport) {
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

/// A list cache as a first start leaves it, with the friend list `age_ms` old and versioned.
fn aged_cache(age_ms: u64) -> Value {
    let mut cache = json!({
        "version": 1,
        "group_ids": {"g1": "3"},
        "groups_listed_ms": now_ms(),
        "groups": {"g1": {"groupId": "g1", "name": "Nhóm", "totalMember": 3}},
        "groups_at": {"g1": "3"},
        "friends": [{"userId": "u3", "displayName": "Ba", "isFr": 1,
            "lastUpdateTime": 111}],
    });
    cache["friends_fetched_ms"] = json!(now_ms() - age_ms);
    cache["friends_verified_ms"] = json!(now_ms() - age_ms);
    cache
}

fn warm(
    session: Session,
    list_cache: &Value,
    settings: Option<VersionCache>,
    script: impl FnOnce(&ScriptedTransport),
) -> Harness {
    let device = device();
    let list_cache = list_cache.clone();
    Harness::start_with(
        Some(session),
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
            let file = list_cache_file(dir);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, serde_json::to_vec(&list_cache).unwrap()).unwrap();
            if let Some(settings) = settings {
                let file = settings_file(dir);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, serde_json::to_vec(&settings).unwrap()).unwrap();
            }
        },
    )
}

#[test]
fn a_friend_list_not_verified_for_a_day_is_verified_not_refetched() {
    let device = device();
    let mut h = warm(
        stored_session(&device),
        &aged_cache(30 * HOUR),
        None,
        |http| {
            last_msgs_reply(http);
            http.push_ok(
                &url::<VerifyFriends>(),
                200,
                &ok(&json!({
                    "friends": {"u3": {"userId": "u3", "displayName": "Ba mới", "isFr": 1,
                        "lastUpdateTime": 222}},
                    "nonefriends": {},
                    "phonebook_version": 7,
                })),
            );
        },
    );
    h.run_until("the changed friend", |s, _| {
        s.conversation(&u3()).is_some_and(|c| c.name == "Ba mới")
    });
    let sent = h.requests_to(&url::<VerifyFriends>(), 1);
    let p = params(&sent[0]);
    assert_eq!(p["friend_pversion_map"], json!(["u3_111"]));
    assert_eq!(p["phonebook_version"], 0);
    assert!(h.http.requests_to(&url::<GetFriends>()).is_empty());
    // The new version and stamp are stored.
    let deadline = Instant::now() + WAIT;
    loop {
        let v: Value =
            serde_json::from_slice(&fs::read(list_cache_file(h.dir.path())).unwrap()).unwrap();
        if v["phonebook_version"] == 7 && v["friends"][0]["displayName"] == "Ba mới" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the verified list was not stored"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_failed_verification_keeps_the_stored_friends() {
    let device = device();
    let mut h = warm(
        stored_session(&device),
        &aged_cache(30 * HOUR),
        None,
        |http| {
            last_msgs_reply(http);
            http.push_ok(&url::<VerifyFriends>(), 500, "boom");
        },
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert_eq!(h.state.conversation(&u3()).unwrap().name, "Ba");
    assert!(h.http.requests_to(&url::<GetFriends>()).is_empty());
}

#[test]
fn a_recently_verified_friend_list_makes_no_call() {
    let device = device();
    let mut h = warm(
        stored_session(&device),
        &aged_cache(2 * HOUR),
        None,
        last_msgs_reply,
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    assert!(h.http.requests_to(&url::<VerifyFriends>()).is_empty());
    assert!(h.http.requests_to(&url::<GetFriends>()).is_empty());
}

fn stored_labels(version: i64) -> VersionCache {
    let mut cache = VersionCache::new();
    cache.labels = serde_json::to_value(Labels {
        label_data: JsonString(vec![LabelItem {
            id: 1,
            text: "Việc".into(),
            ..LabelItem::default()
        }]),
        version,
        last_update_time: IntOrStr::Int(1_700_000_000_000),
        ..Labels::default()
    })
    .ok();
    cache
}

/// `convlabel/get` answers an empty list at `version` (a route, as the harness's default is).
fn labels_route(http: &ScriptedTransport, version: i64) {
    http.route(&url::<GetLabels>(), move |_| {
        Ok(reply(encrypted(
            &json!({"labelData": "[]", "version": version, "lastUpdateTime": 1}),
        )))
    });
}

fn labels_loaded(seen: &[ClientEvent]) -> Option<(usize, i64)> {
    seen.iter().find_map(|e| match e {
        ClientEvent::List(ListEvent::LabelsLoaded { labels, version }) => {
            Some((labels.len(), *version))
        }
        _ => None,
    })
}

#[test]
fn labels_are_not_fetched_while_the_server_version_is_not_ahead() {
    let device = device();
    let mut session = stored_session(&device);
    session.created_at = now_ms(); // a login of this run: its `extra_ver` is believed
    session.extra_ver = Some(json!({"conv_label": 3, "phonebook": -1}));
    let mut h = warm(session, &aged_cache(HOUR), Some(stored_labels(3)), |http| {
        last_msgs_reply(http);
    });
    h.run_until("the stored labels", |_, seen| {
        labels_loaded(seen) == Some((1, 3))
    });
    assert!(h.http.requests_to(&url::<GetLabels>()).is_empty());
}

#[test]
fn labels_are_fetched_when_the_server_version_is_ahead_or_unknown() {
    for extra in [Some(json!({"conv_label": 4})), None] {
        let device = device();
        let mut session = stored_session(&device);
        session.created_at = now_ms();
        session.extra_ver = extra;
        let mut h = warm(session, &aged_cache(HOUR), Some(stored_labels(3)), |http| {
            last_msgs_reply(http);
            labels_route(http, 4);
        });
        h.run_until("the fetched labels", |_, seen| {
            labels_loaded(seen) == Some((0, 4))
        });
        assert_eq!(h.http.requests_to(&url::<GetLabels>()).len(), 1);
    }
}

#[test]
fn an_old_logins_versions_are_not_believed() {
    let device = device();
    let mut session = stored_session(&device);
    session.created_at = 1; // long ago
    session.extra_ver = Some(json!({"conv_label": 3}));
    let mut h = warm(session, &aged_cache(HOUR), Some(stored_labels(3)), |http| {
        last_msgs_reply(http);
        labels_route(http, 3);
    });
    h.run_until("the fetched labels", |_, seen| {
        labels_loaded(seen) == Some((0, 3))
    });
    assert_eq!(h.http.requests_to(&url::<GetLabels>()).len(), 1);
}

#[test]
fn a_failed_label_read_shows_the_stored_labels() {
    let device = device();
    let mut h = warm(
        stored_session(&device),
        &aged_cache(HOUR),
        Some(stored_labels(3)),
        |http| {
            last_msgs_reply(http);
            http.route(&url::<GetLabels>(), |_| {
                Ok(HttpResponse {
                    status: 500,
                    body: "boom".into(),
                })
            });
        },
    );
    h.run_until("the stored labels", |_, seen| {
        labels_loaded(seen) == Some((1, 3))
    });
}

#[test]
fn signing_out_removes_the_settings_cache() {
    let (mut h, _conn) = restored();
    // The cache is written after each read of the login; wait for the one that holds the labels.
    let deadline = Instant::now() + WAIT;
    loop {
        let stored = fs::read(settings_file(h.dir.path()))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if stored.is_some_and(|v| v["labels"].is_object()) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the labels read at login were not stored"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    h.send(Command::Logout);
    h.run_until("signed out", |s, _| s.account().is_none());
    let deadline = Instant::now() + WAIT;
    while settings_file(h.dir.path()).exists() {
        assert!(Instant::now() < deadline, "the cache stayed after sign-out");
        std::thread::sleep(Duration::from_millis(5));
    }
}
