//! The queue of unsent messages: order, lost answers, echoes, restarts and accounts.

use zalo_client::api::unverified::SendText;
use zalo_client::http::TransportError;
use zalor_model::outbox::{OutboxCommand, OutboxState, REASON_UNCONFIRMED};
use zalor_model::{LocalId, MediaSource, OutgoingItem};

use super::*;
use crate::real::stores::outbox_store::{self as store, Item, Payload, Saved};

/// Signed in with the chat list loaded, and the realtime connection not yet up: offline.
pub(super) fn offline(
    prepare: impl FnOnce(&std::path::Path),
    script: impl FnOnce(&ScriptedTransport),
) -> Harness {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start_with(
        Some(session),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
            http.route(&url::<GroupDelivered>(), |_| Ok(reply(ok(&json!("")))));
            http.route(&url::<SubtabSeen>(), |_| {
                Ok(reply(ok(&json!({"status": 0}))))
            });
            script(http);
        },
        prepare,
    );
    h.run_until("the chat list", |s, _| s.conversations().len() == 2);
    h
}

pub(super) fn online(h: &mut Harness) -> ServerConn {
    let conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    conn
}

pub(super) fn acks(http: &ScriptedTransport) {
    let next = Arc::new(std::sync::atomic::AtomicU64::new(900));
    for path in [url::<SendText>(), url::<SendGroupText>()] {
        let next = next.clone();
        http.route(&path, move |_| {
            let id = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(reply(ok(&json!({"msgId": id.to_string()}))))
        });
    }
}

pub(super) fn say(h: &mut Harness, conv: &ConvId, text: &str) -> LocalId {
    let command = h
        .state
        .send_text(conv, text, Timestamp(1_800_000_000_000))
        .unwrap();
    let Command::SendText { local_id, .. } = command.clone() else {
        panic!("{command:?}")
    };
    h.send(command);
    local_id
}

pub(super) fn states(s: &State) -> Vec<OutboxState> {
    s.outbox().iter().map(|e| e.state.clone()).collect()
}

/// The texts sent, in the order of the requests.
pub(super) fn sent(h: &Harness) -> Vec<String> {
    let (user, group) = (url::<SendText>(), url::<SendGroupText>());
    h.http
        .requests()
        .iter()
        .filter(|r| r.url.as_str().starts_with(&user) || r.url.as_str().starts_with(&group))
        .map(|r| params(r)["message"].as_str().unwrap().to_owned())
        .collect()
}

pub(super) fn item(conv: &str, id: u64, text: &str, state: Saved) -> Item {
    let now = super::super::map::now().millis();
    Item {
        conv: conv.into(),
        ids: vec![id],
        queued_at: now,
        waiting_since: now,
        encrypted: false,
        backlog: false,
        chosen: None,
        state,
        or_else: None,
        cancelled: Vec::new(),
        payload: Payload::Text(text.into()),
    }
}

fn texts(h: &Harness, conv: &ConvId) -> Vec<String> {
    h.state
        .messages(conv)
        .map(|w| w.iter().map(|m| m.body.preview_text()).collect())
        .unwrap_or_default()
}

#[test]
fn what_is_written_offline_waits_and_goes_in_order_across_chats() {
    let mut h = offline(|_| {}, acks);
    say(&mut h, &g1(), "một");
    say(&mut h, &u3(), "hai");
    say(&mut h, &g1(), "ba");
    h.run_until("queued", |s, _| s.outbox_queued() == 3);
    assert!(sent(&h).is_empty(), "nothing goes while offline");
    let _conn = online(&mut h);
    h.run_until("all sent", |s, _| {
        s.outbox().is_empty()
            && [g1(), u3()].iter().all(|c| {
                s.messages(c)
                    .is_some_and(|w| w.iter().all(|m| m.server_id.is_some()))
            })
    });
    assert_eq!(sent(&h), ["một", "hai", "ba"]);
}

#[test]
fn a_lost_answer_is_never_repeated_and_the_echo_settles_it() {
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    h.http.push_err(&url::<SendText>(), TransportError::Timeout);
    let id = say(&mut h, &u3(), "chào");
    h.run_until("unconfirmed", |s, _| {
        states(s) == [OutboxState::Unconfirmed]
    });
    assert!(matches!(
        &h.state.messages(&u3()).unwrap().by_local_id(id).unwrap().status,
        DeliveryStatus::Failed { reason } if reason == REASON_UNCONFIRMED
    ));
    assert_eq!(
        h.state.retry_send(&u3(), id),
        None,
        "the user is asked first"
    );
    assert!(h.state.outbox_question().is_some());
    let echo = json!({"msgs": [{"msgId": "950", "cliMsgId": id.0.to_string(), "uidFrom": "0",
        "idTo": "u3", "msgType": "webchat", "content": "chào", "ts": "1700000000000"}]});
    assert!(conn.push(501, 0, &echo));
    assert!(conn.push(501, 0, &echo));
    say(&mut h, &u3(), "sau");
    h.http
        .push_ok(&url::<SendText>(), 200, &ok(&json!({"msgId": "951"})));
    h.run_until("both", |s, _| {
        s.outbox().is_empty()
            && s.messages(&u3())
                .is_some_and(|w| w.by_server_id(&MsgId::new("951")).is_some())
    });
    assert_eq!(texts(&h, &u3()), ["chào", "sau"], "one row each");
    assert_eq!(sent(&h), ["chào", "sau"], "the lost one was sent once");
}

#[test]
fn a_send_that_found_no_connection_is_tried_again_by_itself() {
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    h.http.push_err(
        &url::<SendText>(),
        TransportError::Connect("refused".into()),
    );
    h.http
        .push_ok(&url::<SendText>(), 200, &ok(&json!({"msgId": "960"})));
    let id = say(&mut h, &u3(), "lại");
    h.run_until("sent", |s, _| {
        s.messages(&u3())
            .and_then(|w| w.by_local_id(id))
            .is_some_and(|m| m.server_id == Some(MsgId::new("960")))
    });
    let requests = h.requests_to(&url::<SendText>(), 2);
    assert_eq!(
        params(&requests[0])["clientId"],
        params(&requests[1])["clientId"]
    );
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::SendFailed { .. })),
        "the first try is not news"
    );
}

#[test]
fn after_a_restart_each_message_is_where_it_was() {
    let mut old = item("u:u3", 4, "cũ", Saved::Waiting);
    old.waiting_since -= 2 * 60 * 60 * 1000;
    let mut items = [
        item("g:g1", 1, "đang chờ", Saved::Waiting),
        item("u:u3", 2, "đang gửi", Saved::Sending),
        item("u:u3", 3, "bị từ chối", Saved::Failed("x".into())),
        old,
    ];
    // Written in the same millisecond, so that the chat shows them as they stand here.
    let at = items[0].queued_at;
    for i in &mut items {
        i.queued_at = at;
    }
    let mut h = offline(|root| store::save_ok(root, UID, &items), acks);
    h.run_until("the queue", |s, _| s.outbox().len() == 4);
    assert_eq!(
        states(&h.state),
        [
            OutboxState::Waiting,
            OutboxState::Unconfirmed,
            OutboxState::Failed("x".into()),
            OutboxState::Waiting,
        ]
    );
    assert_eq!(texts(&h, &u3()), ["đang gửi", "bị từ chối", "cũ"]);
    let _conn = online(&mut h);
    h.run_until("the old one held, the fresh one sent", |s, _| {
        s.outbox().len() == 3 && states(s)[2] == OutboxState::Held
    });
    assert_eq!(sent(&h), ["đang chờ"]);
    let command = h.state.send_held().expect("held messages");
    h.send(command);
    h.run_until("sent", |s, _| s.outbox().len() == 2);
    assert_eq!(sent(&h), ["đang chờ", "cũ"]);
    // Deleting the rest empties the file.
    for id in [2, 3] {
        let command = h.state.delete_queued(LocalId(id)).expect("deletable");
        h.send(command);
    }
    h.run_until("empty", |s, seen| {
        s.outbox().is_empty() && matches!(seen.last(), Some(ClientEvent::Outbox(e)) if e.is_empty())
    });
    let file = store::path(h.dir.path(), UID).unwrap();
    wait_until("the file is gone", || !file.exists());
}

fn upload() -> String {
    format!("{}/api/message/asyncfile/upload", host(DomainType::File))
}

pub(super) fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_lost_group_message_is_found_in_the_history_and_not_sent_again() {
    let items = [item("g:g1", 7, "trong nhóm", Saved::Sending)];
    let page = json!({"groupMsgs": [{"msgId": "970", "cliMsgId": "7", "uidFrom": "0",
        "idTo": "g1", "msgType": "webchat", "content": "trong nhóm", "ts": "1800000000100"}]});
    let mut h = offline(
        |root| store::save_ok(root, UID, &items),
        move |http| {
            http.route(&url::<GetGroupRecent>(), move |_| {
                Ok(reply(encrypted(&json!(page.to_string()))))
            });
        },
    );
    let _conn = online(&mut h);
    h.run_until("settled", |s, seen| {
        s.outbox().is_empty()
            && seen
                .iter()
                .any(|e| matches!(e, ClientEvent::SendAcked { .. }))
    });
    assert!(sent(&h).is_empty());
}

#[test]
fn another_accounts_queue_is_neither_shown_nor_sent_and_sign_out_removes_only_its_own() {
    let mine = [item("u:u3", 1, "của tôi", Saved::Failed("x".into()))];
    let theirs = [item("u:u3", 2, "của người khác", Saved::Waiting)];
    let mut h = offline(
        |root| {
            store::save_ok(root, UID, &mine);
            store::save_ok(root, "999", &theirs);
        },
        acks,
    );
    let _conn = online(&mut h);
    say(&mut h, &u3(), "mới");
    h.run_until("sent", |s, _| {
        states(s) == [OutboxState::Failed("x".into())]
            && s.messages(&u3())
                .is_some_and(|w| w.iter().any(|m| m.server_id.is_some()))
    });
    assert_eq!(sent(&h), ["mới"]);
    let root = h.dir.path().to_owned();
    h.send(Command::Logout);
    wait_until("this account's queue is removed", || {
        !store::path(&root, UID).unwrap().exists()
    });
    assert_eq!(store::load(&root, "999").len(), 1);
}

#[test]
fn a_message_of_an_encrypted_chat_never_goes_in_the_clear() {
    let mut secret = item("u:u3", 1, "bí mật", Saved::Waiting);
    secret.encrypted = true;
    let mut h = offline(|root| store::save_ok(root, UID, &[secret]), acks);
    let _conn = online(&mut h);
    h.run_until("refused", |s, _| {
        matches!(states(s).as_slice(), [OutboxState::Failed(r)] if r == "outbox.reason_was_encrypted")
    });
    assert!(sent(&h).is_empty());
}

/// A file picked while offline goes from the queue's own copy, after the original is gone.
#[test]
fn a_queued_file_is_copied_and_sent_from_the_copy() {
    let mut h = offline(
        |_| {},
        |http| {
            http.route(&upload(), |_| Ok(reply(super::reactions::api_error(114))));
        },
    );
    let original = h.dir.path().join("báo cáo.txt");
    std::fs::write(&original, b"noi dung tep").unwrap();
    let local_id = LocalId(1_800_000_000_500);
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: u3(),
        items: vec![OutgoingItem {
            local_id,
            source: MediaSource::Path(original.clone()),
            size: 12,
        }],
    }));
    let copy = store::files_dir(h.dir.path(), UID)
        .unwrap()
        .join(local_id.0.to_string())
        .join("báo cáo.txt");
    wait_until("the copy", || {
        store::load(h.dir.path(), UID)
            .first()
            .is_some_and(|i| i.payload.files()[0].path.is_relative())
    });
    assert_eq!(std::fs::read(&copy).unwrap(), b"noi dung tep");
    std::fs::remove_file(&original).unwrap();
    let _conn = online(&mut h);
    h.run_until("refused by the server", |s, _| {
        matches!(states(s).as_slice(), [OutboxState::Failed(_)])
    });
    let uploads = h.requests_to(&upload(), 1);
    let part = &uploads[0].multipart.as_ref().unwrap().parts[0];
    assert_eq!(part.data.as_ref(), b"noi dung tep");
    // The command of a user's "Delete" removes the copy too.
    h.send(Command::Outbox(OutboxCommand::Delete { local_id }));
    wait_until("the copy is removed", || !copy.exists());
}

/// Pictures and videos are cleaned of where they were made before the queue copies them: no
/// other form of them lies there, and what goes out later is that copy.
#[test]
fn the_queue_keeps_pictures_and_videos_without_their_location() {
    use zalor_model::AttachCommand;
    const SECRET: &[u8] = b"+10.7769+106.7009";
    let holds = |data: &[u8]| data.windows(SECRET.len()).any(|w| w == SECRET);
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(4, 4)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let mut exif = b"Exif\0\0".to_vec();
    exif.extend_from_slice(SECRET);
    let mut photo = jpeg[..2].to_vec();
    photo.extend([0xff, 0xe1]);
    photo.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    photo.extend(exif);
    photo.extend_from_slice(&jpeg[2..]);
    let mut clip = zalor_video::testing::sample_clip(10, 10, 5, false);
    clip.extend(u32::try_from(SECRET.len() + 8).unwrap().to_be_bytes());
    clip.extend_from_slice(b"uuid");
    clip.extend_from_slice(SECRET);

    let mut h = offline(
        |_| {},
        |http| {
            http.route(&upload(), |_| Ok(reply(super::reactions::api_error(114))));
        },
    );
    let pick = |name: &str, data: &[u8], id: u64| {
        let path = h.dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        OutgoingItem {
            local_id: LocalId(id),
            source: MediaSource::Path(path),
            size: data.len() as u64,
        }
    };
    let (video, picture) = (
        pick("phim.3gp", &clip, 1_800_000_000_601),
        pick("hình.jpg", &photo, 1_800_000_000_602),
    );
    let pasted = OutgoingItem {
        local_id: LocalId(1_800_000_000_603),
        source: MediaSource::Bytes {
            data: photo.clone().into(),
            name: "dán.jpg".into(),
        },
        size: photo.len() as u64,
    };
    h.send(Command::Attach(AttachCommand::SendVideos {
        conv: u3(),
        items: vec![video],
        cover_ms: 700,
    }));
    h.send(Command::Attach(AttachCommand::SendPhotos {
        conv: u3(),
        items: vec![picture, pasted],
        hd: false,
    }));
    wait_until("the copies", || {
        let items = store::load(h.dir.path(), UID);
        items.len() == 2
            && items
                .iter()
                .flat_map(|i| i.payload.files())
                .all(|f| f.path.is_relative() && !f.path.as_os_str().is_empty())
    });
    let dir = store::files_dir(h.dir.path(), UID).unwrap();
    let items = store::load(h.dir.path(), UID);
    assert!(matches!(
        items[0].payload,
        Payload::Videos { cover_ms: 700, .. }
    ));
    for file in items.iter().flat_map(|i| i.payload.files()) {
        let copy = std::fs::read(dir.join(&file.path)).unwrap();
        assert!(!holds(&copy), "{}", file.name);
        assert_eq!(copy.len() as u64, file.size, "{}", file.name);
    }
    let _conn = online(&mut h);
    let uploads = h.requests_to(&upload(), 1);
    let part = &uploads[0].multipart.as_ref().unwrap().parts[0];
    assert!(!holds(part.data.as_ref()));
    assert_eq!(part.data.len(), clip.len(), "the video, cleaned in place");
}
