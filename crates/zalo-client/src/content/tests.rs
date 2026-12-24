//! Per-type parse tests. The JSON follows the shapes recorded in docs/re/message-types.md (web
//! `groupMsgs[]` items and synced messages); values are made up.

// The fixture builders take `json!` values by value so call sites stay short.
#![allow(clippy::needless_pass_by_value)]

use serde_json::{Value, json};

use super::*;
use crate::api::from_value_lenient;
use crate::sync2::{SyncedConversation, SyncedMessage, to_group_msg};

fn web(msg_type: &str, content: Value) -> GroupMsg {
    web_with(msg_type, content, json!({}))
}

/// A web item with extra top-level keys (`quote`, `mentions`, `textProperties`, ...).
fn web_with(msg_type: &str, content: Value, extra: Value) -> GroupMsg {
    let mut v = json!({
        "msgId": "9001", "cliMsgId": "1700000000001", "uidFrom": "42", "idTo": "g1",
        "msgType": msg_type, "content": content, "ts": "1700000000000",
    });
    if let (Value::Object(o), Value::Object(e)) = (&mut v, extra) {
        o.extend(e);
    }
    from_value_lenient(v).unwrap()
}

fn content(m: &GroupMsg) -> Content {
    parse(m).content
}

/// A synced message of the phone's `msg_type` with one attachment, through the sync convert.
fn synced(msg_type: i32, label: &str, attach: Value, meta_extra: Value) -> GroupMsg {
    let mut meta = json!({"attachs": [attach]});
    if let (Value::Object(o), Value::Object(e)) = (&mut meta, meta_extra) {
        o.extend(e);
    }
    let conv = SyncedConversation {
        partition: "group/g".into(),
        global_id: "g".into(),
        group: true,
        thread_id: Some("1".into()),
        last_ts: 0,
        last_msg_id: "0".into(),
        responded_by_me: false,
        messages: Vec::new(),
    };
    let m = SyncedMessage {
        msg_id: "5".into(),
        cli_msg_id: "6".into(),
        uid_from: Some("42".into()),
        sender_gid: String::new(),
        ts: 1,
        msg_type,
        status: 4,
        content: label.into(),
        meta: Some(meta),
    };
    to_group_msg(&conv, &m, "me")
}

#[test]
fn jxl_photos_are_fetched_as_jpeg() {
    assert_eq!(
        displayable_url("https://photo-stal-1.zdn.vn/gr/jxl/a/b.jxl"),
        "https://photo-stal-1.zdn.vn/gr/jpg/a/b.jpg"
    );
    assert_eq!(
        displayable_url("https://f2-zpg-r.zdn.vn/jxl/a/b.jxl?x=1"),
        "https://f2-zpg-r.zdn.vn/jpg/a/b.jpg?x=1"
    );
    let jpg = "https://f2-zpg-r.zdn.vn/a/b.jpg";
    assert_eq!(displayable_url(jpg), jpg);
}

#[test]
fn web_photo() {
    let m = web(
        "chat.photo",
        json!({
            "title": "bữa trưa", "description": "", "href": "https://p.test/jxl/a/full.jxl",
            "thumb": "https://p.test/jxl/a/thumb.jxl", "childnumber": 0, "action": "", "type": "",
            "params": "{\"width\":1280,\"height\":960,\"hd\":\"https://p.test/jxl/a/hd.jxl\",\"convertible\":\"jxl\"}",
        }),
    );
    let Content::Photo(p) = content(&m) else {
        panic!("not a photo")
    };
    assert_eq!(p.url, "https://p.test/jpg/a/full.jpg");
    assert_eq!(p.thumb, "https://p.test/jpg/a/thumb.jpg");
    assert_eq!(p.hd, "https://p.test/jpg/a/hd.jpg");
    assert_eq!((p.width, p.height), (1280, 960));
    assert_eq!(p.caption, "bữa trưa");
    assert_eq!(p.album, None);
}

#[test]
fn synced_album_photo() {
    let m = synced(
        3,
        "[Photo] ",
        json!({
            "type": "", "title": "", "href": "https://p.test/gr/jxl/a/1.jxl",
            "thumb": "https://p.test/gr/jxl/a/1.jxl", "description": "", "action": "",
            "params": "{\"width\":720,\"height\":1280,\"hd\":\"https://p.test/gr/jxl/a/1.jxl\",\
                       \"is_group_layout\":1,\"group_layout_id\":777,\"id_in_group\":2,\
                       \"total_item_in_group\":4}",
        }),
        json!({}),
    );
    let Content::Photo(p) = content(&m) else {
        panic!("not a photo")
    };
    assert_eq!(p.url, "https://p.test/gr/jpg/a/1.jpg");
    assert_eq!(p.hd, "", "same as url");
    assert_eq!((p.width, p.height), (720, 1280));
    assert_eq!(
        p.album,
        Some(AlbumPos {
            id: "777".into(),
            index: 2,
            total: 4
        })
    );
}

#[test]
fn video_with_rotation() {
    let m = synced(
        19,
        "[Video]",
        json!({
            "href": "https://video.test/no/a/b", "thumb": "https://p.test/no/a/b.jpg",
            "params": "{\"duration\":12500,\"video_width\":1920,\"video_height\":1080,\
                       \"video_rotation\":90,\"fileSize\":5000000}",
        }),
        json!({}),
    );
    let Content::Video(v) = content(&m) else {
        panic!("not a video")
    };
    assert_eq!(v.url, "https://video.test/no/a/b");
    assert_eq!(v.thumb, "https://p.test/no/a/b.jpg");
    assert_eq!((v.width, v.height), (1080, 1920));
    assert_eq!(v.duration_ms, 12_500);
    assert_eq!(v.size, 5_000_000);
}

#[test]
fn gif_voice_and_file() {
    let gif = web(
        "chat.gif",
        json!({"href": "https://g.test/a.gif", "thumb": "https://g.test/a.png",
               "params": "{\"width\":400,\"height\":300}"}),
    );
    let Content::Gif(g) = content(&gif) else {
        panic!("not a gif")
    };
    assert_eq!(
        (g.url.as_str(), g.thumb.as_str()),
        ("https://g.test/a.gif", "https://g.test/a.png")
    );
    assert_eq!((g.width, g.height), (400, 300));

    let voice = web(
        "chat.voice",
        json!({"href": "https://v.test/a.aac", "params": "{\"duration\":4200,\"fileSize\":9000}"}),
    );
    let Content::Voice(v) = content(&voice) else {
        panic!("not a voice message")
    };
    assert_eq!(
        (v.url.as_str(), v.duration_ms),
        ("https://v.test/a.aac", 4200)
    );

    let file = synced(
        22,
        "[File] Báo cáo.xlsx",
        json!({"title": "Báo cáo.xlsx", "href": "https://f.test/gr/a/b",
               "params": "{\"fileSize\":\"14096\",\"fileExt\":\"XLSX\",\"checksum\":\"x\"}"}),
        json!({}),
    );
    assert_eq!(
        content(&file),
        Content::File(FileInfo {
            name: "Báo cáo.xlsx".into(),
            size: 14_096,
            ext: "xlsx".into(),
            url: "https://f.test/gr/a/b".into(),
            thumb: String::new(),
            folder: false,
        })
    );
}

#[test]
fn stickers_by_url_or_id() {
    let web_sticker = web("chat.sticker", json!({"id": 21, "catId": 7, "type": 7}));
    assert_eq!(
        content(&web_sticker),
        Content::Sticker(StickerRef {
            id: 21,
            cat_id: 7,
            url: sticker_url(21)
        })
    );
    let synced_sticker = synced(
        10,
        "[Sticker]",
        json!({"type": "7", "id": 5, "catId": 3}),
        json!({}),
    );
    let Content::Sticker(s) = content(&synced_sticker) else {
        panic!("not a sticker")
    };
    assert_eq!((s.id, s.cat_id), (5, 3));
}

#[test]
fn recommended_link_contact_and_calls() {
    let link = synced(
        12,
        "[Link] Tin mới",
        json!({"action": "recommened.link", "title": "Tin mới", "description": "Mô tả",
               "href": "https://www.example.vn/a", "thumb": "https://p.test/t.jpg",
               "params": "{\"src\":\"example.vn\",\"mediaTitle\":\"\"}"}),
        json!({}),
    );
    assert_eq!(
        content(&link),
        Content::Link(Link {
            url: "https://www.example.vn/a".into(),
            title: "Tin mới".into(),
            description: "Mô tả".into(),
            thumb: "https://p.test/t.jpg".into(),
            site: "example.vn".into(),
            sticker_pack: 0,
            text: String::new(),
        })
    );
    let card = web(
        "chat.recommended",
        json!({"action": "recommened.user", "title": "Lan", "description": "0900000000",
               "thumb": "https://ava.test/a.jpg", "href": "https://zaloapp.com/qr/p/x",
               "params": "{\"contactUid\":\"77\"}"}),
    );
    assert_eq!(
        content(&card),
        Content::Contact(Contact {
            uid: "77".into(),
            name: "Lan".into(),
            avatar: "https://ava.test/a.jpg".into(),
            detail: "0900000000".into(),
        })
    );
    let call = synced(
        12,
        "Video call",
        json!({"action": "recommened.calltime", "title": "Video call",
               "params": "{\"callId\":1,\"calltype\":1,\"duration\":65,\"isCaller\":1}"}),
        json!({}),
    );
    assert_eq!(
        content(&call),
        Content::Call(CallLog {
            video: true,
            missed: false,
            group: false,
            duration_s: 65
        })
    );
    let missed = synced(
        12,
        "Missed call",
        json!({"action": "recommened.misscall", "params": "{\"calltype\":0,\"reason\":2}"}),
        json!({}),
    );
    assert!(matches!(
        content(&missed),
        Content::Call(CallLog {
            missed: true,
            video: false,
            ..
        })
    ));
}

#[test]
fn location() {
    let m = web(
        "chat.location.new",
        json!({"title": "Hồ Gươm", "params": "{\"latitude\":21.0285,\"longitude\":105.8542}"}),
    );
    assert_eq!(
        content(&m),
        Content::Location(Location {
            lat: "21.0285".into(),
            lng: "105.8542".into(),
            label: "Hồ Gươm".into(),
            ..Location::default()
        })
    );
}

#[test]
fn polls_notices_todos() {
    let poll = |action: &str, label: &str| {
        synced(
            26,
            label,
            json!({"action": action, "params": "{\"pollId\":\"3\",\"actions\":[]}"}),
            json!({}),
        )
    };
    assert_eq!(
        content(&poll("create", "Lan created a poll: Ăn gì?")),
        Content::Poll {
            question: String::new(),
            event: Some("Lan created a poll: Ăn gì?".into()),
            poll_id: Some(3),
        }
    );
    assert_eq!(
        content(&poll("vote", "An voted in the poll")),
        Content::Poll {
            question: String::new(),
            event: Some("An voted in the poll".into()),
            poll_id: Some(3),
        }
    );
    let system = synced(
        20,
        "",
        json!({"action": "msginfo.actionlist",
               "params": "{\"msg\":{\"vi\":\"Lan đã thêm An\",\"en\":\"Lan added An\"}}"}),
        json!({}),
    );
    assert_eq!(content(&system), Content::Notice("Lan added An".into()));
    let custom = synced(
        24,
        "",
        json!({"params": "{\"customMsg\":{\"msg\":{\"vi\":\"Chào\",\"en\":\"Welcome\"}},\"item\":{}}"}),
        json!({}),
    );
    assert_eq!(content(&custom), Content::Notice("Welcome".into()));
    let deleted = synced(
        33,
        "",
        json!({"params": "{\"is_deleted\":true,\"custom_message\":\"{\\\"msg\\\":{\\\"en\\\":\\\"A message was removed\\\"}}\"}"}),
        json!({}),
    );
    assert_eq!(
        content(&deleted),
        Content::Notice("A message was removed".into())
    );
    let todo = web(
        "chat.todo",
        json!({"title": "", "params": "{\"item\":{\"content\":\"Mua sữa\"}}"}),
    );
    assert_eq!(content(&todo), Content::Todo("Mua sữa".into()));
    // With the task's id the line carries the task.
    let task = web(
        "chat.todo",
        json!({"title": "", "action": "todo.create",
               "params": "{\"item\":{\"id\":7,\"content\":\"Mua sữa\"}}"}),
    );
    assert_eq!(
        content(&task),
        Content::Task {
            action: "todo.create".into(),
            item: json!({"id": 7, "content": "Mua sữa"}),
        }
    );
}

#[test]
fn recalls() {
    let undo = web(
        "chat.undo",
        json!({"globalMsgId": 1, "cliMsgId": 2, "deleteMsg": 1}),
    );
    assert_eq!(content(&undo), Content::Recalled);
    let mut synced_undo = synced(36, "", json!({}), json!({}));
    synced_undo.extra.insert("recalled".into(), json!(true));
    assert_eq!(content(&synced_undo), Content::Recalled);
}

#[test]
fn a_quoted_sticker_shows_its_picture_and_tag() {
    let m = web_with(
        "webchat",
        json!("trả lời"),
        json!({
            "quote": {"ownerId": "42", "globalMsgId": 9, "cliMsgId": 1, "msg": "", "cliMsgType": 36,
                      "attach": "{\"id\":21,\"catId\":7}", "ts": 1},
        }),
    );
    assert_eq!(
        parse(&m).quote,
        Some(Quote {
            owner: "42".into(),
            msg_id: "9".into(),
            text: "[Sticker]".into(),
            thumb: sticker_url(21),
        })
    );
}

#[test]
fn a_reply_to_a_selected_part_shows_that_part() {
    for (part, attach) in [
        (json!(r#"{"pos":"3","len":5}"#), json!("")),
        (Value::Null, json!(r#"{"partialQuote":{"pos":3,"len":5}}"#)),
    ] {
        let m = web_with(
            "webchat",
            json!("ok"),
            json!({"quote": {"ownerId": "42", "globalMsgId": 9, "cliMsgId": 1,
                   "msg": "😀 hello world", "partialQuote": part, "attach": attach, "ts": 1}}),
        );
        assert_eq!(parse(&m).quote.unwrap().text, "hello");
    }
}

#[test]
fn text_with_styles_mentions_and_quote() {
    // "😀 @Lan xin chào": the emoji is two UTF-16 units, so the mention at UTF-16 3 is char 2.
    let text = "😀 @Lan xin chào";
    let m = web_with(
        "webchat",
        json!(text),
        json!({
            "mentions": [{"uid": "77", "pos": 3, "len": 4, "type": 0},
                         {"uid": "-1", "pos": 0, "len": 2, "type": 1}],
            "textProperties": "{\"styles\":[{\"start\":8,\"len\":3,\"st\":\"b,c_db342e\"},{\"start\":12,\"len\":4,\"st\":\"lst_1\"}],\"ver\":0}",
            "quote": {"ownerId": "42", "globalMsgId": 8000, "cliMsgId": 1, "msg": "",
                      "attach": "{\"thumbUrl\":\"https://p.test/jxl/q.jxl\"}", "ts": 1},
        }),
    );
    let parsed = parse(&m);
    let Content::Text { text: t, spans } = parsed.content else {
        panic!("not text")
    };
    assert_eq!(t, text);
    assert_eq!(
        spans,
        vec![
            Span {
                start: 7,
                len: 3,
                style: SpanStyle::Bold
            },
            Span {
                start: 7,
                len: 3,
                style: SpanStyle::Color(0xdb_34_2e)
            },
            Span {
                start: 2,
                len: 4,
                style: SpanStyle::Mention(Some("77".into()))
            },
            Span {
                start: 0,
                len: 1,
                style: SpanStyle::Mention(None)
            },
        ]
    );
    assert_eq!(
        parsed.quote,
        Some(Quote {
            owner: "42".into(),
            msg_id: "8000".into(),
            text: "[Photo]".into(),
            thumb: "https://p.test/jpg/q.jpg".into(),
        })
    );
}

#[test]
fn synced_formatted_text_keeps_styles_mentions_and_quote() {
    let mut m = synced(
        0,
        "",
        json!({"action": "rtf", "params": "{\"styles\":[{\"start\":0,\"len\":2,\"st\":\"i\"}],\"ver\":0}"}),
        json!({
            "mentions": [{"uid": "77", "pos": 3, "len": 2, "type": 0}],
            "quote": {"ownerId": "42", "globalMsgId": "1", "cliMsgId": "2", "msg": "trước", "attach": "", "ts": 1},
        }),
    );
    m.content = json!("hi @A");
    let parsed = parse(&m);
    let Content::Text { spans, .. } = parsed.content else {
        panic!("not text")
    };
    assert_eq!(spans.len(), 2);
    assert_eq!(parsed.quote.map(|q| q.text).as_deref(), Some("trước"));
}

#[test]
fn jxl_status_query_is_dropped() {
    assert_eq!(
        displayable_url("https://p.test/jxl/a/b.jxl?jxlstatus=1"),
        "https://p.test/jpg/a/b.jpg"
    );
    assert_eq!(
        displayable_url("https://p.test/jxl/a/b.jxl?x=1&jxlstatus=1"),
        "https://p.test/jpg/a/b.jpg?x=1"
    );
}

#[test]
fn contact_card_with_the_uid_as_params() {
    let m = web(
        "chat.recommended",
        json!({"action": "recommened.user", "title": "Lan", "params": "77",
               "description": "{\"phone\":\"0900\",\"qrCodeUrl\":\"https://q.test/x\"}"}),
    );
    let Content::Contact(c) = content(&m) else {
        panic!("not a contact")
    };
    assert_eq!((c.uid.as_str(), c.detail.as_str()), ("77", "0900"));
}

/// A poll message as the server sends it: `params.msg` with `%1$s` (who) and `%2$s` (the
/// poll), the question in `params.question`.
fn poll_template(action: &str, template: &str, extra: Value) -> GroupMsg {
    let mut params = json!({"pollId": "1195247414", "question": "Địa điểm", "pollVer": 1,
                            "msg": {"en": template, "vi": "x"}});
    if let (Value::Object(o), Value::Object(e)) = (&mut params, extra) {
        o.extend(e);
    }
    web("group.poll", json!({"action": action, "params": params}))
}

#[test]
fn poll_lines_fill_in_the_actor_and_the_question() {
    let names = |uid: &str| (uid == "42").then(|| "Đức Dũng".to_owned());
    let line = |m: &GroupMsg| parse_named(m, &names).content;
    let event = |text: &str| Content::Poll {
        question: "Địa điểm".into(),
        event: Some(text.into()),
        poll_id: Some(1_195_247_414),
    };
    assert_eq!(
        line(&poll_template(
            "vote",
            "%1$s voted in the poll: %2$s",
            json!({})
        )),
        event("Đức Dũng voted in the poll: Địa điểm")
    );
    assert_eq!(
        line(&poll_template(
            "update",
            "%1$s changed vote in the poll: %2$s",
            json!({})
        )),
        event("Đức Dũng changed vote in the poll: Địa điểm")
    );
    // The account's own lines: the caller's names say "You".
    let you = |_: &str| Some("You".to_owned());
    let own = poll_template("vote", "%1$s voted in the poll: %2$s", json!({}));
    assert_eq!(
        parse_named(&own, &you).content,
        event("You voted in the poll: Địa điểm")
    );
    // Anonymous: the template has no actor, "A member" leads.
    let anon = poll_template(
        "vote",
        "voted in the poll: %2$s",
        json!({"isAnonymous": true}),
    );
    assert_eq!(line(&anon), event("A member voted in the poll: Địa điểm"));
}

/// The shape of the real vote notices in the history cache (names sanitised): the server
/// already wrote the line.
#[test]
fn poll_lines_the_server_already_wrote_are_kept() {
    let m = synced(
        26,
        "Lan voted in the poll: Địa điểm",
        json!({"action": "vote", "params": "{\"actions\":[{\"actionType\":\"action.groupchat.open.polldetail\",\"actionLabel\":\"View\"}],\"highLights\":[{\"uid\":1,\"pos\":0,\"len\":3}],\"highLightsV2\":[],\"iconType\":9,\"pollId\":\"1195247414\",\"pollVer\":1795955864808}"}),
        json!({}),
    );
    assert_eq!(
        content(&m),
        Content::Poll {
            question: String::new(),
            event: Some("Lan voted in the poll: Địa điểm".into()),
            poll_id: Some(1_195_247_414),
        }
    );
}

#[test]
fn official_account_list_and_poll_question() {
    let m = web(
        "chat.list.action",
        json!([{"type": "l.a.header.full", "title": "Ưu đãi", "description": "Giảm 10%",
                "href": "https://oa.test/p", "thumb": "https://p.test/t.jpg"}]),
    );
    let Content::Template(t) = content(&m) else {
        panic!("not a card")
    };
    let h = t.header.unwrap();
    assert_eq!(
        (h.title.as_str(), h.url.as_str()),
        ("Ưu đãi", "https://oa.test/p")
    );
    let poll = web(
        "group.poll",
        json!({"action": "create", "params": "{\"pollId\":1,\"question\":\"Ăn gì?\"}"}),
    );
    assert_eq!(
        content(&poll),
        Content::Poll {
            question: "Ăn gì?".into(),
            event: None,
            poll_id: Some(1),
        }
    );
}

#[test]
fn group_events_become_lines() {
    let names = |uid: &str| (uid == "1").then(|| "Lan".to_owned());
    let join = json!({"groupId": "g", "sourceId": "1",
                      "updateMembers": [{"id": "2", "dName": "An"}, {"id": "3", "dName": "Bình"}]});
    assert_eq!(group_event_group(&join).as_deref(), Some("g"));
    assert_eq!(group_event_actor(&join), "1");
    // Members added by someone else (the official "được X thêm vào nhóm").
    assert_eq!(
        group_event_text("join", &join, "me", names).as_deref(),
        Some("An, Bình were added to the group by Lan")
    );
    assert_eq!(
        group_event_text("remove_member", &join, "me", names).as_deref(),
        Some("Lan removed An, Bình from the group")
    );
    let rename = json!({"group_id": "g", "sourceId": "9", "groupName": "Nhà"});
    assert_eq!(
        group_event_text("update", &rename, "me", names).as_deref(),
        Some("Someone renamed the group to \u{201c}Nhà\u{201d}")
    );
    assert_eq!(group_event_text("join_request", &rename, "me", names), None);
}

#[test]
fn group_creation_and_joins_read_like_the_official_lines() {
    let names = |uid: &str| match uid {
        "1" => Some("Lan".to_owned()),
        "2" => Some("An".to_owned()),
        _ => None,
    };
    // A new group: the creator alone, then the members the creator added (the account first).
    let created = json!({"groupId": "g", "sourceId": "1", "creatorId": "1",
                         "updateMembers": [{"id": "1", "dName": "Lan"}]});
    assert_eq!(
        group_event_text("join", &created, "me", names).as_deref(),
        Some("Lan created the group")
    );
    let added = json!({"groupId": "g", "sourceId": "1", "creatorId": "1",
                       "updateMembers": [{"id": "2", "dName": "An"}, {"id": "me", "dName": "Tôi"}]});
    assert_eq!(
        group_event_text("join", &added, "me", names).as_deref(),
        Some("You, An were added to the group by Lan")
    );
    let only_me = json!({"groupId": "g", "sourceId": "1", "updateMembers": [{"id": "me"}]});
    assert_eq!(
        group_event_text("join", &only_me, "me", names).as_deref(),
        Some("You were added to the group by Lan")
    );
    let by_me = json!({"groupId": "g", "sourceId": "me", "updateMembers": [{"id": "2"}]});
    assert_eq!(
        group_event_text("join", &by_me, "me", names).as_deref(),
        Some("An was added to the group by you")
    );
    let self_join = json!({"groupId": "g", "sourceId": "2", "creatorId": "1",
                           "updateMembers": [{"id": "2", "dName": "An"}]});
    assert_eq!(
        group_event_text("join", &self_join, "me", names).as_deref(),
        Some("An joined the group")
    );
    let link =
        json!({"groupId": "g", "sourceId": "1", "info": {"group_link": "https://zalo.me/g/abc"}});
    assert_eq!(
        group_event_text("new_link", &link, "me", names).as_deref(),
        Some("Join group link: https://zalo.me/g/abc")
    );
}

#[test]
fn unknown_types_are_unsupported() {
    assert_eq!(
        content(&web("chat.zinstant.v9", json!({"foo": 1}))),
        Content::Unsupported {
            msg_type: "chat.zinstant.v9".into()
        }
    );
    // A string content stays readable, whatever the type.
    assert!(matches!(
        content(&web("chat.newthing", json!("xin chào"))),
        Content::Text { .. }
    ));
}

mod templates;

/// A message removed by an admin (phone type 33): a line naming who, no `%1$s`.
#[test]
fn admin_deleted_message_names_who_removed_it() {
    let custom = json!({
        "msg": {"vi": "%1$s đã xóa tin nhắn", "en": "%1$s removed this message"},
        "highLightsV2": [{"uid": 5, "dpn": "An"}]
    });
    let m = synced(
        33,
        "",
        json!({"params": json!({
            "original_type": 12, "is_deleted": true, "custom_message": custom.to_string()
        }).to_string()}),
        json!({}),
    );
    assert_eq!(
        content(&m),
        Content::Notice("An removed this message".into())
    );
}

/// A link without a `title` is titled from `params.mediaTitle` (music links) or its site.
#[test]
fn untitled_links_use_the_media_title_or_the_site() {
    let music = web(
        "chat.recommended",
        json!({"action": "recommened.link", "href": "https://music.test/s/1", "thumb": "https://t.test/a.jpg",
               "params": json!({"mediaTitle": "Song", "artist": "Band", "src": "music.test"}).to_string()}),
    );
    let Content::Link(l) = content(&music) else {
        panic!("a link")
    };
    assert_eq!((l.title.as_str(), l.description.as_str()), ("Song", "Band"));
    let bare = web(
        "chat.recommended",
        json!({"action": "recommened.link", "href": "https://www.site.test/p?x=1",
               "params": json!({"tType": 1}).to_string()}),
    );
    let Content::Link(l) = content(&bare) else {
        panic!("a link")
    };
    assert_eq!(l.title, "site.test");
}

/// A link sent by PC has the sender's text in `title` (the link itself when nothing else) and the
/// page's own title in `params.mediaTitle`: the card shows the page title and `params.src`.
#[test]
fn a_sent_link_card_shows_the_media_title_and_the_site() {
    let sent = web(
        "chat.recommended",
        json!({"action": "recommened.link", "href": "https://login.test/invite/1",
               "title": "https://login.test/invite/1", "description": "https://login.test/invite/1",
               "thumb": "",
               "params": json!({"mediaTitle": "Test Login", "src": "login.test", "type": 0}).to_string()}),
    );
    let Content::Link(l) = content(&sent) else {
        panic!("a link")
    };
    assert_eq!(l.title, "Test Login");
    assert_eq!(l.site, "login.test");
    assert_eq!(l.url, "https://login.test/invite/1");
}

/// A photo or video caption comes from `title`, or from the phone's "[Photo] caption" line.
#[test]
fn photo_and_video_captions() {
    let photo = web(
        "chat.photo",
        json!({"href": "https://p.test/jpg/a.jpg", "title": "from title"}),
    );
    let Content::Photo(p) = content(&photo) else {
        panic!("a photo")
    };
    assert_eq!(p.caption, "from title");
    let synced_photo = synced(
        3,
        "[Photo] from label",
        json!({"href": "https://p.test/jpg/a.jpg", "params": "{}"}),
        json!({}),
    );
    let Content::Photo(p) = content(&synced_photo) else {
        panic!("a photo")
    };
    assert_eq!(p.caption, "from label");
    let bare = synced(
        3,
        "[Photo]",
        json!({"href": "https://p.test/jpg/a.jpg", "params": "{}"}),
        json!({}),
    );
    let Content::Photo(p) = content(&bare) else {
        panic!("a photo")
    };
    assert_eq!(p.caption, "");
    let video = synced(
        19,
        "[Video] clip",
        json!({"href": "https://v.test/a", "params": "{}"}),
        json!({}),
    );
    let Content::Video(v) = content(&video) else {
        panic!("a video")
    };
    assert_eq!(v.caption, "clip");
}

#[test]
fn group_event_names_come_from_the_payload_the_creator_and_lookups() {
    let none = |_: &str| None::<String>;
    // Members carry their own names; the actor is only a uid nobody knows yet.
    let data = json!({"groupId": "g", "sourceId": "7",
        "updateMembers": [{"id": "3", "dName": "Ba"}, {"id": "4"}]});
    assert_eq!(
        group_event_text("join", &data, "me", none).as_deref(),
        Some("Ba, Someone were added to the group by Someone")
    );
    assert_eq!(
        group_event_unknown_users(&data, "me", none),
        ["7", "4"],
        "the uids to look up"
    );
    // Once looked up, the same event reads with every name.
    let known = |uid: &str| match uid {
        "7" => Some("Bảy".to_owned()),
        "4" => Some("Tư".to_owned()),
        _ => None,
    };
    assert_eq!(
        group_event_text("join", &data, "me", known).as_deref(),
        Some("Ba, Tư were added to the group by Bảy")
    );
    assert!(group_event_unknown_users(&data, "me", known).is_empty());
    // No `sourceId`: the group's creator acts.
    let created = json!({"groupId": "g", "creatorId": "7",
        "updateMembers": [{"id": "3", "dName": "Ba"}, {"id": "4", "dName": "Tư"}]});
    assert_eq!(
        group_event_text("join", &created, "me", known).as_deref(),
        Some("Ba, Tư were added to the group by Bảy")
    );
}

#[test]
fn a_system_line_names_highlighted_users_it_can_look_up() {
    let m = GroupMsg {
        msg_type: "chat.group".into(),
        content: json!({"params": {"msg": {"en": "%1$s was invited by %2$s"},
            "highLightsV2": [{"uid": "3", "dpn": "Ba"}, {"uid": "7"}]}}),
        ..GroupMsg::default()
    };
    assert_eq!(notice_unnamed_users(&m), ["7"]);
    let Content::Notice(before) = parse(&m).content else {
        panic!("a notice")
    };
    assert_eq!(before, "Ba was invited by Someone");
    let names = |uid: &str| (uid == "7").then(|| "Bảy".to_owned());
    let Content::Notice(after) = parse_named(&m, &names).content else {
        panic!("a notice")
    };
    assert_eq!(after, "Ba was invited by Bảy");
}

#[test]
fn a_sticker_set_card_names_its_pack_and_a_folder_is_marked() {
    let set = web(
        "chat.recommended",
        json!({"action": "recommened.stickerset", "title": "Pack", "params": "{\"id\":10123}"}),
    );
    assert!(matches!(content(&set), Content::Link(l) if l.sticker_pack == 10123));
    let folder = web(
        "share.file",
        json!({"title": "trip.zip", "params": {"fType": 2, "fileSize": "5"}}),
    );
    assert!(matches!(content(&folder), Content::File(f) if f.folder));
}

/// Types only the phone sends: shown when they carry what is needed, else named.
#[test]
fn phone_only_types() {
    let memo = web("chat.video.memo", json!({"href": "https://v.test/m.mp4"}));
    assert!(matches!(content(&memo), Content::Video(_)));
    let live = web(
        "chat.video.live.msg",
        json!({"params": "{\"streamUrlPlayback\":\"https://live.test/p.m3u8\"}"}),
    );
    assert!(matches!(content(&live), Content::Link(l) if l.title == LIVE_VIDEO_LABEL));
    // Not a web address: never offered to the browser.
    let odd = web(
        "chat.video.live.msg",
        json!({"params": "{\"streamUrlPlayback\":\"file:///etc/passwd\"}"}),
    );
    assert!(matches!(content(&odd), Content::Unsupported { .. }));
    let here = web(
        "chat.livelocation",
        json!({"params": "{\"lat\":21.0,\"long\":105.8}"}),
    );
    assert!(matches!(content(&here), Content::Location(l) if l.live && l.lat == "21.0"));
    for kind in ["chat.video.memo", "chat.video.live.msg", "chat.sync.theme"] {
        let empty = web(kind, json!({"title": "x", "params": "{}"}));
        assert_eq!(
            content(&empty),
            Content::Unsupported {
                msg_type: kind.into()
            },
            "{kind}"
        );
    }
}

/// A long name repeated by many placeholders must not build an enormous string.
#[test]
fn placeholders_cannot_blow_up_the_text() {
    let highlights = json!([{"uid": "1", "dpn": "n".repeat(10_000)}]);
    let msg = "%1$s ".repeat(10_000);
    let out = template::substitute(&msg, Some(&highlights), &|uid| uid.to_owned());
    assert!(out.len() <= msg.len() + 64 * 1024, "{}", out.len());
    let one = template::substitute("hi %1$s", Some(&highlights), &|uid| uid.to_owned());
    assert_eq!(one.len(), 3 + 10_000);
}

/// Deterministic pseudo-random bytes (xorshift with a fixed seed).
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

/// Message types with odd and cut off content and parameters must parse to something.
#[test]
fn random_content_never_panics() {
    const TYPES: [&str; 20] = [
        "webchat",
        "chat.photo",
        "chat.video.msg",
        "chat.gif",
        "chat.voice",
        "share.file",
        "chat.sticker",
        "chat.location.new",
        "chat.video.memo",
        "chat.video.live.msg",
        "chat.todo",
        "group.poll",
        "chat.ecard",
        "chat.webcontent",
        "chat.recommended",
        "chat.system",
        "group.event",
        "chat.delete",
        "chat.undo",
        "chat.list.action",
    ];
    const PIECES: [&str; 16] = [
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        "\"",
        "title",
        "params",
        "msg",
        "%1$s",
        "é",
        "\\",
        "-1",
        "99999999999999999999",
        "http://",
    ];
    for seed in 0..4000u64 {
        let text: String = noise(seed, 40)
            .into_iter()
            .map(|b| PIECES[usize::from(b) % PIECES.len()])
            .collect();
        let shaped = json!({
            "title": text, "description": text, "href": text, "thumb": text, "action": text,
            "params": text, "id": u64::MAX, "catId": -1, "type": seed,
        });
        let kind = TYPES[usize::try_from(seed).unwrap() % TYPES.len()];
        for body in [shaped, json!(text), json!(format!("{{\"params\":{text}}}"))] {
            let _ = content(&web(kind, body));
        }
    }
}

#[test]
fn system_lines_come_in_the_language_asked_for() {
    let m = from_value_lenient::<GroupMsg>(json!({
        "msgType": "chat.system",
        "content": {"label": "rendered somewhere", "params": {
            "msg": {"en": "Pinned", "vi": "Đã ghim"}}},
    }))
    .unwrap();
    let read = |code| with_language(code, || content(&m));
    assert!(matches!(read("en"), Content::Notice(t) if t == "Pinned"));
    assert!(matches!(read("vi"), Content::Notice(t) if t == "Đã ghim"));
    // Without one, and for a language Zalo does not send, English.
    assert!(matches!(content(&m), Content::Notice(t) if t == "Pinned"));
    assert!(matches!(read("fr"), Content::Notice(t) if t == "Pinned"));
}

/// Nesting from a message is bounded before anything walks it: the JSON parser stops at 128
/// levels, and a body that is JSON in a string is opened once.
#[test]
fn deeply_nested_content_does_not_overflow_the_stack() {
    let deep = format!("{}{}", "{\"a\":".repeat(100_000), "}".repeat(100_000));
    let list = "[".repeat(100_000);
    for kind in ["webchat", "chat.photo", "chat.recommended", "chat.undo"] {
        for body in [
            json!(deep),
            json!({"params": deep, "description": list}),
            json!({"title": "t", "params": format!("{{\"x\":{list}")}),
        ] {
            let _ = content(&web(kind, body));
        }
    }
    assert!(serde_json::from_str::<Value>(&deep).is_err());
}

#[test]
fn a_place_keeps_only_what_is_a_place() {
    let place = web(
        "chat.location.new",
        json!({
            "title": "Cafe\u{202e}\n\u{7}" , "description": "x".repeat(5_000),
            "href": "file:///etc/passwd", "thumb": "https://evil.test/map.png",
            "params": "{\"latitude\":91,\"longitude\":\"105.8\"}",
        }),
    );
    let Content::Location(l) = content(&place) else {
        panic!("a location");
    };
    assert_eq!((l.lat.as_str(), l.lng.as_str()), ("", ""));
    assert_eq!(l.label, "Cafe");
    assert_eq!(l.address.chars().count(), 300);
    assert_eq!(l.thumb, "", "not Zalo's host");
    for (thumb, kept) in [
        ("https://s.zadn.vn/a.jpg", true),
        ("http://s.zadn.vn/a.jpg", false),
        ("https://zadn.vn.evil.test/a.jpg", false),
        ("javascript:alert(1)", false),
    ] {
        let place = web(
            "chat.location.new",
            json!({"thumb": thumb, "params": {"latitude": "NaN", "longitude": "1"}}),
        );
        let Content::Location(l) = content(&place) else {
            panic!("a location");
        };
        assert_eq!(!l.thumb.is_empty(), kept, "{thumb}");
        assert_eq!(l.lat, "");
    }
}

#[test]
fn a_message_update_is_never_a_message() {
    let end = web(
        "chat.msg.update",
        json!({"action": "live.location.end",
               "params": "{\"globalMsgId\":123,\"lat\":21.5,\"long\":105.8}"}),
    );
    assert!(matches!(content(&end), Content::Location(l)
        if l.update_of.as_deref() == Some("123") && l.lat == "21.5"));
    let other = web(
        "chat.msg.update",
        json!({"action": "live.stream.end", "params": "{}"}),
    );
    assert!(matches!(content(&other), Content::Location(l) if l.update_of.as_deref() == Some("")));
}
