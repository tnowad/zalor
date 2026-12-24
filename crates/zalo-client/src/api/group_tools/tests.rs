use crate::api::types::JsonString;
use crate::hosts::DomainType;
use crate::http::{ClientInfo, Method};
use serde_json::json;

use super::*;

const IMEI: &str = "imei-test";

fn info() -> ClientInfo {
    ClientInfo::new(IMEI, "box")
}

fn keys<C: ApiCall>(call: &C) -> Vec<String> {
    call.params(&info())
        .expect("params")
        .keys()
        .map(str::to_owned)
        .collect()
}

fn json<C: ApiCall>(call: &C) -> String {
    call.params(&info()).expect("params").to_json()
}

#[test]
fn create_poll_shape() {
    let call = CreatePoll::new(
        "123",
        PollSettings {
            question: " Ăn gì? ".into(),
            options: vec!["Phở".into(), "Bún".into()],
            allow_multi_choices: true,
            allow_add_new_option: true,
            hide_vote_preview: true,
            is_anonymous: false,
            expired_time: 1_800_000_000_000,
            pin: true,
        },
    );
    assert_eq!(CreatePoll::METHOD, Method::Post);
    assert_eq!(CreatePoll::DOMAIN, DomainType::GroupPoll);
    assert_eq!(
        json(&call),
        r#"{"group_id":"123","question":"Ăn gì?","options":["Phở","Bún"],"expired_time":1800000000000,"pinAct":true,"allow_multi_choices":true,"allow_add_new_option":false,"is_hide_vote_preview":true,"is_anonymous":false,"poll_type":0,"src":1,"imei":"imei-test"}"#
    );
}

#[test]
fn vote_and_option_shapes() {
    let vote = VotePoll {
        poll_id: 42,
        option_ids: vec![1, 3],
    };
    assert_eq!(VotePoll::METHOD, Method::Get);
    assert_eq!(
        json(&vote),
        r#"{"poll_id":42,"option_ids":[1,3],"imei":"imei-test"}"#
    );
    let unvote = VotePoll {
        poll_id: 42,
        option_ids: vec![],
    };
    assert_eq!(
        json(&unvote),
        r#"{"poll_id":42,"option_ids":[],"imei":"imei-test"}"#
    );
    let add = AddPollOptions {
        poll_id: 42,
        new_options: vec![NewPollOption {
            voted: true,
            content: "Cơm".into(),
        }],
        voted_option_ids: vec![1],
    };
    assert_eq!(
        json(&add),
        r#"{"poll_id":42,"new_options":"[{\"voted\":true,\"content\":\"Cơm\"}]","voted_option_ids":[1]}"#
    );
    assert_eq!(keys(&LockPoll { poll_id: 1 }), ["poll_id", "imei"]);
    assert_eq!(keys(&GetPollDetail { poll_id: 1 }), ["poll_id", "imei"]);
    assert_eq!(LockPoll::PATH, "/api/poll/end");
}

#[test]
fn note_and_reminder_topic_shapes() {
    let note = CreateTopic::new("9", TopicDraft::note("Quy định nhóm", true));
    assert_eq!(
        json(&note),
        r#"{"grid":"9","type":0,"color":-16777216,"emoji":"","startTime":-1,"duration":-1,"params":"{\"title\":\"Quy định nhóm\"}","repeat":0,"src":1,"imei":"imei-test","pinAct":1}"#
    );
    let mut draft = TopicDraft::reminder("Họp", "⏰", 1_700_000_000_000, REPEAT_WEEKLY);
    draft.pin_act = PIN_KEEP;
    let update = UpdateTopic {
        group_id: "9".into(),
        topic_id: "77".into(),
        draft,
    };
    assert_eq!(
        keys(&update),
        [
            "grid",
            "type",
            "color",
            "emoji",
            "startTime",
            "duration",
            "params",
            "topicId",
            "repeat",
            "imei",
            "repeatRule",
            "onlyMe",
            "pinAct"
        ]
    );
    let params = update.params(&info()).unwrap();
    assert_eq!(params.get("repeat"), Some(&json!(2)));
    assert_eq!(params.get("pinAct"), Some(&json!(2)));
    assert_eq!(
        keys(&RemoveTopic {
            group_id: "9".into(),
            topic_id: "77".into()
        }),
        ["grid", "topicId", "imei"]
    );
}

#[test]
fn custom_repeats_and_only_me_go_as_pc_sends_them() {
    let draft = TopicDraft::reminder("Họp", "⏰", 1_700_000_000_000, REPEAT_WEEKLY)
        .with_rule("RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,FR;", true);
    let params = CreateTopic::new("9", draft).params(&info()).unwrap();
    assert_eq!(
        params.get("params"),
        Some(&json!(r#"{"title":"Họp","onlyMe":1}"#))
    );
    assert_eq!(
        params.get("repeatRule"),
        Some(&json!(r#"["RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,FR;"]"#))
    );
    assert_eq!(params.get("onlyMe"), Some(&json!(1)));
}

#[test]
fn reminder_lists_match_the_capture() {
    // Capture web-1: objectData {group_id, board_type:1, page:1, count:99, last_id:0,
    // last_type:0}, then imei.
    let call = ListGroupReminders::new("5");
    assert_eq!(ListGroupReminders::METHOD, Method::Get);
    assert_eq!(
        json(&call),
        r#"{"objectData":"{\"group_id\":\"5\",\"board_type\":1,\"page\":1,\"count\":99,\"last_id\":0,\"last_type\":0}","imei":"imei-test"}"#
    );
    assert_eq!(
        json(&ListUserReminders::new("7")),
        r#"{"objectData":"{\"uid\":\"7\",\"board_type\":1,\"page\":1,\"count\":99,\"last_id\":0,\"last_type\":0}"}"#
    );
    assert_eq!(
        keys(&ListPinTopics {
            group_id: "5".into(),
            board_version: 0
        }),
        ["groupId", "boardVersion", "imei"]
    );
}

#[test]
fn user_reminder_shapes() {
    let draft = UserReminderDraft {
        to_uid: "7".into(),
        color: REMINDER_COLOR,
        emoji: "⏰".into(),
        start_time: 1_700_000_000_000,
        title: "Gọi mẹ".into(),
        repeat: REPEAT_DAILY,
        rule: String::new(),
        only_me: false,
    };
    let create = CreateUserReminder {
        draft: draft.clone(),
        creator_uid: "1".into(),
        src: SRC_CHAT_BAR,
    };
    assert_eq!(
        json(&create),
        r#"{"objectData":"{\"toUid\":\"7\",\"creatorUid\":\"1\",\"type\":0,\"color\":-16245706,\"emoji\":\"⏰\",\"startTime\":1700000000000,\"duration\":-1,\"params\":{\"title\":\"Gọi mẹ\"},\"needPin\":false,\"repeat\":1,\"repeatRule\":\"\",\"onlyMe\":0,\"src\":1}","imei":"imei-test"}"#
    );
    let update = UpdateUserReminder {
        reminder_id: "r1".into(),
        creator_uid: "1".into(),
        draft,
    };
    let object = update.params(&info()).unwrap();
    let object = object.get("objectData").and_then(Value::as_str).unwrap();
    assert!(
        object.ends_with(r#""repeat":1,"repeatRule":"","onlyMe":0,"reminderId":"r1"}"#),
        "{object}"
    );
    assert_eq!(
        keys(&RemoveUserReminder {
            uid: "7".into(),
            reminder_id: "r1".into()
        }),
        ["uid", "reminderId"]
    );
}

#[test]
fn respond_and_pin_shapes() {
    assert_eq!(
        json(&RespondReminder {
            group_id: "9".into(),
            response: EVENT_ACCEPT,
            event_id: "77".into()
        }),
        r#"{"grid":"9","type":1,"eventId":"77","imei":"imei-test"}"#
    );
    assert_eq!(
        keys(&ListReminderResponses {
            event_id: "77".into()
        }),
        ["eventId"]
    );
    assert_eq!(
        json(&PinTopic {
            group_id: "9".into(),
            topic_id: "77".into(),
            kind: TOPIC_TEXT
        }),
        r#"{"grid":"9","topicId":"77","type":0}"#
    );
    assert_eq!(
        json(&UnpinTopic {
            group_id: "9".into(),
            topic: TopicRef {
                topic_id: "77".into(),
                topic_type: TOPIC_POLL
            },
            board_version: 3
        }),
        r#"{"grid":"9","imei":"imei-test","topic":{"topicId":"77","topicType":3},"boardVersion":3}"#
    );
}

#[test]
fn poll_detail_parses_leniently() {
    let poll: PollDetail = super::super::from_value_lenient(json!({
        "creator": "100", "question": "Q", "joined": 1, "closed": false,
        "poll_id": "42", "allow_multi_choices": true, "allow_add_new_option": 0,
        "is_anonymous": false, "poll_type": 0, "created_time": 1, "updated_time": 2,
        "expired_time": 0, "is_hide_vote_preview": null, "num_vote": 3,
        "options": [
            {"content": "A", "votes": 2, "voted": true, "voters": ["100", 200], "option_id": 1},
            {"content": "B", "votes": 1, "voted": false, "voters": ["300"], "option_id": 2}
        ]
    }))
    .unwrap();
    assert_eq!(poll.poll_id, 42);
    assert!(poll.joined && !poll.allow_add_new_option && !poll.is_hide_vote_preview);
    assert_eq!(poll.options[0].voters[1].as_str(), "200");
    assert_eq!(poll.options[1].option_id, 2);
}

#[test]
fn board_and_topics_parse() {
    let list: BoardList = super::super::from_value_lenient(json!({
        "count": 3,
        "items": [
            {"boardType": 3, "data": {"poll_id": 5, "question": "Q", "options": []}},
            {"boardType": 1, "data": {"id": "11", "type": 0, "params": "{\"title\":\"Note\"}",
                "startTime": -1, "creatorId": "1", "editTime": 9}},
            {"boardType": 2, "data": {"id": "12", "type": 2, "params": "{\"title\":\"msg\"}"}},
            {"boardType": 9, "data": {}}
        ]
    }))
    .unwrap();
    let c = list.contents();
    assert_eq!(c.polls[0].poll_id, 5);
    assert_eq!(c.notes[0].title(), "Note");
    assert!(!c.notes[0].is_reminder());
    assert_eq!(c.pinned_messages.len(), 1);
    assert_eq!(c.other, 1);

    let reminders: JsonString<Vec<Topic>> = super::super::from_value_lenient(json!(
        "[{\"id\":\"8\",\"type\":0,\"emoji\":\"⏰\",\"startTime\":1700000000000,\"repeat\":2,\
              \"params\":\"{\\\"title\\\":\\\"Họp\\\"}\",\"groupId\":\"9\",\
              \"responseMem\":{\"acceptMember\":2,\"rejectMember\":1,\"myResp\":1}}]"
    ))
    .unwrap();
    let r = &reminders[0];
    assert_eq!(r.title(), "Họp");
    assert!(r.is_reminder());
    assert_eq!(r.repeat, REPEAT_WEEKLY);
    assert_eq!(r.response_mem.as_ref().unwrap().my_resp, EVENT_ACCEPT);

    // The live listReminder shape (2026-12-06): `params` is an object, `repeatRule` and
    // `repeatData` arrays, `onlyMe` a number.
    let live: JsonString<Vec<Topic>> = super::super::from_value_lenient(json!(
        "[{\"color\":-16245706,\"createTime\":1,\"creatorId\":\"7\",\"duration\":-1,\
              \"editTime\":2,\"editorId\":\"7\",\"emoji\":\"⏰\",\"eventType\":0,\"groupId\":\"9\",\
              \"id\":\"8\",\"onlyMe\":0,\"params\":{\"title\":\"Họp\",\"setTitle\":true},\
              \"repeat\":0,\"repeatData\":[],\"repeatInfo\":{\"list_ts\":[]},\"repeatRule\":[],\
              \"responseMem\":{\"acceptMember\":0,\"myResp\":0,\"rejectMember\":0},\
              \"startTime\":1700000000000,\"type\":0}]"
    ))
    .unwrap();
    assert_eq!(live[0].title(), "Họp");
    assert!(live[0].is_reminder());

    let user: UserReminder = super::super::from_value_lenient(json!({
        "reminderId": "r1", "creatorUid": "1", "toUid": "7", "startTime": 5,
        "params": {"title": "Gọi", "setTitle": true}, "repeat": 0
    }))
    .unwrap();
    assert_eq!(user.params.title, "Gọi");
    assert_eq!(user.params.extra.get("setTitle"), Some(&json!(true)));
}
