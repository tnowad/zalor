use super::*;
use crate::api::unverified::*;

#[tokio::test]
async fn send_text() {
    let call = SendText {
        client_id: 5,
        ..SendText::new("u1", "hi")
    };
    let (r, sent) = typed(&call, json!({"msgId": 9})).await;
    expect::<SendText>(
        &sent,
        &["zpw_ver", "zpw_type", "nretry"],
        &["message", "clientId", "imei", "ttl", "toid"],
    );
    assert_eq!(r.msg_id, "9");
}

#[tokio::test]
async fn stickers() {
    let s = StickerRef {
        id: 1,
        cate_id: 2,
        kind: 7,
    };
    let sticker_keys = [
        "stickerId",
        "cateId",
        "type",
        "clientId",
        "imei",
        "zsource",
        "ttl",
    ];
    let (_, sent) = roundtrip(
        &SendSticker {
            sticker: s,
            source: StickerSource::default(),
            client_id: 5,
            toid: "u1".into(),
        },
        json!({"msgId": "1"}),
    )
    .await;
    let nretry = ["zpw_ver", "zpw_type", "nretry"];
    expect::<SendSticker>(&sent, &nretry, &[&sticker_keys[..], &["toid"]].concat());
    let (_, sent) = roundtrip(
        &SendGroupSticker {
            sticker: s,
            source: StickerSource::default(),
            client_id: 5,
            grid: "g1".into(),
        },
        json!({"msgId": "1"}),
    )
    .await;
    expect::<SendGroupSticker>(&sent, &nretry, &[&sticker_keys[..], &["grid"]].concat());
    assert_eq!(sent.plain.as_ref().unwrap().get("ttl"), Some(&json!(0)));
    assert_eq!(
        sent.plain.as_ref().unwrap().get("zsource"),
        Some(&json!(101))
    );
    // A suggested sticker carries the typed keyword between `zsource` and `ttl`, a panel
    // pick its panel's source (STICKER_EMOJI_PANEL, 105).
    let (_, sent) = roundtrip(
        &SendSticker {
            sticker: s,
            source: StickerSource {
                zsource: 105,
                suggest_keyword: Some("hello".into()),
            },
            client_id: 5,
            toid: "u1".into(),
        },
        json!({"msgId": "1"}),
    )
    .await;
    let mut keys = sticker_keys.to_vec();
    keys.insert(6, "suggestKeyword");
    expect::<SendSticker>(&sent, &nretry, &[&keys[..], &["toid"]].concat());
    let plain = sent.plain.as_ref().unwrap();
    assert_eq!(plain.get("zsource"), Some(&json!(105)));
    assert_eq!(plain.get("suggestKeyword"), Some(&json!("hello")));
}

#[tokio::test]
async fn typing_reactions_and_undo() {
    let (_, sent) = roundtrip(&UserTyping::new("u1"), Value::Null).await;
    expect::<UserTyping>(&sent, POST_Q, &["toid", "destType", "imei"]);
    assert_eq!(
        sent.plain.as_ref().unwrap().get("destType"),
        Some(&json!(DEST_TYPE_USER))
    );
    assert_eq!(DEST_TYPE_USER, 3);

    let target = msg_ref(&"10".into(), &"11".into(), ClientMsgType::Photo).unwrap();
    let reaction = Reaction {
        icon: "/-heart".into(),
        r_type: 5,
        source: 6,
    };
    let (r, sent) = typed(
        &React {
            target: target.clone(),
            reaction: reaction.clone(),
            client_id: 5,
            toid: "u1".into(),
        },
        json!({"msgIds": "[10]"}),
    )
    .await;
    expect::<React>(&sent, POST_Q, &["react_list", "toid"]);
    assert_eq!(r.msg_ids, json!("[10]"));
    // The item keeps PC's `message, clientId` order; the inner `message`
    // JSON keeps PC's order, `gMsgID` a string, `msgType` the target's
    // client type.
    assert_eq!(
        sent.plain_text.as_deref(),
        Some(
            r#"{"react_list":[{"message":"{\"rMsg\":[{\"gMsgID\":\"10\",\"cMsgID\":11,\"msgType\":2}],\"rIcon\":\"/-heart\",\"rType\":5,\"source\":6}","clientId":5}],"toid":"u1"}"#
        )
    );
    let (_, sent) = roundtrip(
        &GroupReact {
            target,
            reaction,
            client_id: 5,
            grid: "g1".into(),
        },
        json!({}),
    )
    .await;
    expect::<GroupReact>(&sent, POST_Q, &["react_list", "grid", "imei"]);
    assert!(
        sent.plain_text
            .as_deref()
            .unwrap()
            .starts_with(r#"{"react_list":[{"message":"#)
    );
    assert!(
        sent.plain_text
            .as_deref()
            .unwrap()
            .contains(r#","clientId":5}],"grid":"g1""#)
    );

    let (r, sent) = typed(
        &Undo {
            msg_id: "10".into(),
            client_id: 5,
            cli_msg_id_undo: "11".into(),
            toid: "u1".into(),
        },
        json!({"status": 0}),
    )
    .await;
    expect::<Undo>(
        &sent,
        POST_Q,
        &["msgId", "toid", "clientId", "cliMsgIdUndo"],
    );
    assert_eq!(r.status, 0);
    let (_, sent) = roundtrip(
        &GroupUndo {
            msg_id: "10".into(),
            client_id: 5,
            cli_msg_id_undo: "11".into(),
            grid: "g1".into(),
        },
        json!({"status": 0}),
    )
    .await;
    expect::<GroupUndo>(
        &sent,
        POST_Q,
        &[
            "msgId",
            "grid",
            "clientId",
            "visibility",
            "cliMsgIdUndo",
            "imei",
        ],
    );
    assert!(is_undo_refused(&crate::Error::api(211, "x", None)));
    assert!(!is_undo_refused(&crate::Error::api(212, "x", None)));
}

#[test]
fn client_msg_types() {
    let codes: Vec<_> = ["webchat", "chat.photo", "chat.sticker", "share.file"]
        .iter()
        .map(|t| ClientMsgType::from_wire(t).unwrap().code())
        .collect();
    assert_eq!(codes, [1, 2, 4, 19]);
    assert_eq!(ClientMsgType::from_wire("chat.recommended"), None);
    let m = UserMsg {
        msg_id: "7".into(),
        cli_msg_id: "8".into(),
        msg_type: "chat.sticker".into(),
        ..Default::default()
    };
    let t = ReactTarget::for_message(&m).unwrap();
    assert_eq!((t.msg_id.as_str(), t.cli_msg_id), ("7", 8));
    assert_eq!(t.msg_type, ClientMsgType::Sticker);
    assert!(msg_ref(&"".into(), &"x".into(), ClientMsgType::Text).is_none());
}

fn peer_msg(n: u64) -> UserMsg {
    UserMsg {
        msg_id: n.into(),
        cli_msg_id: (n + 1).into(),
        msg_type: "webchat".into(),
        uid_from: "u1".into(),
        id_to: "me".into(),
        ts: "1700".into(),
        cmd: 501,
        st: 3,
        at: 5,
        ..Default::default()
    }
}

#[tokio::test]
async fn seen_v2() {
    let mut own = peer_msg(20);
    own.id_to = "u1".into();
    own.extra
        .insert("originMsgType".into(), json!("chat.photo"));
    let calls = SeenV2::batches("u1", &[peer_msg(10), own]);
    assert_eq!(calls.len(), 1);
    let (_, sent) = roundtrip(&calls[0], json!({})).await;
    expect::<SeenV2>(
        &sent,
        &["zpw_ver", "zpw_type", "nretry"],
        &["msgInfos", "imei"],
    );
    let plain = sent.plain.as_ref().unwrap();
    assert_eq!(
        plain.get("msgInfos"),
        Some(&json!(
            r#"{"data":[{"cmi":"11","gmi":"10","si":"u1","di":"me","mt":"webchat","st":3,"at":5,"cmd":501,"ts":"1700"},{"cmi":"21","gmi":"20","si":"u1","di":"0","mt":"chat.photo","st":3,"at":5,"cmd":501,"ts":"1700"}],"senderId":"u1"}"#
        ))
    );
    assert!(plain.get("imei").is_some());

    let many: Vec<_> = (0..=(MAX_SEEN_ITEMS as u64)).map(peer_msg).collect();
    let calls = SeenV2::batches("u1", &many);
    let sizes: Vec<_> = calls.iter().map(|c| c.msg_infos.data.len()).collect();
    assert_eq!(sizes, [MAX_SEEN_ITEMS, 1]);
}

#[tokio::test]
async fn user_delivered() {
    let (_, sent) = roundtrip(&UserDelivered::delivered(&[peer_msg(10)]), json!({})).await;
    expect::<UserDelivered>(&sent, POST_Q, &["msgInfos"]);
    assert_eq!(
        sent.plain.as_ref().unwrap().get("msgInfos"),
        Some(&json!(
            r#"{"seen":0,"data":[{"cmi":"11","gmi":"10","si":"u1","di":"me","mt":"webchat","st":3,"at":5,"cmd":501,"ts":"1700"}]}"#
        ))
    );
}
