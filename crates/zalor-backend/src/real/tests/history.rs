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
    // The last batches may still be going out.
    let together =
        |r: &zalo_client::http::HttpRequest| params(r)["friend_ids"].as_array().map_or(0, Vec::len);
    let deadline = std::time::Instant::now() + super::WAIT;
    let (asked, uids) = loop {
        let asked = h.http.requests_to(&url::<GetMiniProfiles>());
        let uids: usize = asked.iter().map(together).sum();
        if uids >= 250 || std::time::Instant::now() >= deadline {
            break (asked, uids);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    // How many batches depends on how the events arrive; never anything like one each.
    assert!(
        asked.len() <= 25 && uids >= 250,
        "{} requests, {uids}",
        asked.len()
    );
}

/// Writes what the model logged into the history, as the cache saver does, or fails to.
fn save_history(h: &mut Harness) -> std::io::Result<()> {
    let ops = h.state.take_history_ops();
    let mark = h.state.history_mark();
    let history = crate::cache::history::History::open(h.dir.path(), UID)
        .ok_or_else(|| std::io::Error::other("no history"))?;
    history.apply(&ops)?;
    h.state.history_written(mark);
    Ok(())
}

fn old_items(range: std::ops::Range<usize>) -> Vec<Value> {
    range
        .map(|n| {
            let id = format!("{}", 1000 + n);
            let words = if n == 3 { "bí mật" } else { "cũ" };
            live_shaped_item(&id, "u2", &json!(words), "webchat")
        })
        .collect()
}

/// A group whose window holds 200 messages from the server, not open any more.
fn a_long_group_left() -> (Harness, ServerConn) {
    let (mut h, conn) = restored();
    h.state.keep_history();
    h.http
        .route(&url::<GetMiniProfiles>(), |_| Ok(reply(ok(&json!({})))));
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&old_items(0..200), 1, 0, "1000"),
    );
    open(&mut h, &g1());
    h.run_until("the page", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 200)
    });
    h.state.close_conversation();
    (h, conn)
}

/// Gives the model two passes: the first only notes that the chat was open lately.
fn trim(h: &mut Harness) -> usize {
    h.state.trim_idle_chats() + h.state.trim_idle_chats()
}

/// Scrolling up in a group that was trimmed costs the server nothing until it is past what was
/// there before.
#[test]
fn scrolling_up_in_a_trimmed_group_asks_the_server_for_nothing_new() {
    let (mut h, _conn) = a_long_group_left();
    save_history(&mut h).unwrap();
    assert_eq!(trim(&mut h), 200 - zalor_model::CACHED_MESSAGES);
    let asked = |h: &Harness| h.http.requests_to(&url::<GetGroupRecent>()).len();
    assert_eq!(asked(&h), 1);
    // Scrolling up with the chat not open, page by page.
    let older = h.state.request_older(&g1()).expect("an older page");
    h.send(older);
    let kept = zalor_model::CACHED_MESSAGES;
    h.run_until("an older page", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() > kept)
    });
    // Opening it reads the rest back at once.
    open(&mut h, &g1());
    h.run_until("all of it", |s, _| {
        s.messages(&g1()).is_some_and(|w| w.len() == 200)
    });
    assert_eq!(asked(&h), 1, "everything that was trimmed is on the device");
    // Past that, the server, as before.
    h.http.push_ok(
        &url::<GetGroupRecent>(),
        200,
        &live_shaped_page(&old_items(0..0), 0, 0, "1"),
    );
    let older = h.state.request_older(&g1()).expect("the server's page");
    h.send(older);
    h.requests_to(&url::<GetGroupRecent>(), 2);
}

/// With a disk that takes nothing, nothing leaves memory, in a group or a 1-1 chat.
#[test]
fn nothing_is_trimmed_that_a_failing_disk_did_not_take() {
    let (mut h, conn) = a_long_group_left();
    let msgs: Vec<_> = (0..200)
        .map(|i| {
            json!({"msgId": (5000 + i).to_string(), "cliMsgId": i.to_string(),
                "uidFrom": "u9", "idTo": "0", "dName": "Chín", "msgType": "webchat",
                "content": "riêng", "ts": (1_796_000_005_000_i64 + i).to_string()})
        })
        .collect();
    conn.push(
        501,
        0,
        &json!({"lastActionId": "12", "more": 0, "groupMsgs": [], "msgs": msgs}),
    );
    let direct = ConvId::new("u:u9");
    h.run_until("the 1-1 messages", |s, _| {
        s.messages(&direct).is_some_and(|w| w.len() == 200)
    });
    // A file where the history's folder has to be.
    let root = h.dir.path().to_owned();
    let folder = crate::cache::history::path_for(&root, UID).unwrap();
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::fs::write(&folder, b"in the way").unwrap();
    let ops = h.state.take_history_ops();
    let history = crate::cache::history::History::open(&root, UID).unwrap();
    assert!(history.apply(&ops).is_err());
    assert_eq!(trim(&mut h), 0);
    // The disk works again, and the writer writes what it kept.
    std::fs::remove_file(&folder).unwrap();
    history.apply(&ops).unwrap();
    let mark = h.state.history_mark();
    h.state.history_written(mark);
    // Unread ones stay for the divider.
    h.state.mark_conversation_read(&direct);
    h.state.mark_conversation_read(&g1());
    assert_eq!(trim(&mut h), 2 * (200 - zalor_model::CACHED_MESSAGES));
}

/// The global search finds what trimming let go of, in a group and a 1-1 chat, straight after
/// it, when the history's index does not cover those messages yet.
#[test]
fn the_global_search_finds_what_was_trimmed() {
    let (mut h, conn) = a_long_group_left();
    let msgs: Vec<_> = (0..200)
        .map(|i| {
            let words = if i == 3 { "hạt dẻ" } else { "riêng" };
            json!({"msgId": (5000 + i).to_string(), "cliMsgId": i.to_string(),
                "uidFrom": "u9", "idTo": "0", "dName": "Chín", "msgType": "webchat",
                "content": words, "ts": (1_796_000_005_000_i64 + i).to_string()})
        })
        .collect();
    conn.push(
        501,
        0,
        &json!({"lastActionId": "12", "more": 0, "groupMsgs": [], "msgs": msgs}),
    );
    let direct = ConvId::new("u:u9");
    h.run_until("the 1-1 messages", |s, _| {
        s.messages(&direct).is_some_and(|w| w.len() == 200)
    });
    save_history(&mut h).unwrap();
    h.state.mark_conversation_read(&direct);
    h.state.mark_conversation_read(&g1());
    let found = |s: &State, word: &str| -> Vec<ConvId> {
        let hits = zalor_model::search::search(s, word).messages;
        hits.iter().map(|m| m.conv.clone()).collect()
    };
    assert_eq!(found(&h.state, "hạt dẻ"), std::slice::from_ref(&direct));
    assert_eq!(trim(&mut h), 2 * (200 - zalor_model::CACHED_MESSAGES));
    assert!(found(&h.state, "hạt dẻ").is_empty(), "not in memory");
    for (word, conv) in [("hạt dẻ", &direct), ("bí mật", &g1())] {
        let search = h
            .state
            .search_stored(word, &zalor_model::search_filter::Filter::default());
        h.send(search.expect("a search command"));
        h.run_until("the stored hits", |s, _| {
            s.search_scope().is_some_and(|(q, _)| q == word)
        });
        assert!(found(&h.state, word).contains(conv), "{word}");
    }
}
