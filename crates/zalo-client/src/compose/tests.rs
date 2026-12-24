use super::*;
use crate::api::{ClearUnread, NumStr};
use serde_json::json;

fn msg(from: &str, to: &str, id: u64, text: &str, unread: i64) -> GroupMsg {
    from_value_lenient(json!({
        "msgId": id.to_string(), "uidFrom": from, "idTo": to, "dName": "Peer",
        "ts": (1_700_000_000_000 + id).to_string(), "content": text,
        "msgType": "webchat", "paramsExt": {"countUnread": unread}
    }))
    .unwrap()
}

#[test]
fn chats_merge_sort_and_unread() {
    let mut groups = BTreeMap::new();
    groups.insert(
        "g1".to_owned(),
        GroupInfo {
            name: "Alpha".into(),
            total_member: 4,
            ..GroupInfo::default()
        },
    );
    groups.insert(
        "g2".to_owned(),
        GroupInfo {
            name: "Beta".into(),
            ..GroupInfo::default()
        },
    );
    groups.insert("g3".to_owned(), GroupInfo::default());
    let friend: Profile =
        from_value_lenient(json!({"userId": "u9", "displayName": "Nine"})).unwrap();
    let last = LastMsgs {
        group_msgs: vec![
            msg("u9", "g1", 10, "old", 1),
            msg("u9", "g1", 12, "new", 3),
            msg("0", "g2", 11, "mine", 0),
        ],
        msgs: vec![msg("u9", "me", 20, "hey", 2), msg("0", "u7", 5, "yo", 0)],
        clear_unreads: vec![ClearUnread {
            id_to: NumStr::from("u9"),
            last_msg_id: NumStr::from(20_u64),
            ..ClearUnread::default()
        }],
        ..LastMsgs::default()
    };
    let rows = merge_chats("me", &groups, &[friend], &last);
    let order: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    // A group without a message (g3) gets no row.
    assert_eq!(order, ["u9", "g1", "g2", "u7"]);
    assert_eq!(rows[0].name, "Nine");
    assert_eq!(rows[0].unread, Some(0), "cleared by clearUnreads");
    assert!(!rows[0].responded_by_me);
    assert_eq!(rows[1].preview, "new");
    assert_eq!(rows[1].unread, Some(3));
    assert_eq!(rows[1].from, "Nine", "a friend's name wins over dName");
    assert_eq!(rows[1].from_uid, "u9");
    assert_eq!(rows[1].members, Some(4));
    assert_eq!(rows[2].from, "me");
    assert_eq!(rows[2].from_uid, "me");
    assert!(rows[2].responded_by_me);
    assert_eq!(rows[3].name, "u7");
    assert!(!rows[3].group);
}

fn chat_list() -> ChatList {
    let mut groups = BTreeMap::new();
    for (id, name) in [("11", "Alpha"), ("22", "Beta"), ("33", "Gamma")] {
        groups.insert(
            id.to_owned(),
            GroupInfo {
                name: name.into(),
                ..GroupInfo::default()
            },
        );
    }
    ChatList {
        group_ids: groups.keys().cloned().collect(),
        groups,
        friends: vec![
            from_value_lenient(json!({"userId": "f1", "displayName": "Friend"})).unwrap(),
        ],
        ..ChatList::default()
    }
}

fn activity(group: bool, id: &str, ts: u64) -> ChatRow {
    let mut r = empty_row(group, id, id);
    r.ts = Some(ts);
    r.preview = format!("msg {id}");
    r.from_uid = "x".into();
    r
}

/// Only active conversations; outdated groups and hidden chats dropped; My Documents always.
#[test]
fn finish_keeps_activity_rows_only() {
    let mut list = chat_list();
    list.state = ConvState::parse(
        &json!({"conversations": ["g22", "m1"], "otherTabConvs": [], "version": 1}),
        &json!({"pin": null, "threads": [{"thread_id": "f1", "is_group": 0}]}),
        &json!({"items": [{"id": "11", "type": 1}, {"id": "s1", "type": 0}],
                "version": 2}),
        &json!({"data": "{\"convsGroup\":[{\"id\":\"11\"}],\"convsUser\":[]}", "status": 0}),
    );
    let rows = vec![
        activity(true, "11", 100),
        activity(true, "22", 50),
        activity(true, "gone", 400),
        activity(false, "f1", 300),
        activity(false, "s1", 200),
    ];
    let names = Names::new();
    let ctx = ListContext {
        self_uid: "me",
        send2me_id: Some("cloud"),
        names: &names,
    };
    let rows = list.finish(rows, &ctx);
    let order: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    // 22 pinned first; the outdated group and the hidden friend chat are gone; My Documents
    // has no activity and comes last.
    assert_eq!(order, ["22", "s1", "11", "cloud"]);
    assert_eq!(rows[0].pin_ts, Some(1));
    assert_eq!(rows[0].name, "Beta");
    assert!(rows[1].other_tab && rows[1].stranger);
    assert!(rows[2].other_tab && rows[2].marked_unread && !rows[2].stranger);
    assert!(rows[3].send_to_me && !rows[3].stranger && !rows[3].has_message());
    assert_eq!(rows[3].name, MY_DOCUMENTS);
}

/// Non-friends are strangers unless the account wrote to them or they are official accounts.
#[test]
fn strangers_are_classified_and_collapsed() {
    let list = chat_list();
    let mut names = Names::new();
    names.insert_fetched(&FetchedNames {
        users: HashMap::from([("oa".into(), "Shop".into()), ("s2".into(), "Hai".into())]),
        groups: HashMap::new(),
        official: HashSet::from(["oa".to_owned()]),
        verified: HashSet::from(["oa".to_owned()]),
    });
    let mut answered = activity(false, "s3", 250);
    answered.responded_by_me = true;
    let rows = vec![
        activity(false, "f1", 100),
        activity(false, "oa", 200),
        activity(false, "s1", 300),
        activity(false, "s2", 400),
        answered,
    ];
    let ctx = ListContext {
        self_uid: "me",
        send2me_id: None,
        names: &names,
    };
    let rows = list.finish(rows, &ctx);
    let strangers: Vec<&str> = rows
        .iter()
        .filter(|r| r.stranger)
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(strangers, ["s2", "s1"]);
    assert_eq!(rows[0].name, "Hai", "named from looked-up profiles");
    let collapsed = collapse_strangers(rows);
    let names: Vec<&str> = collapsed.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Strangers (2)", "s3", "Shop", "Friend"]);
    assert_eq!(collapsed[0].preview, "Hai: msg s2");
    let shop = collapsed.iter().find(|r| r.id == "oa").unwrap();
    assert_eq!(shop.official, Some(true));
}

#[test]
fn verified_official_accounts() {
    // `type` in binary, third digit from the left (`isOAVerifiedByInfo`).
    assert!(oa_verified(0b101));
    assert!(oa_verified(0b111));
    assert!(!oa_verified(0b100));
    assert!(!oa_verified(0b11));
    assert!(!oa_verified(1));
    assert!(!oa_verified(0));
}

/// Sort key: pin order, then the last activity.
#[test]
fn pinned_rows_sort_first_by_pin_order() {
    let mut list = chat_list();
    list.state.pinned = vec![(false, "f1".into()), (true, "33".into())];
    let rows = vec![
        activity(true, "11", 900),
        activity(true, "33", 10),
        activity(false, "f1", 5),
    ];
    let names = Names::new();
    let ctx = ListContext {
        self_uid: "me",
        send2me_id: None,
        names: &names,
    };
    let order: Vec<String> = list.finish(rows, &ctx).into_iter().map(|r| r.id).collect();
    assert_eq!(order, ["f1", "33", "11"]);
}

#[test]
fn list_previews_use_labels() {
    let m = |kind: &str, content: Value| -> GroupMsg {
        from_value_lenient(json!({"msgType": kind, "content": content})).unwrap()
    };
    assert_eq!(m("webchat", json!("hi\nthere")).list_preview(false), "hi");
    assert_eq!(
        m("chat.photo", json!({"title": "", "href": "https://x"})).list_preview(false),
        "[Image]"
    );
    assert_eq!(
        m("chat.sticker", json!({"id": 1})).list_preview(true),
        "[Sticker]"
    );
    assert_eq!(
        m("share.file", json!({"title": "a.pdf"})).list_preview(false),
        "[File] a.pdf"
    );
    let call = |action: &str| m("chat.recommended", json!({"action": action}));
    assert_eq!(
        call("recommened.misscall").list_preview(false),
        "Missed call"
    );
    assert_eq!(
        call("recommened.calltime").list_preview(true),
        "Outgoing call"
    );
    assert_eq!(
        call("recommened.calltime").list_preview(false),
        "Incoming call"
    );
    assert_eq!(
        m(
            "chat.recommended",
            json!({"action": "recommened.link", "title": "Site"})
        )
        .list_preview(false),
        "[Link] Site"
    );
    assert_eq!(
        m("chat.voice", json!({})).list_preview(false),
        "[Voice message]"
    );
}

#[test]
fn names_ask_once() {
    let mut n = Names::new();
    n.insert_user("1", "One");
    let (u, g) = n.take_missing(["1", "2", "0", "2"], ["g"]);
    assert_eq!((u, g), (vec!["2".to_owned()], vec!["g".to_owned()]));
    let (u, g) = n.take_missing(["2"], ["g"]);
    assert!(u.is_empty() && g.is_empty());
    n.insert_fetched(&FetchedNames {
        users: HashMap::from([("2".into(), "Two".into())]),
        groups: HashMap::new(),
        ..FetchedNames::default()
    });
    assert_eq!(n.user("2"), Some("Two"));
    assert!(!n.insert_user("2", "Two"));
    n.retry_unknown();
    assert_eq!(n.take_missing([], ["g"]).1, vec!["g".to_owned()]);
}

/// When an empty `getrecentv2` page is followed (the live response flags).
#[test]
fn empty_history_pages_are_followed_like_the_pc_client() {
    let page = |msgs: Vec<GroupMsg>, has_more: i64, is_filtered: i64, last: &str| GroupRecent {
        group_msgs: msgs,
        has_more,
        is_filtered,
        last_msg_id: NumStr::new(last),
        ..GroupRecent::default()
    };
    assert_eq!(retry_cursor(&page(vec![], 1, 0, "40"), None), Some("40"));
    // Filtered is final; so are no-more, a page with messages and a cursor that did not move.
    assert_eq!(retry_cursor(&page(vec![], 1, 1, "40"), None), None);
    assert_eq!(retry_cursor(&page(vec![], 0, 0, "40"), None), None);
    assert_eq!(
        retry_cursor(&page(vec![msg("1", "g", 3, "x", 0)], 1, 0, "40"), None),
        None
    );
    assert_eq!(retry_cursor(&page(vec![], 1, 0, "40"), Some("40")), None);
    assert_eq!(retry_cursor(&page(vec![], 1, 0, "0"), None), None);
}

#[test]
fn a_failed_optional_list_falls_back_to_the_stored_copy() {
    let mut kept = None;
    let fail = || Err(crate::error::Error::Storage("down".into()));
    assert_eq!(optional_kept("x", fail(), &mut kept), Value::Null);
    assert_eq!(optional_kept("x", Ok(json!([1])), &mut kept), json!([1]));
    assert_eq!(kept, Some(json!([1])));
    assert_eq!(optional_kept("x", fail(), &mut kept), json!([1]));
    assert_eq!(kept, Some(json!([1])), "a failure does not empty it");
}
