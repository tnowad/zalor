//! The row menu's account-side calls and the contact tab's marks (`api::row_actions`,
//! `api::contact_tab`): request shapes from the PC bundle, answers as the bundle reads them.

use super::*;
use crate::api::contact_tab::*;
use crate::api::row_actions::*;

#[tokio::test]
async fn set_mute_shapes() {
    // "Mute for 1 hour": 3600 seconds from the start time, action 1, a group (muteType 2).
    let call = SetMute {
        to_id: "55".into(),
        group: true,
        duration_secs: Some(3600),
        start_time: 1_700_000_000,
    };
    let (_, sent) = typed(&call, json!({})).await;
    expect::<SetMute>(
        &sent,
        POST_Q,
        &[
            "toid",
            "duration",
            "action",
            "startTime",
            "muteType",
            "imei",
        ],
    );
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("toid"), Some(&json!("55")));
    assert_eq!(p.get("duration"), Some(&json!(3600)));
    assert_eq!(p.get("action"), Some(&json!(MUTE_SET)));
    assert_eq!(p.get("startTime"), Some(&json!(1_700_000_000)));
    assert_eq!(p.get("muteType"), Some(&json!(MUTE_TYPE_GROUP)));

    // Turning notifications on: action 3 (UNSET_MUTE), a person (muteType 1).
    let off = SetMute {
        to_id: "7".into(),
        group: false,
        duration_secs: None,
        start_time: 5,
    };
    let (_, sent) = typed(&off, json!({})).await;
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("action"), Some(&json!(MUTE_UNSET)));
    assert_eq!(p.get("duration"), Some(&json!(MUTE_FOREVER)));
    assert_eq!(p.get("muteType"), Some(&json!(MUTE_TYPE_USER)));
}

#[test]
fn mute_entries_end_when_their_duration_runs_out() {
    let entry = |duration, start_time, system_time| crate::api::Mute {
        duration,
        start_time,
        system_time,
        ..crate::api::Mute::default()
    };
    // Seconds from the start; the answer is in milliseconds.
    assert_eq!(
        mute_until_ms(&entry(3600, 1_700_000_000, 0), 1_700_000_000_000),
        Some(1_700_003_600_000)
    );
    // Over.
    assert_eq!(
        mute_until_ms(&entry(3600, 1_700_000_000, 0), 1_800_000_000_000),
        None
    );
    // No end.
    assert_eq!(
        mute_until_ms(&entry(-1, 5, 0), 9_999_999_999_999),
        Some(i64::MAX)
    );
    // No start time: the server's clock stands in; nothing at all is no mute.
    assert_eq!(
        mute_until_ms(&entry(60, 0, 1_700_000_000), 1_700_000_000_000),
        Some(1_700_000_060_000)
    );
    assert_eq!(mute_until_ms(&entry(60, 0, 0), 0), None);
}

#[test]
fn mute_controls_are_read() {
    let now = 1_700_000_000_000;
    let set = json!({"toId": "55", "duration": 3600, "systemTime": 1_700_000_000, "muteType": 2,
        "startTime": 1_700_000_000});
    assert_eq!(
        mute_change("set", &set, now),
        Some(MuteChange {
            to_id: "55".into(),
            group: true,
            until_ms: Some(1_700_003_600_000)
        })
    );
    let unset = json!({"toId": 7, "muteType": 1});
    assert_eq!(
        mute_change("unset", &unset, now),
        Some(MuteChange {
            to_id: "7".into(),
            group: false,
            until_ms: None
        })
    );
    // A mute for ever; a set that already ran out is an unmute; other acts and no target: none.
    let forever = json!({"toId": "9", "duration": -1, "muteType": 1});
    assert_eq!(
        mute_change("set", &forever, now).unwrap().until_ms,
        Some(i64::MAX)
    );
    let old = json!({"toId": "9", "duration": 10, "systemTime": 5, "muteType": 1});
    assert_eq!(mute_change("set", &old, now).unwrap().until_ms, None);
    assert!(mute_change("other", &set, now).is_none());
    assert!(mute_change("set", &json!({"duration": 5}), now).is_none());
}

#[tokio::test]
async fn hidden_pin_is_a_get_with_the_hash() {
    let call = UpdateHiddenPin {
        new_pin: "81dc9bdb52d04dc20036dbd8313ed055".into(),
    };
    let (_, sent) = typed(&call, json!({})).await;
    expect::<UpdateHiddenPin>(&sent, GET_Q, &["new_pin", "imei"]);
    assert_eq!(
        sent.plain.as_ref().unwrap().get("new_pin"),
        Some(&json!("81dc9bdb52d04dc20036dbd8313ed055"))
    );
}

#[tokio::test]
async fn nickname_calls() {
    let (_, sent) = typed(
        &UpdateNickname {
            friend_id: "7".into(),
            alias: "Bạn thân".into(),
        },
        json!({}),
    )
    .await;
    expect::<UpdateNickname>(&sent, GET_Q, &["friendId", "alias", "imei"]);
    assert_eq!(
        sent.plain.as_ref().unwrap().get("alias"),
        Some(&json!("Bạn thân"))
    );

    let (_, sent) = typed(
        &RemoveNickname {
            friend_id: "7".into(),
        },
        json!({}),
    )
    .await;
    expect::<RemoveNickname>(&sent, GET_Q, &["friendId"]);
}

#[test]
fn nicknames_skip_empty_ones() {
    let items: Vec<crate::api::Alias> = serde_json::from_value(json!([
        {"userId": "1", "alias": "Mẹ"},
        {"userId": "2", "alias": "  "},
        {"userId": "", "alias": "x"}
    ]))
    .unwrap();
    assert_eq!(nicknames(&items), vec![("1".to_owned(), "Mẹ".to_owned())]);
}

#[tokio::test]
async fn report_is_a_post_with_the_reason() {
    let call = ReportAbuse {
        to_id: "7".into(),
        group: false,
        reason: REPORT_SCAM,
        content: String::new(),
    };
    let (_, sent) = typed(&call, json!({})).await;
    expect::<ReportAbuse>(
        &sent,
        POST_Q,
        &["uidTo", "type", "reason", "content", "imei"],
    );
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("type"), Some(&json!(REPORT_TYPE_USER)));
    assert_eq!(p.get("reason"), Some(&json!(3)));
    let group = ReportAbuse {
        to_id: "55".into(),
        group: true,
        reason: REPORT_OTHER,
        content: "spam".into(),
    };
    let (_, sent) = typed(&group, json!({})).await;
    let p = sent.plain.as_ref().unwrap();
    assert_eq!(p.get("type"), Some(&json!(REPORT_TYPE_GROUP)));
    assert_eq!(p.get("reason"), Some(&json!(0)));
    assert_eq!(p.get("content"), Some(&json!("spam")));
}

#[tokio::test]
async fn contact_tab_marks() {
    let (_, sent) = typed(
        &ReadRequests {
            uids_seen: vec!["1".into(), "2".into()],
        },
        json!({}),
    )
    .await;
    expect::<ReadRequests>(&sent, POST_Q, &["uids_seen"]);
    assert_eq!(
        sent.plain.as_ref().unwrap().get("uids_seen"),
        Some(&json!(["1", "2"]))
    );

    let (_, sent) = typed(
        &ReadContactTab {
            ts: 1_700_000_000_000,
        },
        json!({}),
    )
    .await;
    expect::<ReadContactTab>(&sent, POST_Q, &["ts"]);

    let (last, sent) = typed(&LastReadContactTab, json!({"ts": 1_700_000_000_000_i64})).await;
    expect::<LastReadContactTab>(&sent, &["zpw_ver", "zpw_type"], &[]);
    assert_eq!(last.ts.as_i64(), Some(1_700_000_000_000));
}

#[tokio::test]
async fn group_invitations_list_join_and_decline() {
    let (list, sent) = typed(
        &ListGroupInvites::default(),
        json!({"invitations": [{
            "groupInfo": {"groupId": "55", "name": "Nhóm", "avt": "https://a", "creatorId": "9",
                "totalMember": 12, "currentMems": []},
            "inviterInfo": {"id": "7", "dName": "An", "zaloName": "an", "avatar": ""},
            "grCreatorInfo": {"id": "9", "dName": "Bình"},
            "expiredTs": "1900000000000"}],
            "hasMore": false, "total": 1}),
    )
    .await;
    expect::<ListGroupInvites>(
        &sent,
        GET_Q,
        &[
            "mpage",
            "page",
            "invPerPage",
            "mcount",
            "lastGroupId",
            "avatar_size",
            "member_avatar_size",
        ],
    );
    assert_eq!(
        sent.plain.as_ref().unwrap().get("lastGroupId"),
        Some(&Value::Null)
    );
    assert_eq!(list.invitations.len(), 1);
    let first = &list.invitations[0];
    assert_eq!(first.group_info.group_id.as_str(), "55");
    assert_eq!(first.group_info.total_member, 12);
    assert_eq!(first.inviter_info.name(), "An");
    assert_eq!(first.expired_ts.as_i64(), Some(1_900_000_000_000));

    let (_, sent) = typed(&JoinFromInvites { grid: "55".into() }, json!({})).await;
    expect::<JoinFromInvites>(&sent, GET_Q, &["grid", "lang"]);

    let (_, sent) = typed(
        &DeleteGroupInvites {
            grids: vec!["55".into(), "56".into()],
            block: true,
        },
        json!({}),
    )
    .await;
    expect::<DeleteGroupInvites>(&sent, GET_Q, &["invitations", "block"]);
    let p = sent.plain.as_ref().unwrap();
    let inner: Value =
        serde_json::from_str(p.get("invitations").unwrap().as_str().unwrap()).unwrap();
    assert_eq!(inner, json!([{"grid": "55"}, {"grid": "56"}]));
    assert_eq!(p.get("block"), Some(&json!(1)));
}

#[tokio::test]
async fn requests_received_carry_their_seen_flag() {
    use crate::api::contacts::ListRecommendations;
    let (list, _) = typed(
        &ListRecommendations,
        // A boolean on the wire (live), a number or a missing key in other builds.
        json!({"recommItems": [
            {"recommItemType": 1, "dataInfo": {"userId": "7", "recommType": 2,
                "isSeenFriendReq": false, "recommTime": 5, "recommInfo": {"message": "hi"}}},
            {"recommItemType": 1, "dataInfo": {"userId": "8", "recommType": 2,
                "isSeenFriendReq": true, "recommTime": 4}},
            {"recommItemType": 1, "dataInfo": {"userId": "9", "recommType": 2,
                "isSeenFriendReq": 1, "recommTime": 3}},
            {"recommItemType": 1, "dataInfo": {"userId": "10", "recommType": 2,
                "recommTime": 2}}]}),
    )
    .await;
    let seen: Vec<(String, Option<i64>)> = list
        .received()
        .iter()
        .map(|d| (d.user_id.to_string(), d.is_seen_friend_req.as_i64()))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("7".to_owned(), Some(0)),
            ("8".to_owned(), Some(1)),
            ("9".to_owned(), Some(1)),
            ("10".to_owned(), None)
        ]
    );
}
