//! Histories shaped like the live server's.

use super::*;

pub(super) fn live_shaped_item(msg_id: &str, from: &str, content: &Value, msg_type: &str) -> Value {
    json!({
        "at": 0, "cliMsgId": format!("17000000{msg_id}"), "cmd": 521, "content": content,
        "dName": "Bình", "footer": null, "footerv2": null, "idTo": "g1", "mentions": null,
        "msgId": msg_id, "msgType": msg_type, "property": null,
        "propertyExt": {"color": 0, "ext": "{\"shouldParseLinkOrContact\":0}", "size": 0,
            "subType": 0, "type": 0},
        "quote": null, "reference": null, "specialMsgType": 0, "st": 3, "status": 1,
        "topOut": "0", "topOutImprTimeOut": "0", "topOutTimeOut": "0",
        "ts": format!("17960000{msg_id}"), "ttl": 0, "uidFrom": from, "uin": "0", "userId": "0",
    })
}

/// The `getrecentv2` page keys of a live response, with `groupMsgs` and the flags given.
pub(super) fn live_shaped_page(
    msgs: &[Value],
    has_more: i64,
    is_filtered: i64,
    last: &str,
) -> String {
    let page = json!({
        "error": 0, "groupMsgs": msgs, "hasMore": has_more, "isFiltered": is_filtered,
        "isFilteredByPhase": 0, "isFilteredByTimeJoin": 0, "isOld": 0, "isRootDel": 0,
        "lastMsgId": last, "maxMsgId": "1796000099999", "minMsgId": last, "msgJumpId": "0",
        "rootMsgId": null, "tsJoinGroup": null,
    });
    encrypted(&json!(page.to_string()))
}

pub(super) fn open(h: &mut Harness, conv: &ConvId) {
    for command in h.state.open_conversation(conv) {
        h.send(command);
    }
}

/// History in the live response shape lands in the window of the conversation the UI selected.
#[test]
fn live_shaped_history_lands_in_the_selected_conversation() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(
            &[
                live_shaped_item("5001", "u2", &json!("chào"), "webchat"),
                live_shaped_item("5002", "0", &json!("của tôi"), "webchat"),
                live_shaped_item(
                    "5003",
                    "u2",
                    &json!({"title": "", "href": "https://example.invalid/p.jpg"}),
                    "chat.photo",
                ),
            ],
            0,
            0,
            "5001",
        ),
    );
    open(&mut h, &g1());
    assert_eq!(h.state.active(), Some(&g1()));
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 3)
    });
    let window = h.state.messages(&g1()).unwrap();
    let rows: Vec<_> = window
        .iter()
        .map(|m| (m.body.preview_text(), m.outgoing))
        .collect();
    assert_eq!(
        rows,
        [
            ("chào".to_owned(), false),
            ("của tôi".to_owned(), true),
            ("[Image]".to_owned(), false),
        ]
    );
    assert!(!window.has_older());
    assert!(window.notice().is_none());
}

/// An empty, filtered newest page (most groups of the test account) says why instead of
/// leaving a blank log that still claims older history.
#[test]
fn filtered_empty_history_shows_a_notice() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&[], 1, 1, "4000"),
    );
    open(&mut h, &g1());
    h.run_until("the notice", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.notice().is_some())
    });
    let window = h.state.messages(&g1()).unwrap();
    assert_eq!(window.notice(), Some(GROUP_HISTORY_HIDDEN));
    assert!(!window.has_older() && !window.is_loading_older());
    // isFiltered 1 is final, as in the PC client: one request only.
    assert_eq!(h.http.requests_to(&url::<GetGroupRecent>()).len(), 1);
    assert_eq!(h.state.request_older(&g1()), None);
}

/// An empty unfiltered page with `hasMore` is followed by the page before its `lastMsgId`.
#[test]
fn empty_history_page_with_more_is_followed() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&[], 1, 0, "4000"),
    );
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(
            &[live_shaped_item("3999", "u2", &json!("cũ"), "webchat")],
            1,
            0,
            "3999",
        ),
    );
    open(&mut h, &g1());
    h.run_until("the second page", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 1)
    });
    let sent = h.requests_to(&url::<GetGroupRecent>(), 2);
    assert_eq!(params(&sent[1])["globalMsgId"], "4000");
    assert!(h.state.messages(&g1()).unwrap().has_older());
}

/// Live messages (group 521 in the live item shape, 1-1 501) land in the open conversation's
/// window and in a new 1-1 conversation.
#[test]
fn live_messages_land_in_the_open_conversation() {
    let (mut h, conn) = restored();
    h.http
        .route(&url::<GetMiniProfiles>(), |_| Ok(reply(ok(&json!({})))));
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&[], 0, 1, "1"),
    );
    open(&mut h, &g1());
    h.run_until("history", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.notice().is_some())
    });
    let mut item = live_shaped_item("6001", "u2", &json!("mới"), "webchat");
    item["paramsExt"] = json!({"countUnread": 1, "containType": 0, "platformType": 1});
    conn.push(
        521,
        0,
        &json!({"lastActionId": "11", "more": 0, "msgs": [], "pageMsgs": [],
            "groupMsgs": [item]}),
    );
    conn.push(
        501,
        0,
        &json!({"lastActionId": "12", "more": 0, "groupMsgs": [],
            "msgs": [{"msgId": "6002", "cliMsgId": "1", "uidFrom": "u9", "idTo": "0",
            "dName": "Chín", "msgType": "webchat", "content": "riêng", "ts": "1796000006002"}]}),
    );
    h.run_until("both messages", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 1)
            && s.messages(&ConvId::new("u:u9"))
                .is_some_and(|w| w.len() == 1)
    });
    assert_eq!(
        h.state
            .messages(&g1())
            .unwrap()
            .last()
            .unwrap()
            .body
            .preview_text(),
        "mới"
    );
    // Read while open: no unread.
    assert_eq!(h.state.conversation(&g1()).unwrap().unread, 0);
    assert!(h.state.conversation(&ConvId::new("u:u9")).is_some());
}

/// What a long absence leaves in the queue arrives at once: its unknown senders are asked
/// about together, not one request each.
#[test]
fn many_unknown_senders_are_looked_up_together() {
    let (mut h, conn) = restored();
    h.http
        .route(&url::<GetMiniProfiles>(), |_| Ok(reply(ok(&json!({})))));
    let msgs: Vec<_> = (0..250)
        .map(|i| {
            json!({"msgId": (7000 + i).to_string(), "cliMsgId": i.to_string(),
                "uidFrom": format!("u{}", 100 + i), "idTo": "0", "dName": "",
                "msgType": "webchat", "content": "riêng", "ts": "1796000006002"})
        })
        .collect();
    conn.push(
        501,
        0,
        &json!({"lastActionId": "12", "more": 0, "groupMsgs": [], "msgs": msgs}),
    );
    h.run_until("the last message", |s, _| {
        s.messages(&ConvId::new("u:u349")).is_some()
    });
    let asked = h.requests_to(&url::<GetMiniProfiles>(), 3);
    let uids: usize = asked
        .iter()
        .filter_map(|r| params(r)["friend_ids"].as_array().map(Vec::len))
        .filter(|n| *n > 1)
        .sum();
    assert!(
        asked.len() <= 8 && uids >= 250,
        "{} requests, {uids}",
        asked.len()
    );
}
