//! Pinned-message calls and events (`api::pins`): request shapes from the PC bundle.

use super::*;
use crate::api::pins::*;

fn text_msg() -> GroupMsg {
    from_value_lenient(json!({
        "msgId": "900", "cliMsgId": "1700000000001", "uidFrom": "0", "idTo": "g1",
        "dName": "Me", "msgType": "webchat", "content": "hello", "ts": "1700000000002"
    }))
    .unwrap()
}

#[tokio::test]
async fn group_pin_list() {
    let data = json!({
        "items": [
            {"id": "t1", "type": 2, "emoji": "\u{1F4CC}", "color": -16_777_216,
             "creatorId": "42", "createTime": 1_700_000_000_500_i64,
             "params": json!({"client_msg_id": "1", "global_msg_id": "900", "senderUid": "7",
                              "senderName": "An", "title": "hello", "msg_type": 1}).to_string()},
            {"id": "t2", "type": 0, "params": "{\"title\":\"note\"}"}
        ],
        "boardVersion": 12, "pinLimit": 10
    });
    let (r, sent) = typed(&GetGroupPins::new("g1"), data).await;
    expect::<GetGroupPins>(&sent, GET_Q, &["groupId", "boardVersion", "imei"]);
    assert_eq!(
        sent.plain.as_ref().unwrap().get("boardVersion"),
        Some(&json!(0))
    );
    assert_eq!((r.board_version, r.pin_limit), (12, 10));
    assert_eq!(r.items.len(), 2);
    let t = &r.items[0];
    assert!(t.is_message() && !r.items[1].is_message());
    let p = t.params.as_ref().unwrap();
    assert_eq!(p.global_msg_id, "900");
    assert_eq!(p.sender_uid, "7");
    assert_eq!(p.title, "hello");
    assert_eq!(p.msg_type.as_i64(), Some(cli_msg_type::TEXT));
    assert_eq!(t.creator_id, "42");
}

#[tokio::test]
async fn group_pin_and_unpin() {
    let call = PinGroupMessage::new("g1", &text_msg(), "me");
    let answer = json!({"id": "t9", "type": 2,
                        "params": "{\"global_msg_id\":\"900\",\"title\":\"hello\"}"});
    let (topic, sent) = typed(&call, answer).await;
    expect::<PinGroupMessage>(
        &sent,
        POST_Q,
        &[
            "grid",
            "type",
            "color",
            "emoji",
            "startTime",
            "duration",
            "params",
            "repeat",
            "imei",
            "pinAct",
        ],
    );
    let plain = sent.plain.as_ref().unwrap();
    assert_eq!(plain.get("type"), Some(&json!(2)));
    assert_eq!(plain.get("color"), Some(&json!(DEFAULT_TOPIC_COLOR)));
    assert_eq!(plain.get("emoji"), Some(&json!("\u{1F4CC}")));
    assert_eq!(plain.get("pinAct"), Some(&json!(1)));
    // `params` is a JSON string in PC's key order; a "0" sender is the account.
    assert_eq!(
        plain.get("params"),
        Some(&json!(
            r#"{"client_msg_id":"1700000000001","global_msg_id":"900","senderUid":"me","senderName":"Me","title":"hello","msg_type":1}"#
        ))
    );
    assert_eq!(topic.id, "t9");

    let unpin = UnpinGroupTopic {
        grid: "g1".into(),
        topic: TopicRef::message("t9"),
        board_version: 13,
    };
    let (_, sent) = roundtrip(&unpin, json!({})).await;
    expect::<UnpinGroupTopic>(&sent, GET_Q, &["grid", "imei", "topic", "boardVersion"]);
    assert!(
        sent.plain_text
            .as_deref()
            .unwrap()
            .contains(r#""topic":{"topicId":"t9","topicType":2},"boardVersion":13"#)
    );
}

#[tokio::test]
async fn group_pins_are_reordered_as_one_list() {
    let call = ReorderGroupPins {
        group_id: "g1".into(),
        topics: vec![TopicRef::message("t9"), TopicRef::message("t3")],
        board_version: 13,
    };
    let (_, sent) = roundtrip(&call, json!({})).await;
    assert!(sent.plain_text.as_deref().unwrap().contains(
        r#""groupId":"g1","topics":[{"topicId":"t9","topicType":2},{"topicId":"t3","topicType":2}],"boardVersion":13"#
    ));
}

#[tokio::test]
async fn friend_pins() {
    let (r, sent) = typed(
        &GetFriendPins::new("u5"),
        json!({"data": [{"id": 3, "type": 2,
                         "params": "{\"global_msg_id\":\"900\",\"msg_type\":32,\"thumb\":\"https://t\"}"}],
               "version": 4}),
    )
    .await;
    expect::<GetFriendPins>(&sent, GET_Q, &["conversationId", "version"]);
    assert_eq!(r.version, 4);
    assert_eq!(r.data[0].id, "3");
    assert_eq!(
        r.data[0].params.as_ref().unwrap().msg_type.as_i64(),
        Some(cli_msg_type::PHOTO)
    );

    let mut photo = text_msg();
    photo.msg_type = "chat.photo".into();
    photo.content = json!({"title": "cap", "thumb": "https://t", "href": "https://big"});
    let (created, sent) = typed(
        &PinFriendMessage::new("u5", &photo, "me", 4),
        json!({"data": {"id": "8", "type": 2}, "version": 5}),
    )
    .await;
    expect::<PinFriendMessage>(
        &sent,
        GET_Q,
        &["conversationId", "topic", "version", "lang"],
    );
    let text = sent.plain_text.unwrap();
    assert!(
        text.contains(r#""topic":{"color":-16777216,"duration":-1,"emoji":"🌄","params":"#),
        "{text}"
    );
    assert!(text.contains(r#""repeat":0,"startTime":-1,"type":2,"src":-1,"pinAct":1}"#));
    assert!(text.contains(r#"\"thumb\":\"https://t\",\"title\":\"cap\",\"msg_type\":32"#));
    assert_eq!((created.data.id.as_str(), created.version), ("8", 5));

    let (_, sent) = roundtrip(
        &UnpinFriendTopics {
            conversation_id: "u5".into(),
            topics: vec![TopicRef::message("8")],
            version: 5,
            lang: "vi".into(),
        },
        json!({}),
    )
    .await;
    expect::<UnpinFriendTopics>(
        &sent,
        GET_Q,
        &["conversationId", "topics", "version", "lang"],
    );
    assert!(
        sent.plain_text
            .unwrap()
            .contains(r#""topics":[{"topicId":"8","topicType":2}]"#)
    );
}

#[test]
fn realtime_pin_events() {
    let topic = json!({"id": "t1", "type": 2,
                       "params": "{\"global_msg_id\":\"900\",\"title\":\"x\"}"});
    let Some(PinEvent::Pinned {
        group,
        thread,
        topic,
        dropped,
        version,
    }) = pin_event(
        "group",
        "new_pin_topic",
        &json!({"groupId": "g1", "topic": topic, "oldTopic": {"topicId": "t0", "topicType": 2},
                "oldBoardVersion": 3, "boardVersion": 4}),
    )
    else {
        panic!()
    };
    assert!(group);
    assert_eq!(thread, "g1");
    assert_eq!(topic.params.unwrap().global_msg_id, "900");
    assert_eq!(dropped.as_deref(), Some("t0"));
    assert_eq!(version, Some(4));

    assert_eq!(
        pin_event(
            "group",
            "unpin_topic",
            &json!({"group_id": 7, "topic": {"id": "t1", "type": 2}, "boardVersion": 5})
        ),
        Some(PinEvent::Unpinned {
            group: true,
            thread: "7".into(),
            topic_ids: vec!["t1".into()],
            version: Some(5)
        })
    );
    // 1-1: the peer's uid, a topic as a JSON string, `topics` on unpin.
    let Some(PinEvent::Pinned { group, thread, .. }) = pin_event(
        "fr",
        "pin_create",
        &json!({"conversationId": "u5", "version": 2, "topic": topic_string()}),
    ) else {
        panic!()
    };
    assert_eq!((group, thread.as_str()), (false, "u5"));
    assert_eq!(
        pin_event(
            "fr",
            "pin_unpin",
            &json!({"conversationId": "u5", "topics": [{"topicId": "8", "topicType": 2}]})
        ),
        Some(PinEvent::Unpinned {
            group: false,
            thread: "u5".into(),
            topic_ids: vec!["8".into()],
            version: None
        })
    );
    assert_eq!(
        pin_event("fr", "pin_force_sync", &json!({"conversationIds": []})),
        Some(PinEvent::Reload {
            group: false,
            threads: vec![]
        })
    );
    assert_eq!(
        pin_event("group", "reorder_pin_topic", &json!({"groupId": "g1"})),
        Some(PinEvent::Reload {
            group: true,
            threads: vec!["g1".into()]
        })
    );
    assert_eq!(pin_event("group", "join", &json!({"groupId": "g1"})), None);
    assert_eq!(pin_event("file_done", "new_pin_topic", &json!({})), None);
}

fn topic_string() -> Value {
    json!(json!({"id": "8", "type": 2, "params": {"global_msg_id": "901"}}).to_string())
}

#[test]
fn a_pin_never_carries_the_key_of_encrypted_media() {
    for (msg_type, content) in [
        (
            "chat.photo",
            json!({"thumb": "https://f/t.jpg?e2esession=SECRET", "title": "cap"}),
        ),
        (
            "chat.video.msg",
            json!({"thumb": "", "href": "https://f/v?e2esession=SECRET"}),
        ),
        (
            "chat.link",
            json!({"href": "https://f/a?e2esession=SECRET", "thumb": "", "title": "t"}),
        ),
    ] {
        let m: GroupMsg = from_value_lenient(json!({
            "msgId": "900", "cliMsgId": "1", "uidFrom": "u2", "idTo": "g1",
            "msgType": msg_type, "content": content, "ts": "1"
        }))
        .unwrap();
        let (params, _) = TopicParams::for_message(&m, "me");
        let sent = format!(
            "{:?}{}{}{:?}",
            params.extra, params.href, params.thumb, params.title
        );
        assert!(!sent.contains("SECRET"), "{msg_type}");
    }
}
