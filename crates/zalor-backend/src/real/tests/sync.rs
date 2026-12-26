//! Sync from the phone and reconnects.

use super::*;
use zalor_model::search_filter::Filter;
use zalor_model::{
    HistoryOp, HistoryTarget, IncomingMessage, MessageBody, Reactions, State, Timestamp,
};

// ---- sync from phone ---------------------------------------------------------------------------

pub(super) mod phone {
    //! The phone side of Sync V2: encrypts to the `ik`/`ek` of a 590 body with zalo-sync's own
    //! sender path and serves the batch files over the scripted transport.

    use base64::Engine as _;
    use rand_core::OsRng;
    use serde_json::{Value, json};
    use zalo_client::testing::ScriptedTransport;
    use zalo_realtime::testing::ServerConn;
    use zalo_sync::history::{self, ConvType, Conversation, ConversationChunk, MessageChunk};
    use zalo_sync::keys::{KeyPair, PublicKey};
    use zalo_sync::sync::{create_metadata_cipher, encrypt_message};

    fn key(body: &Value, k: &str) -> PublicKey {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(body[k].as_str().unwrap())
            .unwrap();
        PublicKey::from_bytes(&raw).unwrap()
    }

    fn frame(chunk: &[u8]) -> Vec<u8> {
        let mut out = (chunk.len() as u32).to_le_bytes().to_vec();
        out.extend(chunk);
        out
    }

    fn control(conn: &ServerConn, act: &str, data: &Value) {
        assert!(conn.push(
            601,
            0,
            &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
                "content": {"act_type": "transfer_sync2", "act": act, "data": data.to_string()}}]}),
        ));
    }

    pub fn conversations() -> Vec<u8> {
        history::encode_chunk(&ConversationChunk {
            platform: 1,
            conversations: vec![
                Conversation {
                    conv_id: "GPEER".into(),
                    conv_type: ConvType::OneOne as i32,
                    last_ts: 1_700_000_000_900,
                    ..Conversation::default()
                },
                Conversation {
                    conv_id: "GG1".into(),
                    conv_type: ConvType::Group as i32,
                    last_ts: 1_700_000_000_800,
                    ..Conversation::default()
                },
            ],
        })
    }

    pub fn messages() -> Vec<u8> {
        let msg = |sender: &str, id: i64, ts: u64, text: &str| history::Message {
            sender_id: sender.into(),
            client_id: u64::try_from(id).unwrap() + 1000,
            msg_status: 3,
            msg_type: 1,
            timestamp: ts,
            global_id: id,
            content: text.into(),
            meta: None,
        };
        history::encode_chunk(&MessageChunk {
            platform: 1,
            partitions: vec![
                history::Partition {
                    id: "oneone/GPEER".into(),
                    messages: vec![
                        msg("GPEER", 701, 1_700_000_000_700, "từ điện thoại"),
                        msg("GSELF", 702, 1_700_000_000_900, "trả lời"),
                    ],
                },
                history::Partition {
                    id: "group/GG1".into(),
                    messages: vec![msg("GPEER", 801, 1_700_000_000_800, "nhóm cũ")],
                },
            ],
        })
    }

    /// Answers a 590 body like a confirming phone: prompt, confirm, then the metadata and the
    /// message batch carrying `payload`.
    pub fn answer(conn: &ServerConn, http: &ScriptedTransport, body: &Value, payload: &[u8]) {
        let phone = KeyPair::generate(&mut OsRng);
        let sync_id = body["syncId"].as_str().unwrap();
        let meta =
            create_metadata_cipher(&mut OsRng, &[], &phone, &key(body, "ik"), &key(body, "ek"));
        let url = |i: u32| format!("https://transfersync.test/api/{sync_id}/{i}/download?sig=x");
        http.serve_bytes(&url(0), 200, frame(&meta.ciphertext));
        http.serve_bytes(
            &url(1),
            200,
            frame(&encrypt_message(&mut OsRng, &meta.session, payload)),
        );
        control(
            conn,
            "transfer_status",
            &json!({"syncId": sync_id, "fromDevice": 0, "status": 3}),
        );
        control(
            conn,
            "transfer_status",
            &json!({"syncId": sync_id, "fromDevice": 0, "status": 4}),
        );
        control(
            conn,
            "upload_batch",
            &json!({"syncId": sync_id, "idx": 0, "isLast": 0, "err": 0,
            "batchType": 2, "msgUrl": url(0), "fromDevice": 0, "scopes": []}),
        );
        control(
            conn,
            "upload_batch",
            &json!({"syncId": sync_id, "idx": 1, "isLast": 1, "err": 0,
            "batchType": 1, "msgUrl": url(1), "fromDevice": 0, "scopes": []}),
        );
    }
}

/// The next request frame with `cmd` the client sent (pings and other frames are skipped),
/// answered with `{reqId, err: 0, ts}`. Returns the request's `data`.
pub(super) fn take_request(h: &Harness, conn: &mut ServerConn, cmd: u16) -> Value {
    let frame =
        h.rt.block_on(async {
            tokio::time::timeout(WAIT, async {
                loop {
                    let f = conn.next_frame().await?;
                    if f.cmd == cmd {
                        return Some(f);
                    }
                }
            })
            .await
        })
        .expect("timed out waiting for a request")
        .expect("socket closed");
    let v: Value = serde_json::from_slice(&frame.payload).unwrap();
    assert!(conn.push(cmd, 0, &json!({"reqId": v["reqId"], "err": 0, "ts": 1})));
    v["data"].clone()
}

pub(super) fn gid_routes(http: &ScriptedTransport) {
    http.route(&url::<DecryptGlobalIds>(), |req| {
        assert!(
            params(req)["globalUids"]
                .as_str()
                .unwrap()
                .contains("GPEER")
        );
        Ok(reply(ok(
            &json!({"data": {"GPEER": "u9", "GSELF": UID, "GG1": "g1"}}),
        )))
    });
    http.route(&url::<GetMiniProfiles>(), |_| {
        Ok(reply(ok(
            &json!({"u9": {"userId": "u9", "zaloName": "Chín"}}),
        )))
    });
}

#[test]
fn sync_from_phone_fills_one_to_one_threads_and_the_store() {
    let (mut h, mut conn) = restored();
    gid_routes(&h.http);
    let command = h.state.start_sync().unwrap();
    h.send(command);

    let conv_req = take_request(&h, &mut conn, 590);
    assert_eq!(conv_req["req"]["type"], "conversation");
    assert_eq!(conv_req["deviceName"], "box");
    phone::answer(&conn, &h.http, &conv_req, &phone::conversations());
    h.run_until("the phone prompt", |s, _| {
        s.sync_status()
            .is_some_and(|x| x.phase == SyncPhase::NeedsPhone)
    });
    let done = take_request(&h, &mut conn, 591);
    assert_eq!(done["reason"], 1);
    assert_eq!(done["syncId"], conv_req["syncId"]);

    let msg_req = take_request(&h, &mut conn, 590);
    assert_eq!(msg_req["req"]["type"], "message");
    assert_eq!(msg_req["ik"], conv_req["ik"]);
    phone::answer(&conn, &h.http, &msg_req, &phone::messages());
    assert_eq!(take_request(&h, &mut conn, 591)["reason"], 1);

    h.run_until("the sync to finish", |s, _| {
        s.sync_status()
            .is_some_and(|x| matches!(x.phase, SyncPhase::Done | SyncPhase::Failed))
    });
    let status = h.state.sync_status().unwrap().clone();
    assert_eq!(status.phase, SyncPhase::Done, "{}", status.text);
    assert!(status.text.contains("3 message"), "{}", status.text);

    // A new 1-1 thread, named, with both messages and the preview of the newest.
    let u9 = ConvId::new("u:u9");
    let c = h.state.conversation(&u9).expect("the synced 1-1 chat");
    assert_eq!(c.name, "Chín");
    assert_eq!(c.last_message.as_ref().unwrap().text, "trả lời");
    let rows: Vec<_> = h
        .state
        .messages(&u9)
        .unwrap()
        .iter()
        .map(|m| (m.body.preview_text(), m.outgoing))
        .collect();
    assert_eq!(
        rows,
        [
            ("từ điện thoại".to_owned(), false),
            ("trả lời".to_owned(), true)
        ]
    );
    // The existing group keeps its name and gets the synced message.
    assert_eq!(h.state.conversation(&g1()).unwrap().name, "Nhóm");
    assert!(
        h.state
            .messages(&g1())
            .is_some_and(|w| w.iter().any(|m| m.body.preview_text() == "nhóm cũ"))
    );
    assert_eq!(h.http.downloads().len(), 4);

    // The store keeps it, and opening the chat later reads it back.
    let store = HistoryStore::open(HistoryStore::dir_in(h.dir.path(), UID));
    assert_eq!(store.load(false, "u9").unwrap().unwrap().messages.len(), 2);
    assert!(h.dir.path().join(IDENTITY_FILE).exists());
}

#[test]
fn rejected_sync_is_reported() {
    let (mut h, mut conn) = restored();
    let command = h.state.start_sync().unwrap();
    h.send(command);
    let req = take_request(&h, &mut conn, 590);
    let sync_id = req["syncId"].as_str().unwrap();
    assert!(conn.push(
        601,
        0,
        &json!({"controls": [{"content": {"act_type": "transfer_sync2", "act": "transfer_status",
            "data": json!({"syncId": sync_id, "fromDevice": 0, "status": 6}).to_string()}}]}),
    ));
    assert_eq!(take_request(&h, &mut conn, 591)["reason"], 0);
    h.run_until("the failure", |s, _| {
        s.sync_status()
            .is_some_and(|x| x.phase == SyncPhase::Failed)
    });
    assert!(h.state.sync_status().unwrap().text.contains("rejected"));
}

/// A 1-1 chat synced earlier shows up in the chat list and its history comes from the store.
#[test]
fn stored_sync_fills_the_chat_list_and_one_to_one_history() {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start_with(
        Some(session),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
            gid_routes(http);
        },
        |root| {
            let conv = SyncedConversation {
                partition: "oneone/GPEER".into(),
                global_id: "GPEER".into(),
                group: false,
                thread_id: Some("u9".into()),
                last_ts: 1_700_000_000_999,
                last_msg_id: "702".into(),
                responded_by_me: true,
                messages: vec![SyncedMessage {
                    msg_id: "702".into(),
                    cli_msg_id: "5".into(),
                    uid_from: Some("u9".into()),
                    sender_gid: "GPEER".into(),
                    ts: 1_700_000_000_999,
                    msg_type: 1,
                    status: 4,
                    content: "đã lưu".into(),
                    meta: None,
                }],
            };
            // A 1-1 chat synced without messages: not a row, as in the official list.
            let empty = SyncedConversation {
                partition: "oneone/GEMPTY".into(),
                global_id: "GEMPTY".into(),
                thread_id: Some("u8".into()),
                last_ts: 1_700_000_001_500,
                last_msg_id: String::new(),
                responded_by_me: false,
                messages: Vec::new(),
                ..conv.clone()
            };
            let result = SyncResult {
                conversations: vec![conv, empty],
                ..SyncResult::default()
            };
            HistoryStore::open(HistoryStore::dir_in(root, UID))
                .save(&result, 1)
                .unwrap();
        },
    );
    let u9 = ConvId::new("u:u9");
    h.run_until("the chat list with the synced chat", |s, _| {
        s.conversation(&u9).is_some()
    });
    assert!(h.state.conversation(&ConvId::new("u:u8")).is_none());
    let c = h.state.conversation(&u9).unwrap();
    assert_eq!(c.name, "Chín");
    assert_eq!(c.last_message.as_ref().unwrap().text, "đã lưu");
    open(&mut h, &u9);
    h.run_until("the stored history", |s, _| {
        s.messages(&u9).is_some_and(|w| !w.is_empty())
    });
    let w = h.state.messages(&u9).unwrap();
    assert_eq!(w.len(), 1);
    assert!(w.notice().is_none());
    // The synced copy is searchable (accent-insensitive) through the persisted index.
    let command = h
        .state
        .search_stored("da luu", &zalor_model::search_filter::Filter::default())
        .unwrap();
    h.send(command);
    h.run_until("the stored hits", |s, _| s.stored_hits().is_some());
    let (_, hits) = h.state.stored_hits().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].conv, u9);
}

/// A dropped socket shows "reconnecting" (with the retry number) and comes back by itself; a
/// server close 3000 (`NOT_AUTHENTICATED`) is retried too, as the official client does.
#[test]
fn dropped_connection_reconnects() {
    let (mut h, conn) = restored();
    drop(conn);
    h.run_until("reconnecting", |_, seen| {
        seen.iter().any(|e| {
            matches!(
                e,
                ClientEvent::Connection(ConnectionState::Reconnecting { attempt: 1, .. })
            )
        })
    });
    let conn = h.accept();
    h.run_until("online again", |s, _| {
        s.connection() == ConnectionState::Online
    });
    conn.close(3000, "");
    let _conn = h.accept();
    h.run_until("online after 3000", |s, _| {
        s.connection() == ConnectionState::Online
    });
    assert_eq!(h.state.terminated(), None);
}

/// After another session took the connection over, "Reconnect" takes it back.
#[test]
fn reconnect_after_takeover() {
    let (mut h, conn) = restored();
    conn.take_over();
    h.run_until("terminated", |s, _| s.terminated().is_some());
    h.send(Command::Reconnect);
    let _conn = h.accept();
    h.run_until("online again", |s, _| {
        s.connection() == ConnectionState::Online
    });
    assert_eq!(h.state.terminated(), None);
}

/// 300 kept messages of the chat with `u9`, one of them removed since.
fn with_kept_history(device: &DeviceId) -> Harness {
    let session = stored_session(device);
    let u9 = ConvId::new("u:u9");
    let at = u9.clone();
    Harness::start_with(
        Some(session),
        device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
            gid_routes(http);
        },
        move |root| {
            let history = crate::cache::history::History::open(root, UID).unwrap();
            let ops: Vec<HistoryOp> = (1000..1300)
                .map(|n| HistoryOp::Put {
                    conv: at.clone(),
                    message: Box::new(IncomingMessage {
                        server_id: MsgId::new(n.to_string()),
                        local_id: None,
                        sender: UserId::new("u9"),
                        ts: Timestamp(1_600_000_000_000 + n),
                        body: MessageBody::Text(format!("kept {n}")),
                        reactions: Reactions::default(),
                    }),
                    ttl: 0,
                    plain: false,
                })
                .collect();
            history.apply(&ops).unwrap();
            history
                .apply(&[HistoryOp::Delete {
                    conv: at.clone(),
                    msg: MsgId::new("1298"),
                }])
                .unwrap();
        },
    )
}

/// What this device kept of a 1-1 chat is paged, jumped into and searched; a removed message of
/// the synced copy stays removed.
#[test]
fn the_history_on_this_device_is_paged_jumped_into_and_searched() {
    let device = device();
    let u9 = ConvId::new("u:u9");
    let mut h = with_kept_history(&device);
    h.run_until("the chat list", |s, _| s.conversations().len() >= 2);
    let load = |before: Option<&str>| Command::LoadHistory {
        conv: u9.clone(),
        before: before.map(MsgId::new),
        limit: 50,
    };
    let count = |s: &State| s.messages(&u9).map_or(0, zalor_model::MessageWindow::len);
    h.send(load(None));
    h.run_until("the newest page", |s, _| count(s) == 50);
    assert!(h.state.messages(&u9).unwrap().has_older());
    h.send(load(Some("1249")));
    h.run_until("the older page", |s, _| count(s) == 100);

    h.send(Command::LoadHistoryUntil {
        conv: u9.clone(),
        target: HistoryTarget::Message(MsgId::new("1100")),
        before: Some(MsgId::new("1199")),
    });
    h.run_until("the jump", |s, _| {
        s.messages(&u9)
            .is_some_and(|w| w.by_server_id(&MsgId::new("1100")).is_some())
    });
    assert_eq!(count(&h.state), 100 + 99 + 25);

    let command = h
        .state
        .search_stored("kept 1005", &zalor_model::search_filter::Filter::default())
        .unwrap();
    h.send(command);
    h.run_until("the hits", |s, _| s.stored_hits().is_some());
    let (_, hits) = h.state.stored_hits().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message.server_id, MsgId::new("1005"));
}

/// A day is found and the chat is searched in what this device kept.
#[test]
fn the_history_on_this_device_is_entered_by_day_and_searched_whole() {
    let device = device();
    let u9 = ConvId::new("u:u9");
    let mut h = with_kept_history(&device);
    h.run_until("the chat list", |s, _| s.conversations().len() >= 2);
    h.send(Command::LoadHistory {
        conv: u9.clone(),
        before: None,
        limit: 50,
    });
    h.run_until("the newest page", |s, _| s.messages(&u9).is_some());

    // A day: the first message from then on, and everything from it.
    let day = HistoryTarget::Since(Timestamp(1_600_000_000_000 + 1050));
    h.send(Command::LoadHistoryUntil {
        conv: u9.clone(),
        target: day.clone(),
        before: Some(MsgId::new("1250")),
    });
    h.run_until("the day", |s, _| s.history_located(&u9, &day).is_some());
    assert_eq!(
        h.state.history_located(&u9, &day),
        Some(Some(&MsgId::new("1050")))
    );
    let missing = HistoryTarget::Message(MsgId::new("7"));
    h.send(Command::LoadHistoryUntil {
        conv: u9.clone(),
        target: missing.clone(),
        before: None,
    });
    h.run_until("not here", |s, _| {
        s.history_located(&u9, &missing).is_some()
    });
    assert_eq!(h.state.history_located(&u9, &missing), Some(None));

    // The search of this chat reads all of it, what was removed left out.
    let filter = Filter::default();
    let command = h.state.request_history_search(&u9, "kept 129", &filter);
    h.send(command);
    h.run_until("the matches", |s, _| {
        !s.history_hits(&u9, "kept 129", &filter).is_empty()
    });
    let ids: Vec<&str> = h
        .state
        .history_hits(&u9, "kept 129", &filter)
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "1290", "1291", "1292", "1293", "1294", "1295", "1296", "1297", "1299"
        ]
    );
}

/// A disappearing message paged back from the history still has its time in the model, and the
/// global search does not show what was recalled here but is still in the synced copy.
#[test]
fn a_paged_disappearing_message_still_vanishes() {
    let device = device();
    let u9 = ConvId::new("u:u9");
    let at = u9.clone();
    let now = i64::try_from(std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis())).unwrap();
    let mut h = Harness::start_with(
        Some(stored_session(&device)),
        &device,
        |http| {
            me_reply(http);
            chat_list_replies(http);
            gid_routes(http);
        },
        move |root| {
            let history = crate::cache::history::History::open(root, UID).unwrap();
            history
                .apply(&[HistoryOp::Put {
                    conv: at.clone(),
                    message: Box::new(IncomingMessage {
                        server_id: MsgId::new("4242"),
                        local_id: None,
                        sender: UserId::new("u9"),
                        ts: Timestamp(now),
                        body: MessageBody::Text("soon gone".into()),
                        reactions: Reactions::default(),
                    }),
                    ttl: 3_600_000,
                    plain: false,
                }])
                .unwrap();
        },
    );
    h.run_until("the chat list", |s, _| s.conversations().len() >= 2);
    h.send(Command::LoadHistory {
        conv: u9.clone(),
        before: None,
        limit: 50,
    });
    let id = MsgId::new("4242");
    let held = |s: &State| {
        s.messages(&u9)
            .is_some_and(|w| w.by_server_id(&id).is_some())
    };
    h.run_until("the page", |s, _| held(s));
    h.state.sweep_vanished(now + 7_200_000);
    assert!(!held(&h.state), "it kept no disappearing time");
}

/// What the phone sends for two groups the chat list has no message of: `g7` with its own
/// picture and a last line by somebody unknown, `g8` without a picture.
fn bare_groups() -> (Vec<u8>, Vec<u8>) {
    use zalo_sync::history::{self, ConvType, Conversation, ConversationChunk, MessageChunk};
    let ids = ["GSEVEN", "GEIGHT"];
    let conversations = ids.map(|id| Conversation {
        conv_id: id.into(),
        conv_type: ConvType::Group as i32,
        last_ts: 1_700_000_000_800,
        ..Conversation::default()
    });
    let partitions = ids.map(|id| history::Partition {
        id: format!("group/{id}"),
        messages: vec![history::Message {
            sender_id: "GOTHER".into(),
            client_id: 1801,
            msg_status: 3,
            msg_type: 1,
            timestamp: 1_700_000_000_800,
            global_id: 801,
            content: "nhóm cũ".into(),
            meta: None,
        }],
    });
    (
        history::encode_chunk(&ConversationChunk {
            platform: 1,
            conversations: conversations.into(),
        }),
        history::encode_chunk(&MessageChunk {
            platform: 1,
            partitions: partitions.into(),
        }),
    )
}

/// The conversations a phone sync adds get their pictures and sender names at once, not at the
/// next start.
#[test]
fn synced_rows_get_pictures_and_sender_names() {
    let device = device();
    let session = stored_session(&device);
    let mut h = Harness::start(Some(session), &device, |http| {
        me_reply(http);
        http.route(&url::<ListHidden>(), |_| {
            Ok(reply(encrypted(&json!({"pin": null, "threads": []}))))
        });
        http.route(&url::<GetGroupList>(), |_| {
            Ok(reply(ok(
                &json!({"version": "1", "gridVerMap": {"g7": "1", "g8": "1"}}),
            )))
        });
        http.route(&url::<GetGroupInfo>(), |_| {
            Ok(reply(ok(&json!({"gridInfoMap": {
                "g7": {"groupId": "g7", "name": "Bảy", "totalMember": 3,
                    "avt": "https://ava.test/g7.jpg"},
                "g8": {"groupId": "g8", "name": "Tám", "totalMember": 3,
                    "memVerList": ["u7_1"]},
            }}))))
        });
        http.route(&url::<GetLastMsgs>(), |_| {
            Ok(reply(ok(&json!({"groupMsgs": [], "msgs": []}))))
        });
        http.push_ok(
            &url::<GetFriends>(),
            200,
            &ok(&json!([{"userId": "u9", "displayName": "Chín",
                "avatar": "https://ava.test/u9.jpg"}])),
        );
        http.route(&url::<DecryptGlobalIds>(), |req| {
            let asked = params(req)["globalUids"].as_str().unwrap().to_owned();
            let known = json!({"GPEER": "u9", "GSELF": UID, "GOTHER": "u7",
                "GG1": "g1", "GSEVEN": "g7", "GEIGHT": "g8"});
            let found: serde_json::Map<_, _> = known
                .as_object()
                .unwrap()
                .iter()
                .filter(|(gid, _)| asked.contains(gid.as_str()))
                .map(|(gid, id)| (gid.clone(), id.clone()))
                .collect();
            Ok(reply(ok(&json!({"data": found}))))
        });
        http.route(&url::<GetMiniProfiles>(), |_| {
            Ok(reply(ok(
                &json!({"u7": {"userId": "u7", "zaloName": "Bảy Lạ"}}),
            )))
        });
    });
    let mut conn = h.accept();
    h.run_until("online", |s, _| s.connection() == ConnectionState::Online);
    let command = h.state.start_sync().unwrap();
    h.send(command);
    // Zstd frames and protobuf messages both concatenate.
    let (groups, lines) = bare_groups();
    let conversations = [phone::conversations(), groups].concat();
    let messages = [phone::messages(), lines].concat();
    for payload in [conversations, messages] {
        let req = take_request(&h, &mut conn, 590);
        phone::answer(&conn, &h.http, &req, &payload);
        take_request(&h, &mut conn, 591);
    }

    let g7 = ConvId::new("g:g7");
    let g8 = ConvId::new("g:g8");
    let u9 = ConvId::new("u:u9");
    h.run_until("the pictures and names", |s, _| {
        let picture = |id| {
            s.conversation(id)
                .and_then(|c| c.avatar_url.as_deref())
                .map(str::to_owned)
        };
        picture(&u9).as_deref() == Some("https://ava.test/u9.jpg")
            && picture(&g7).as_deref() == Some("https://ava.test/g7.jpg")
            && s.conversation(&g8)
                .is_some_and(|c| !c.top_members.is_empty())
            && s.display_name(&UserId::new("u7")) == "Bảy Lạ"
    });
}
