use serde_json::json;

use super::*;
use crate::http::Target;

fn info() -> ClientInfo {
    let mut info = ClientInfo::new("imei-test", "box");
    info.language = "vi".into();
    info
}

fn msg(msg_type: &str, content: Value) -> GroupMsg {
    GroupMsg {
        msg_type: msg_type.into(),
        content,
        ..GroupMsg::default()
    }
}

#[test]
fn forward_type_codes_follow_the_bundle() {
    let codes: Vec<i64> = [
        ForwardKind::File,
        ForwardKind::Photo,
        ForwardKind::Voice,
        ForwardKind::Gif,
        ForwardKind::Video,
        ForwardKind::Contact,
        ForwardKind::Location,
        ForwardKind::Text,
        ForwardKind::Sticker,
        ForwardKind::Link,
    ]
    .iter()
    .map(|k| k.code())
    .collect();
    assert_eq!(codes, (1..=10).collect::<Vec<_>>());
}

#[test]
fn text_forward_payload() {
    let item = forward_item(&msg("webchat", json!("xin chào"))).unwrap();
    assert_eq!(item.kind, ForwardKind::Text);
    assert_eq!(item.info, json!({"message": "xin chào"}));
    let call = ForwardUsers {
        item,
        targets: ForwardTarget::many(&["10".into(), "11".into()], 1_700_000_000_000),
    };
    let req = call.request(&info());
    assert_eq!(req.method, Method::Post);
    assert_eq!(
        req.target,
        Target::Domain(DomainType::File, "/api/message/mforward".into())
    );
    let p = req.params.unwrap();
    assert_eq!(
        p.to_json(),
        r#"{"toIds":[{"clientId":"1700000000000","toUid":"10","ttl":0},{"clientId":"1700000000001","toUid":"11","ttl":0}],"imei":"imei-test","ttl":0,"msgType":"8","totalIds":2,"msgInfo":"{\"message\":\"xin chào\"}"}"#
    );
}

#[test]
fn group_forward_uses_grids_and_no_imei() {
    let item = forward_item(&msg("webchat", json!("hi"))).unwrap();
    let call = ForwardGroups {
        item,
        targets: ForwardTarget::many(&["77".into()], 5),
    };
    let req = call.request(&info());
    assert_eq!(
        req.target,
        Target::Domain(DomainType::File, "/api/group/mforward".into())
    );
    let json = req.params.unwrap().to_json();
    assert!(json.starts_with(r#"{"grids":[{"clientId":"5","grid":"77","ttl":0}],"ttl":0"#));
    assert!(!json.contains("imei"));
}

#[test]
fn media_and_card_forward_payloads() {
    let photo = forward_item(&msg(
        "chat.photo",
        json!({"title": "cap", "href": "https://x/o.jpg", "thumb": "https://x/t.jpg",
               "params": "{\"hd\":\"https://x/hd.jpg\",\"width\":640,\"height\":480}"}),
    ))
    .unwrap();
    assert_eq!(photo.kind, ForwardKind::Photo);
    assert_eq!(photo.info["oriUrl"], "https://x/o.jpg");
    assert_eq!(photo.info["hdUrl"], "https://x/hd.jpg");
    assert_eq!(photo.info["width"], 640);

    let sticker = forward_item(&msg(
        "chat.sticker",
        json!({"id": 5, "catId": 2, "type": 7}),
    ))
    .unwrap();
    assert_eq!(sticker.kind, ForwardKind::Sticker);
    assert_eq!(sticker.info, json!({"emoId": 5, "catId": 2, "type": 7}));

    let file = forward_item(&msg(
        "share.file",
        json!({"title": "a.pdf", "href": "https://x/a", "params": {"fileSize": "10", "checksum": "abc"}}),
    ))
    .unwrap();
    assert_eq!(file.kind, ForwardKind::File);
    assert_eq!(file.info["fileName"], "a.pdf");
    assert_eq!(file.info["size"], "10");
    assert_eq!(file.info["fType"], 1);

    let link = forward_item(&msg(
        "chat.recommended",
        json!({"href": "https://e.com", "title": "E", "thumb": "", "description": "d"}),
    ))
    .unwrap();
    assert_eq!(link.kind, ForwardKind::Link);
    assert_eq!(link.info["link"], "https://e.com");
    assert_eq!(link.info["linkTitle"], "E");

    let contact = forward_item(&msg(
        "chat.recommended",
        json!({"action": "recommened.user", "title": "Lan", "description": "42", "href": "h"}),
    ))
    .unwrap();
    assert_eq!(contact.kind, ForwardKind::Contact);
    assert_eq!(contact.info["contactUid"], "42");

    assert!(forward_item(&msg("chat.poll", json!({}))).is_none());
    assert!(forward_item(&msg("webchat", json!({"not": "text"}))).is_none());
}

#[test]
fn delete_payloads_differ_by_thread() {
    let target = DeleteTarget {
        cli_msg_id: "7".into(),
        global_msg_id: "900".into(),
        owner_id: "5".into(),
        dest_id: "10".into(),
    };
    let mut user = DeleteUserMessage::new("10", vec![target.clone()], true);
    user.client_id = 1;
    let p: Value = serde_json::from_str(&user.params(&info()).unwrap().to_json()).unwrap();
    assert_eq!(p["toid"], "10");
    assert_eq!(p["onlyMe"], 1);
    assert_eq!(p["imei"], "imei-test");
    assert_eq!(p["msgs"][0]["globalMsgId"], "900");
    assert_eq!(p["msgs"][0]["ownerId"], "5");
    let mut group = DeleteGroupMessage::new("77", vec![target], false);
    group.client_id = 2;
    let p: Value = serde_json::from_str(&group.params(&info()).unwrap().to_json()).unwrap();
    assert_eq!(p["grid"], "77");
    assert_eq!(p["onlyMe"], 0);
    assert!(p.get("imei").is_none());
    assert_eq!(
        group.request(&info()).target,
        Target::Domain(DomainType::Group, "/api/group/deletemsg".into())
    );
}

#[test]
fn invite_payload_and_refusals() {
    let call = InviteMembers {
        by_phone: Vec::new(),
        grid: "77".into(),
        members: vec!["1".into(), "2".into()],
    };
    assert_eq!(
        call.params(&info()).unwrap().to_json(),
        r#"{"grid":"77","members":["1","2"],"memberTypes":[-1,-1],"imei":"imei-test","clientLang":"vi"}"#
    );
    let r: InviteResult =
        serde_json::from_value(json!({"error_data": {"240": ["1"], "166": ["2", "3"]}})).unwrap();
    assert_eq!(r.refused(), 3);
}

#[test]
fn multi_recall_payloads_follow_the_bundle() {
    let msgs = vec![RecallTarget {
        cli_msg_id: 5,
        cli_msg_id_undo: "7".into(),
        global_msg_id: "900".into(),
    }];
    let user = MultiUndoUser {
        toid: "10".into(),
        msgs: msgs.clone(),
    };
    assert_eq!(
        user.params(&info()).unwrap().to_json(),
        r#"{"toid":"10","msgs":[{"cliMsgId":5,"cliMsgIdUndo":"7","globalMsgId":"900"}]}"#
    );
    assert_eq!(
        user.request(&info()).target,
        Target::Domain(DomainType::Chat, "/api/message/multi_undo".into())
    );
    let group = MultiUndoGroup {
        grid: "77".into(),
        msgs,
    };
    let p: Value = serde_json::from_str(&group.params(&info()).unwrap().to_json()).unwrap();
    assert_eq!(p["grid"], "77");
    assert!(p.get("imei").is_none());
    assert_eq!(
        group.request(&info()).target,
        Target::Domain(DomainType::Group, "/api/group/multi_undomsg".into())
    );
}

#[test]
fn a_caption_is_dropped_from_photos_and_videos_only() {
    let item = |kind| ForwardItem {
        kind,
        info: serde_json::json!({"title": "hello", "href": "u"}),
    };
    for kind in [ForwardKind::Photo, ForwardKind::Video] {
        let got = item(kind).without_caption();
        assert_eq!(got.info["title"], "");
        assert_eq!(got.info["href"], "u");
    }
    let file = item(ForwardKind::File);
    assert_eq!(file.clone().without_caption(), file);
}
