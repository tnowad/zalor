//! Found in review of the encrypted media sends: own sends that could not be forwarded, a
//! video's caption, a refused send, and what revealing a message later must keep.

use rand_core::OsRng;
use zalo_e2ee::media;
use zalo_e2ee::{Address, E2eeStore, LocalIdentity};
use zalor_model::{AttachCommand, LocalId, MediaSource, MessageBody, OutgoingItem};

use super::e2ee::{PEER, answer, devices, ready, ready_over, session_push};
use super::e2ee_media::{Others, group_of_three, in_clear, serve_until, uploaded, uploads};
use super::*;
use crate::real::stores::outbox_store::{self as store, Item, Payload, Saved};

/// A 1-1 chat with the phone of `u3`, encrypted.
fn chat() -> (Harness, ServerConn, Others) {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (h, conn) = ready(&mine, &phone);
    uploads(&h);
    let others = Others {
        stores: vec![(PEER, phone)],
        named: 0,
        frames: Vec::new(),
    };
    (h, conn, others)
}

fn api(endpoint: &str) -> String {
    format!(
        "{}/api/e2ee/pc/message/{endpoint}",
        host(DomainType::ChatE2ee)
    )
}

/// The first entry of the next request to `endpoint`, answered with `msgId` `id`.
fn exchange(
    h: &mut Harness,
    conn: &mut ServerConn,
    others: &mut Others,
    endpoint: &str,
    id: &str,
    command: Command,
) -> Value {
    let url = api(endpoint);
    let before = h.http.requests_to(&url).len();
    h.http.push_ok(&url, 200, &ok(&json!({"msgId": id})));
    h.send(command);
    let p = serve_until(h, conn, others, &url, before);
    let list: Value = serde_json::from_str(p["listParams"].as_str().unwrap()).unwrap();
    list[0].clone()
}

fn read(others: &mut Others, cipher: &Value) -> String {
    let plain = others
        .get(PEER)
        .decrypt(
            &mut OsRng,
            &Address::new(UID, 2),
            cipher.as_str().unwrap(),
            2,
        )
        .unwrap();
    String::from_utf8(plain).unwrap()
}

/// The bytes of the upload a keyed URL of an entry names.
fn body(h: &Harness, others: &mut Others, url: &Value) -> Vec<u8> {
    let url = url.as_str().unwrap();
    let key = read(others, &json!(media::key_param(url).unwrap()));
    uploaded(h, &media::with_key_param(url, &key))
}

fn forward(msg: &str) -> Command {
    Command::Forward {
        conv: u3(),
        msg: MsgId::new(msg),
        targets: vec![u3()],
        note: None,
        drop_caption: false,
    }
}

fn file(name: &str, bytes: &[u8]) -> Command {
    Command::Attach(AttachCommand::SendFiles {
        conv: u3(),
        items: vec![OutgoingItem {
            local_id: LocalId(1_800_000_000_900),
            source: MediaSource::Bytes {
                name: name.into(),
                data: bytes.to_vec().into(),
            },
            size: bytes.len() as u64,
        }],
    })
}

/// The echo of an encrypted send is dropped, and the message can be forwarded all the same.
#[test]
fn own_encrypted_sends_can_be_forwarded() {
    let (mut h, mut conn, mut others) = chat();
    let text = Command::SendText {
        conv: u3(),
        local_id: LocalId(1_800_000_000_800),
        text: "chữ của tôi".into(),
    };
    let e = exchange(&mut h, &mut conn, &mut others, "sms", "950", text);
    assert_eq!(read(&mut others, &e["message"]), "chữ của tôi");
    let e = exchange(
        &mut h,
        &mut conn,
        &mut others,
        "file",
        "951",
        file("r.pdf", b"%PDF mine"),
    );
    assert_eq!(body(&h, &mut others, &e["fileUrl"]), b"%PDF mine");
    read(&mut others, &e["prmE2EE"]);
    read(&mut others, &e["fileName"]);

    let again = exchange(&mut h, &mut conn, &mut others, "sms", "952", forward("950"));
    assert_eq!(read(&mut others, &again["message"]), "chữ của tôi");

    // The server has the ciphertext of the first upload to give back.
    let first = h
        .http
        .requests()
        .iter()
        .find(|r| r.url.path().ends_with("/asyncfile/upload"))
        .map(|r| r.multipart.as_ref().unwrap().parts[0].data.to_vec())
        .unwrap();
    h.http.serve_bytes("https://f.zdn.vn/1", 200, first);
    let again = exchange(
        &mut h,
        &mut conn,
        &mut others,
        "file",
        "953",
        forward("951"),
    );
    assert_eq!(body(&h, &mut others, &again["fileUrl"]), b"%PDF mine");
    read(&mut others, &again["prmE2EE"]);
    assert_eq!(read(&mut others, &again["fileName"]), "r.pdf");
    assert!(!in_clear(&h, &others.frames, b"r.pdf"));
    // It goes when the forward ends, which is after its requests were seen.
    let deadline = Instant::now() + WAIT;
    while std::fs::read_dir(h.dir.path().join("open"))
        .unwrap()
        .count()
        != 0
    {
        assert!(Instant::now() < deadline, "no decrypted copy stays");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A video's caption goes along into an encrypted chat, as a text of its own.
#[test]
fn a_forwarded_video_keeps_its_caption() {
    let (mut h, mut conn, mut others) = chat();
    let clip =
        zalor_video::testing::TempClip::new(&zalor_video::testing::sample_clip(10, 10, 5, false));
    let video = std::fs::read(clip.path()).unwrap();
    h.http
        .serve_bytes("https://plain.zdn.vn/v.mp4", 200, video.clone());
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [{"msgId": "65", "cliMsgId": "65",
            "uidFrom": "u5", "idTo": "g1", "dName": "N", "msgType": "chat.video.msg",
            "content": {"href": "https://plain.zdn.vn/v.mp4", "title": "xem này"},
            "ts": "1800000000065"}]}),
    );
    h.run_until("the video", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("65")).is_some())
    });
    for (endpoint, id) in [("forward", "960"), ("sms", "961")] {
        h.http
            .push_ok(&api(endpoint), 200, &ok(&json!({"msgId": id})));
    }
    h.send(Command::Forward {
        conv: g1(),
        msg: MsgId::new("65"),
        targets: vec![u3()],
        note: None,
        drop_caption: false,
    });
    let p = serve_until(&h, &mut conn, &mut others, &api("forward"), 0);
    let list: Value = serde_json::from_str(p["listParams"].as_str().unwrap()).unwrap();
    let e = list[0].clone();
    let info: Value = serde_json::from_str(e["msgInfo"].as_str().unwrap()).unwrap();
    assert_eq!(body(&h, &mut others, &info["videoUrl"]), video);
    for field in ["thumbUrl", "prmE2EE"] {
        let c = info[field].as_str().unwrap();
        let c = media::key_param(c).unwrap_or(c);
        read(&mut others, &json!(c));
    }
    let p = serve_until(&h, &mut conn, &mut others, &api("sms"), 0);
    let list: Value = serde_json::from_str(p["listParams"].as_str().unwrap()).unwrap();
    assert_eq!(read(&mut others, &list[0]["message"]), "xem này");
}

/// The server refusing the forward call a new voice message goes by: the message fails in the
/// chat, nothing is sent again by itself or without encryption, and a retry by hand encrypts
/// with a new key.
#[test]
fn a_refused_voice_message_fails_once_and_retries_with_a_new_key() {
    let (mut h, mut conn, mut others) = chat();
    let url = api("forward");
    let refused = json!({"error_code": 114, "error_message": "no", "data": null}).to_string();
    let at = Timestamp(1_800_000_000_000);
    let recording: std::sync::Arc<[u8]> = b"the same recording".to_vec().into();
    let command = h.state.send_voice(&u3(), recording, 900, at).unwrap();
    let local_id = match &command {
        Command::Attach(AttachCommand::SendVoice { item, .. }) => item.local_id,
        other => panic!("{other:?}"),
    };
    h.http.push_ok(&url, 200, &refused);
    h.send(command);
    serve_until(&h, &mut conn, &mut others, &url, 0);
    h.run_until("the failure", |s, _| {
        s.messages(&u3()).is_some_and(|w| {
            w.iter()
                .any(|m| matches!(m.status, zalor_model::DeliveryStatus::Failed { .. }))
        })
    });
    assert_eq!(h.http.requests_to(&url).len(), 1);

    let retry = h.state.retry_send(&u3(), local_id).expect("a retry");
    h.http.push_ok(&url, 200, &ok(&json!({"msgId": "970"})));
    h.send(retry);
    serve_until(&h, &mut conn, &mut others, &url, 1);
    h.run_until("sent", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("970")).is_some())
    });
    let uploads: Vec<Vec<u8>> = h
        .http
        .requests()
        .iter()
        .filter(|r| r.url.path().ends_with("/asyncfile/upload"))
        .map(|r| r.multipart.as_ref().unwrap().parts[0].data.to_vec())
        .collect();
    assert_eq!(uploads.len(), 2);
    assert_ne!(uploads[0], uploads[1], "a new key and nonce");
    for r in h.http.requests() {
        let path = r.url.path();
        assert!(
            path.contains("/e2ee/") || !path.ends_with("/forward"),
            "{path} is a plain send"
        );
    }
}

/// A message that fails to open waits for a key. Trying it again must not turn on a chat that
/// was turned off in the meantime.
#[test]
fn trying_again_does_not_turn_a_chat_on_again() {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, mut conn) = ready(&mine, &phone);
    // Sent by the account's own phone.
    conn.push(
        501,
        0,
        &json!({"msgs": [{"msgId": "41", "cliMsgId": "41", "uidFrom": "0", "idTo": PEER,
            "msgType": "webchat", "content": "AQID", "ts": "1800000000041", "cmd": 501,
            "e2ee": "{\"version\":0,\"compat_version\":0}", "paramsExt": {"platformType": 0}}]}),
    );
    h.run_until("the placeholder", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("41")).is_some())
    });
    conn.push(
        580,
        0,
        &session_push(580, "3", PEER, 0, &json!({"threadId": PEER})),
    );
    answer(&h, &mut conn, 545, &json!({}));
    h.run_until("turned off", |s, _| {
        s.security_notice(&u3()).is_some_and(|n| n.off)
    });
    // A session message of that phone opens: what waits of it is tried again.
    let to_pc = Address::new(UID, 2);
    let mut own = E2eeStore::with_identity(LocalIdentity::generate(&mut OsRng, 0, 0));
    let mut mine_bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    mine_bundle.prekey = None;
    own.build_session(&mut OsRng, &to_pc, &mine_bundle, 1)
        .unwrap();
    let init = own.encrypt(&to_pc, b"{\"subDevice\":[]}").unwrap().envelope;
    conn.push(
        543,
        1,
        &session_push(543, "4", UID, 0, &json!({"data": init})),
    );
    answer(&h, &mut conn, 544, &json!({"err": 0}));
    answer(&h, &mut conn, 545, &json!({}));
    // What the retry did was said before this later message arrives.
    conn.push(
        521,
        0,
        &json!({"lastActionId": "9", "groupMsgs": [{"msgId": "42", "cliMsgId": "42",
            "uidFrom": "u5", "idTo": "g1", "msgType": "webchat", "content": "later",
            "ts": "1800000000042"}]}),
    );
    h.run_until("a later message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("42")).is_some())
    });
    assert!(h.state.e2ee(&u3()).is_none(), "still not encrypted");
    assert!(h.state.security_notice(&u3()).is_some_and(|n| n.off));
}

/// A group message whose picture is not encrypted, read only once its key arrives, is marked as
/// it would have been on arrival.
#[test]
fn a_revealed_message_keeps_the_not_encrypted_mark() {
    let (mut h, conn, mut others) = group_of_three();
    let to_pc = Address::new(UID, 2);
    let store = others.get("u4");
    store.reset_own_sender_key("g1", "u4", 0);
    let dist = store.own_distribution(&mut OsRng, "g1", "u4", 0);
    let params = store
        .group_encrypt(&mut OsRng, "g1", "u4", 0, b"{\"width\":4}")
        .unwrap();
    let key = store.encrypt(&to_pc, &dist).unwrap().envelope;
    conn.push(
        552,
        0,
        &json!({"groupMsgs": [{"msgId": "89", "cliMsgId": "89", "uidFrom": "u4", "idTo": "g1",
            "msgType": "chat.photo", "content": {"href": "https://plain/p.jpg", "params": params},
            "ts": "1800000000800", "cmd": 552,
            "e2ee": "{\"version\":0,\"compat_version\":0}", "paramsExt": {"platformType": 0}}]}),
    );
    let msg = MsgId::new("89");
    h.run_until("the placeholder", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&msg).is_some())
    });
    assert!(!h.state.is_unencrypted(&msg));
    conn.push(
        561,
        0,
        &session_push(
            561,
            "77",
            "u4",
            0,
            &json!({"tId": "g1", "type": 2, "data": key}),
        ),
    );
    h.run_until("the picture, marked", |s, _| {
        s.is_unencrypted(&msg)
            && s.messages(&g1())
                .and_then(|w| w.by_server_id(&msg))
                .is_some_and(|m| matches!(m.body, MessageBody::Attachment(_)))
    });
}

/// Sets the disappearing time of `conv` and waits for the server's yes.
fn disappearing(h: &mut Harness, conv: &ConvId, ttl: i64) {
    let url = format!(
        "{}/api/conv/autodelete/updateConvers",
        host(DomainType::Conversation)
    );
    h.http.push_ok(&url, 200, &ok(&json!({})));
    // The read that follows the chat list comes first: the fake's list has no timers, and read
    // after the change it would take the time back.
    h.run_until("the times", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::Vanish(zalor_model::VanishEvent::Loaded(_))))
    });
    // The command itself: the model lets only a group's owner set it.
    h.send(Command::Vanish(zalor_model::VanishCommand::Set {
        conv: conv.clone(),
        ttl_ms: ttl,
    }));
    h.run_until("the setting", |s, _| s.conv_ttl(conv) == ttl);
}

/// Encrypted sends carry the chat's disappearing time, in a 1-1 chat and in a group.
#[test]
fn encrypted_sends_carry_the_disappearing_time() {
    let (mut h, mut conn, mut others) = chat();
    disappearing(&mut h, &u3(), 3_600_000);
    let text = Command::SendText {
        conv: u3(),
        local_id: LocalId(1_800_000_000_810),
        text: "mất sau một giờ".into(),
    };
    let e = exchange(&mut h, &mut conn, &mut others, "sms", "980", text);
    assert_eq!(e["ttl"], 3_600_000);
    read(&mut others, &e["message"]);
    let e = exchange(
        &mut h,
        &mut conn,
        &mut others,
        "file",
        "981",
        file("t.pdf", b"%PDF soon gone"),
    );
    assert_eq!(e["ttl"], 3_600_000);

    let (mut h, mut conn, mut others) = group_of_three();
    disappearing(&mut h, &g1(), 86_400_000);
    let url = format!("{}/api/e2ee/pc/group/sms", host(DomainType::ChatE2eeGroup));
    h.http.push_ok(
        &super::url::<zalo_client::api::GetGroupInfo>(),
        200,
        &ok(
            &json!({"gridInfoMap": {"g1": {"groupId": "g1", "memVerList":
            [format!("{UID}_0"), "u2_0", "u4_0"]}}}),
        ),
    );
    h.http.push_ok(&url, 200, &ok(&json!({"msgId": "982"})));
    h.send(Command::SendText {
        conv: g1(),
        local_id: LocalId(1_800_000_000_811),
        text: "mất sau một ngày".into(),
    });
    let p = serve_until(&h, &mut conn, &mut others, &url, 0);
    assert_eq!(p["ttl"], 86_400_000);
}

/// An encrypted group holding a video with a caption, ready to be forwarded.
fn captioned_video(caption: &str) -> (E2eeStore, Harness, ServerConn, Others) {
    let (phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let (mut h, conn) = ready(&mine, &phone);
    uploads(&h);
    let others = Others {
        stores: vec![(PEER, phone)],
        named: 0,
        frames: Vec::new(),
    };
    let clip =
        zalor_video::testing::TempClip::new(&zalor_video::testing::sample_clip(10, 10, 5, false));
    h.http.serve_bytes(
        "https://plain.zdn.vn/v.mp4",
        200,
        std::fs::read(clip.path()).unwrap(),
    );
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [{"msgId": "65", "cliMsgId": "65",
            "uidFrom": "u5", "idTo": "g1", "dName": "N", "msgType": "chat.video.msg",
            "content": {"href": "https://plain.zdn.vn/v.mp4", "title": caption},
            "ts": "1800000000065"}]}),
    );
    h.run_until("the video", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new("65")).is_some())
    });
    (mine, h, conn, others)
}

/// A forwarded video's caption that is refused after the video arrived: the forward counts as
/// sent, and the retry sends the caption alone, encrypted, also after a restart.
#[test]
fn a_refused_caption_is_retried_without_its_media() {
    let (mine, mut h, mut conn, mut others) = captioned_video("xem này");
    h.http
        .push_ok(&api("forward"), 200, &ok(&json!({"msgId": "960"})));
    let refused = json!({"error_code": 114, "error_message": "no", "data": null}).to_string();
    h.http.push_ok(&api("sms"), 200, &refused);
    h.send(Command::Forward {
        conv: g1(),
        msg: MsgId::new("65"),
        targets: vec![u3()],
        note: None,
        drop_caption: false,
    });
    serve_until(&h, &mut conn, &mut others, &api("sms"), 0);
    let failed_caption = |s: &State| {
        s.messages(&u3()).and_then(|w| {
            w.iter()
                .find(|m| matches!(m.status, zalor_model::DeliveryStatus::Failed { .. }))
                .and_then(|m| m.local_id)
        })
    };
    h.run_until("the caption, failed", |s, seen| {
        failed_caption(s).is_some()
            && seen.iter().any(|e| {
                matches!(e, ClientEvent::Forwarded { sent, failed }
                    if sent == &[u3()] && failed.is_empty())
            })
    });
    assert_eq!(h.http.requests_to(&api("forward")).len(), 1, "one video");
    let local_id = failed_caption(&h.state).unwrap();

    // The queue on disk has the caption and nothing of the video.
    let mut kept = Vec::new();
    let deadline = Instant::now() + WAIT;
    while !matches!(
        kept.first(),
        Some(Item {
            state: Saved::Failed(_),
            ..
        })
    ) {
        assert!(Instant::now() < deadline, "the caption is not on disk");
        kept = store::load(h.dir.path(), UID);
    }
    assert_eq!(kept.len(), 1);
    assert!(kept[0].encrypted);
    assert!(matches!(&kept[0].payload, Payload::Text(t) if t == "xem này"));
    drop((h, conn));

    let seed = |dir: &std::path::Path| {
        let written = store::save(dir, UID, &kept);
        assert!(written);
    };
    let (mut h, mut conn) = ready_over(&mine, &others.stores[0].1, seed);
    h.run_until("the caption, back", |s, _| failed_caption(s).is_some());
    let retry = h.state.retry_send(&u3(), local_id).expect("a retry");
    h.http
        .push_ok(&api("sms"), 200, &ok(&json!({"msgId": "961"})));
    h.send(retry);
    let p = serve_until(&h, &mut conn, &mut others, &api("sms"), 0);
    h.run_until("sent", |s, _| {
        s.messages(&u3())
            .is_some_and(|w| w.by_server_id(&MsgId::new("961")).is_some())
    });
    let list: Value = serde_json::from_str(p["listParams"].as_str().unwrap()).unwrap();
    assert!(list[0]["message"].is_string());
    assert!(!p.to_string().contains("xem này"), "not in clear");
    assert!(h.http.requests_to(&api("forward")).is_empty());
}

/// What is encrypted is the cleaned video: the recipient gets no place with it, whether it
/// goes as a video message or (a container no video message takes) as a file.
#[test]
fn a_video_is_cleaned_before_it_is_encrypted() {
    use super::e2ee_trust::{PLACE, tagged_clip};
    let tagged = tagged_clip();
    let video = std::fs::read(tagged.path()).unwrap();
    assert!(video.windows(PLACE.len()).any(|w| w == PLACE));
    let dir = tempfile::tempdir().unwrap();
    for (name, endpoint) in [("clip.mp4", "forward"), ("clip.3gp", "file")] {
        let (mut h, mut conn, mut others) = chat();
        let path = dir.path().join(name);
        std::fs::write(&path, &video).unwrap();
        let send = Command::Attach(AttachCommand::SendVideos {
            conv: u3(),
            items: vec![OutgoingItem {
                local_id: LocalId(1_800_000_000_900),
                source: MediaSource::Path(path),
                size: video.len() as u64,
            }],
            cover_ms: 0,
        });
        let e = exchange(&mut h, &mut conn, &mut others, endpoint, "980", send);
        let url = if endpoint == "forward" {
            let info: Value = serde_json::from_str(e["msgInfo"].as_str().unwrap()).unwrap();
            info["videoUrl"].clone()
        } else {
            e["fileUrl"].clone()
        };
        // A video message's URL carries its key the way `body` reads it.
        let bytes = body(&h, &mut others, &url);
        assert_eq!(bytes.len(), video.len(), "{name}");
        assert!(!bytes.windows(PLACE.len()).any(|w| w == PLACE), "{name}");
        // As it is read gives what cleaning it whole gives.
        let mut whole = video.clone();
        zalor_video::scrub::scrub(&mut whole).unwrap();
        assert!(bytes == whole, "{name}");
    }
}

fn forward_captioned(h: &mut Harness) {
    h.http
        .push_ok(&api("forward"), 200, &ok(&json!({"msgId": "960"})));
    h.send(Command::Forward {
        conv: g1(),
        msg: MsgId::new("65"),
        targets: vec![u3()],
        note: None,
        drop_caption: false,
    });
}

/// A caption whose place in the queue cannot be written waits, and goes once it can.
#[test]
fn a_caption_that_cannot_be_written_waits_and_goes_later() {
    let (_mine, mut h, mut conn, mut others) = captioned_video("xem này");
    let blocked = h
        .dir
        .path()
        .join(store::DIR)
        .join(format!("{UID}.json.tmp"));
    std::fs::create_dir_all(&blocked).unwrap();
    forward_captioned(&mut h);
    serve_until(&h, &mut conn, &mut others, &api("forward"), 0);
    h.run_until("the caption, waiting", |s, seen| {
        s.outbox()
            .iter()
            .any(|e| e.state == zalor_model::outbox::OutboxState::Waiting)
            && seen
                .iter()
                .any(|e| matches!(e, ClientEvent::Forwarded { .. }))
    });
    assert!(h.http.requests_to(&api("sms")).is_empty());
    h.http
        .push_ok(&api("sms"), 200, &ok(&json!({"msgId": "962"})));
    std::fs::remove_dir(&blocked).unwrap();
    serve_until(&h, &mut conn, &mut others, &api("sms"), 0);
    h.run_until("sent", |s, _| s.outbox().is_empty());
}

/// What is stopped while the caption is being written to the queue does not leave.
#[test]
fn a_caption_stopped_while_it_is_written_is_not_sent() {
    let (_mine, mut h, mut conn, mut others) = captioned_video("chỉ bài này");
    let (release, held) = tokio::sync::oneshot::channel();
    let gate = ("chỉ bài này", held);
    crate::real::outbox::CAPTION_GATE.lock().unwrap().push(gate);
    forward_captioned(&mut h);
    serve_until(&h, &mut conn, &mut others, &api("forward"), 0);
    h.run_until("the caption, queued", |s, _| !s.outbox().is_empty());
    h.send(Command::Outbox(zalor_model::outbox::OutboxCommand::Hold));
    h.send(Command::Outbox(zalor_model::outbox::OutboxCommand::Edit {
        local_id: LocalId(1),
    }));
    h.run_until("the hold was taken", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::OutboxTaken { .. }))
    });
    release.send(()).unwrap();
    h.run_until("held", |s, _| {
        s.outbox()
            .iter()
            .all(|e| e.state == zalor_model::outbox::OutboxState::Held)
    });
    assert!(h.http.requests_to(&api("sms")).is_empty());
}

fn two_files(h: &mut Harness) {
    let file = |id: u64, name: &str| OutgoingItem {
        local_id: LocalId(id),
        source: MediaSource::Bytes {
            name: name.into(),
            data: b"abc".to_vec().into(),
        },
        size: 3,
    };
    h.send(Command::Attach(AttachCommand::SendFiles {
        conv: u3(),
        items: vec![file(31, "a.txt"), file(32, "b.txt")],
    }));
}

fn delete_u3(h: &mut Harness) {
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
}

/// An encrypted file the server refused is not said to be on its way when its chat goes while
/// the rest of its batch is being sent.
#[test]
fn a_refused_encrypted_file_is_not_said_to_be_on_its_way() {
    let (mut h, mut conn, mut others) = chat();
    let refused = json!({"error_code": 114, "error_message": "no", "data": null}).to_string();
    h.http.push_ok(&api("file"), 200, &refused);
    let first = h.http.hold(&api("file"));
    two_files(&mut h);
    serve_until(&h, &mut conn, &mut others, &api("file"), 0);
    let second = h.http.hold(&api("file"));
    first.send(()).unwrap();
    serve_until(&h, &mut conn, &mut others, &api("file"), 1);
    let failed =
        |e: &ClientEvent| matches!(e, ClientEvent::SendFailed { local_id, .. } if local_id.0 == 31);
    h.run_until("the first failed", |s, seen| {
        !s.outbox().is_empty() && seen.iter().any(failed)
    });
    delete_u3(&mut h);
    let told = |e: &ClientEvent, id: u64| matches!(e, ClientEvent::OutboxRemoved { local_id, removed: false } if local_id.0 == id);
    h.run_until("told of the one that is out", |_, seen| {
        seen.iter().any(|e| told(e, 32))
    });
    assert!(!h.seen.iter().any(|e| told(e, 31)), "nothing of it arrives");
    drop(second);
}

#[test]
fn a_chat_deleted_while_an_encrypted_file_is_being_sent_is_told_of_it() {
    let (mut h, mut conn, mut others) = chat();
    let release = h.http.hold(&api("file"));
    h.http
        .route(&api("file"), |_| Ok(reply(ok(&json!({"msgId": "963"})))));
    h.send(file("a.txt", b"abc"));
    serve_until(&h, &mut conn, &mut others, &api("file"), 0);
    delete_u3(&mut h);
    h.run_until("told", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::OutboxRemoved { removed: false, .. }))
    });
    release.send(()).unwrap();
}
