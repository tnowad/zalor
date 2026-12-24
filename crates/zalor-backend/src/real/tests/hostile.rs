//! Whatever is pushed down the socket, the app keeps working: damaged and hostile messages,
//! reactions, recalls, receipts, typing and control events go through the backend and into the
//! model, and an ordinary message still arrives afterwards. Fixed seed.

use super::*;

/// Deterministic pseudo-random numbers (xorshift).
struct Rand(u64);

impl Rand {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

const TYPES: &[&str] = &[
    "webchat",
    "chat.photo",
    "chat.sticker",
    "chat.recommended",
    "chat.link",
    "chat.video.msg",
    "chat.voice",
    "share.file",
    "chat.gif",
    "chat.doodle",
    "chat.location.new",
    "group.poll",
    "chat.todo",
    "chat.ecard",
    "chat.webcontent",
    "chat.list.action",
    "chat.undo",
    "chat.delete",
    "group",
    "chat.sync.theme",
    "chat.unknown",
    "",
];

const KEYS: &[&str] = &[
    "7",
    "action",
    "actions",
    "actionList",
    "actionType",
    "attach",
    "childnumber",
    "content",
    "contactUid",
    "customMsg",
    "data",
    "description",
    "duration",
    "fileExt",
    "fileSize",
    "groupId",
    "group_layout_id",
    "hd",
    "height",
    "href",
    "id",
    "id_in_group",
    "items",
    "item",
    "mentions",
    "msg",
    "params",
    "phone",
    "quote",
    "styles",
    "textProperties",
    "thumb",
    "title",
    "total_item_in_group",
    "updateMembers",
    "url",
    "width",
    "uid",
    "msgId",
    "cliMsgId",
    "uidFrom",
    "idTo",
    "msgType",
    "ts",
    "topicId",
    "topic",
    "members",
    "pinTopic",
    "reacts",
    "rMsg",
    "gMsgID",
    "cMsgID",
    "rIcon",
    "rType",
    "globalMsgId",
    "isAnonymous",
    "question",
    "creatorId",
    "time",
    "options",
    "highLightsV2",
    "boardType",
    "start",
    "end",
    "len",
    "pos",
    "st",
    "type",
];

const WORDS: &[&str] = &[
    "",
    "0",
    "-1",
    "1",
    "u2",
    "g1",
    "99999999999999999999",
    "18446744073709551615",
    "[:-",
    "%1$s %2$s %1$s",
    "https://x.test/a.jpg",
    "file:///etc/passwd",
    "a\u{202e}b\u{2066}c",
    "👨\u{200d}👩\u{200d}👧\u{200d}👦🇻🇳",
    ":) /-heart :-((",
    "\0\r\n\t",
    "{",
    "[]",
    "null",
    "join",
    "create",
    "update",
    "remove",
    "typing",
    "pin",
    "group",
    "fr",
    "voip",
    "conv_settings",
];

fn word(r: &mut Rand) -> String {
    let w = r.pick(WORDS);
    match r.below(8) {
        0 => w.repeat(1 + r.below(2000)),
        1 => format!("{w}{}", "\u{301}".repeat(r.below(3000))),
        2 => format!("{w}{}{w}", "\n".repeat(r.below(2000))),
        _ => w.to_owned(),
    }
}

fn number(r: &mut Rand) -> Value {
    match r.below(5) {
        0 => json!(i64::MIN),
        1 => json!(u64::MAX),
        2 => json!(-1),
        3 => json!(1.5e308),
        _ => json!(r.below(100)),
    }
}

fn value(r: &mut Rand, depth: u8) -> Value {
    match r.below(if depth > 3 { 4 } else { 9 }) {
        0 => Value::Null,
        1 => number(r),
        2 | 3 => Value::String(word(r)),
        4 => Value::Array((0..r.below(4)).map(|_| value(r, depth + 1)).collect()),
        // JSON inside a string, as `params` is sent.
        5 => Value::String(object(r, depth + 1).to_string()),
        _ => object(r, depth + 1),
    }
}

fn object(r: &mut Rand, depth: u8) -> Value {
    Value::Object(
        (0..r.below(9))
            .map(|_| (r.pick(KEYS).to_owned(), value(r, depth)))
            .collect(),
    )
}

fn message(rand: &mut Rand, i: usize) -> Value {
    let mut m = json!({
        "msgId": format!("{}", 1000 + i), "cliMsgId": format!("{i}"),
        "uidFrom": rand.pick(&["u2", "u3", "0"]), "idTo": rand.pick(&["g1", UID]),
        "msgType": rand.pick(TYPES), "ts": "1800000000100",
    });
    let o = m.as_object_mut().unwrap();
    o.insert("content".into(), value(rand, 0));
    // Now and then the envelope is damaged too.
    for _ in 0..rand.below(4) {
        let key = rand.pick(KEYS).to_owned();
        let v = value(rand, 1);
        o.insert(key, v);
    }
    m
}

/// One push: a command and its data.
fn push(r: &mut Rand, i: usize) -> (u16, Value) {
    match r.below(8) {
        0 => (501, json!({"msgs": [message(r, i)]})),
        1 | 2 => (521, json!({"groupMsgs": [message(r, i)]})),
        3 => (
            612,
            json!({"reacts": [message(r, i)], "reactGroups": [object(r, 0)]}),
        ),
        4 => {
            let kind = r.pick(&[
                "group",
                "fr",
                "voip",
                "conv_settings",
                "voice2text",
                "file_done",
            ]);
            let act = r.pick(&[
                "join",
                "update",
                "add",
                "remove",
                "update_topic",
                "new_pin_topic",
            ]);
            (
                601,
                json!({"controls": [{"content": {
                "act_type": kind, "act": act, "data": value(r, 0)}}]}),
            )
        }
        5 => {
            let kind = r.pick(&["typing", "gtyping"]);
            (
                602,
                json!({"actions": [{"act_type": "typing", "act": kind, "data": value(r, 0)}]}),
            )
        }
        6 => (
            502,
            json!({"delivereds": [object(r, 0)], "seens": [object(r, 0)],
            "groupSeens": [object(r, 0)]}),
        ),
        _ => (504, object(r, 0)),
    }
}

#[test]
fn hostile_pushes_leave_the_app_working() {
    let (mut h, conn) = restored();
    let mut r = Rand(0x9E37_79B9_7F4A_7C15);
    for i in 0..1500 {
        let (cmd, data) = push(&mut r, i);
        assert!(conn.push(cmd, 0, &data));
    }
    assert!(conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "900001", "cliMsgId": "900001",
        "uidFrom": "u3", "idTo": UID, "msgType": "webchat", "content": "still here",
        "ts": "1900000000000"}]})
    ));
    h.run_until("the message after the storm", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("900001")).is_some())
            || s.conversation(&u3()).is_some_and(|c| {
                c.last_message
                    .as_ref()
                    .is_some_and(|p| p.text == "still here")
            })
    });
    for c in h.state.conversations() {
        let line = c.last_message.as_ref().map_or("", |p| &p.text);
        assert!(line.chars().count() <= zalor_model::PREVIEW_CHARS + 1);
    }
}

/// Answers of the server that hold anything at all, to the reads the app makes.
#[test]
fn hostile_answers_leave_the_app_working() {
    let (mut h, conn) = restored();
    let r = std::sync::Mutex::new(Rand(0x2545_F491_4F6C_DD1D));
    h.http.route("https://", move |_| {
        let mut r = r.lock().unwrap();
        let data = value(&mut r, 0);
        Ok(reply(match r.below(8) {
            0 => word(&mut r),
            1 => ok(&data),
            _ => encrypted(&data),
        }))
    });
    for _ in 0..40 {
        h.send(Command::LoadConversations);
        for conv in [u3(), ConvId::new("g:g1")] {
            h.send(Command::LoadHistory {
                conv: conv.clone(),
                before: None,
                limit: 50,
            });
            h.send(Command::LoadGroupMembers { conv });
        }
        h.send(Command::LoadStickerPacks);
        h.send(Command::LoadStickerStore);
        h.send(Command::SearchStickers {
            keyword: "a".into(),
        });
        h.send(Command::LoadStickers { pack: 1 });
        h.send(Command::LoadStickerPackInfo { id: 1 });
        h.send(Command::LoadSticker { cate_id: 1, id: 1 });
        h.send(Command::LoadSuggestKeywords);
        h.send(Command::LoadQuickMessages);
    }
    assert!(conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "900001", "cliMsgId": "900001",
        "uidFrom": "u3", "idTo": UID, "msgType": "webchat", "content": "still here",
        "ts": "1900000000000"}]})
    ));
    h.run_until("the message after the storm", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("900001")).is_some())
            || s.conversation(&u3()).is_some_and(|c| {
                c.last_message
                    .as_ref()
                    .is_some_and(|p| p.text == "still here")
            })
    });
}
