//! What the user takes back while it is on its way: it is not shown as gone, it is said when it
//! may still arrive, and what did not leave after all does not leave later. Each order is
//! forced by holding a request.

use zalo_client::api::unverified::SendText;
use zalo_client::http::TransportError;
use zalor_model::outbox::{OutboxCommand, OutboxState};
use zalor_model::{AttachCommand, ClientEvent, DeliveryStatus, LocalId, MediaSource, OutgoingItem};

use super::e2ee::{refused, restored_after, send_now};
use super::outbox::{acks, item, offline, online, say, sent, states, wait_until};
use super::reactions::api_error;
use super::*;
use crate::real::e2ee::shared::tests::Other;
use crate::real::e2ee::store_path;
use crate::real::e2ee::trust::STATE_UNKNOWN;
use crate::real::stores::outbox_store::{self as store, Item, Payload, QueuedFile, Saved};

fn refused_too_late(events: &[ClientEvent], id: LocalId) -> bool {
    events.iter().any(
        |e| matches!(e, ClientEvent::OutboxRemoved { local_id, removed: false } if *local_id == id),
    )
}

fn voice_url() -> String {
    format!("{}/api/message/forward", host(DomainType::File))
}

/// Sends the recording `id` to `u3`, up to its sending request.
fn voice_under_way(h: &mut Harness, conn: &mut ServerConn, id: u64) {
    super::e2ee_media::uploads(h);
    h.send(Command::Attach(AttachCommand::SendVoice {
        conv: u3(),
        item: file(id),
        duration_ms: 1000,
    }));
    h.requests_to(&upload_url(), 1);
    super::e2ee_media::name_uploads(h, conn, &mut 0);
    h.requests_to(&voice_url(), 1);
}

/// A text whose request is held and then finds no connection: `while_held` happens between.
fn unsent_after(while_held: impl FnOnce(&mut Harness, LocalId)) -> (Harness, ServerConn, LocalId) {
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    let answer = h.http.hold(&url::<SendText>());
    // A route: the script is one queue for all addresses, and others' requests would take it.
    h.http.route(&url::<SendText>(), |_| {
        Err(TransportError::Connect("down".into()))
    });
    let id = say(&mut h, &u3(), "đang đi");
    h.requests_to(&url::<SendText>(), 1);
    h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
    while_held(&mut h, id);
    answer.send(()).unwrap();
    (h, conn, id)
}

#[test]
fn a_delete_that_comes_too_late_is_said_and_the_message_stays_in_view() {
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    let answer = h.http.hold(&url::<SendText>());
    h.http.route(&url::<SendText>(), |_| {
        Ok(reply(ok(&json!({"msgId": "950"}))))
    });
    let id = say(&mut h, &u3(), "đang đi");
    h.requests_to(&url::<SendText>(), 1);
    // Asked from a view that had not heard yet that it left.
    h.send(Command::Outbox(OutboxCommand::Delete { local_id: id }));
    h.run_until("told", |_, seen| refused_too_late(seen, id));
    let shown = h
        .state
        .messages(&u3())
        .is_some_and(|w| w.iter().any(|m| m.local_id == Some(id)));
    assert!(shown, "shown as gone");
    answer.send(()).unwrap();
    h.run_until("arrived", |s, _| s.outbox().is_empty());
}

#[test]
fn a_chat_deleted_while_its_message_is_on_its_way_is_not_sent_later() {
    let (mut h, _conn, id) = unsent_after(|h, id| {
        let command = h.state.delete_conversation(&u3()).unwrap();
        h.send(command);
        h.run_until("told", |_, seen| refused_too_late(seen, id));
    });
    h.run_until("stopped", |s, _| {
        states(s) == [OutboxState::Failed("outbox.reason_chat_deleted".into())]
    });
    assert_eq!(sent(&h), ["đang đi"], "{id}: not asked again");
}

#[test]
fn what_is_held_while_on_its_way_does_not_go_again_by_itself() {
    let (mut h, _conn, _) = unsent_after(|h, _| {
        h.send(Command::Outbox(OutboxCommand::Hold));
        // Answered after the command before it was taken.
        h.send(Command::Outbox(OutboxCommand::Edit {
            local_id: LocalId(1),
        }));
        h.run_until("taken", |_, seen| {
            seen.iter()
                .any(|e| matches!(e, ClientEvent::OutboxTaken { .. }))
        });
    });
    h.run_until("held", |s, _| states(s) == [OutboxState::Held]);
    assert_eq!(sent(&h), ["đang đi"]);
}

fn file(id: u64) -> OutgoingItem {
    OutgoingItem {
        local_id: LocalId(id),
        source: MediaSource::Bytes {
            data: b"abc".to_vec().into(),
            name: format!("{id}.txt"),
        },
        size: 3,
    }
}

fn upload_url() -> String {
    format!("{}/api/message/asyncfile/upload", host(DomainType::File))
}

fn upload_url_group() -> String {
    format!("{}/api/group/asyncfile/upload", host(DomainType::File))
}

/// Two files of one batch, the first upload held.
fn batch_under_way() -> (Harness, ServerConn, tokio::sync::oneshot::Sender<()>) {
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    let release = h.http.hold(&upload_url());
    h.send(Command::Attach(AttachCommand::SendFiles {
        conv: u3(),
        items: vec![file(11), file(12)],
    }));
    h.requests_to(&upload_url(), 1);
    // Heard by the model too: what is waited for from here on is news.
    h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
    (h, conn, release)
}

#[test]
fn a_file_cancelled_before_its_turn_in_a_batch_is_not_uploaded() {
    let (mut h, _conn, release) = batch_under_way();
    h.send(Command::Attach(AttachCommand::Cancel {
        local_id: LocalId(12),
    }));
    h.send(Command::Attach(AttachCommand::Cancel {
        local_id: LocalId(11),
    }));
    h.run_until("both cancelled", |s, _| s.outbox().is_empty());
    drop(release);
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

#[test]
fn signing_out_stops_the_rest_of_a_batch() {
    let (mut h, _conn, release) = batch_under_way();
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    // Nobody is left to take the answer: the send was dropped with the account.
    let mut release = release;
    h.rt.block_on(async {
        tokio::time::timeout(WAIT, release.closed())
            .await
            .expect("the upload is still awaited");
    });
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

/// Once the request that sends a voice message is made, a cancel cannot take it back.
#[test]
fn a_cancel_after_the_sending_request_is_said_not_claimed() {
    let mut h = offline(|_| {}, acks);
    let mut conn = online(&mut h);
    let release = h.http.hold(&voice_url());
    h.http
        .route(&voice_url(), |_| Ok(reply(ok(&json!({"msgId": "960"})))));
    let id = LocalId(21);
    voice_under_way(&mut h, &mut conn, 21);
    let sent = params(&h.http.requests_to(&voice_url())[0]);
    assert_eq!(sent["msgType"], 3);
    assert!(
        sent["msgInfo"]
            .as_str()
            .unwrap()
            .contains("https://f.zdn.vn/1")
    );
    h.send(Command::Attach(AttachCommand::Cancel { local_id: id }));
    h.send(Command::Outbox(OutboxCommand::Delete { local_id: id }));
    h.run_until("the cancel was taken", |_, seen| refused_too_late(seen, id));
    release.send(()).unwrap();
    h.run_until("sent", |s, seen| {
        s.outbox().is_empty()
            && seen
                .iter()
                .filter(|e| matches!(e, ClientEvent::OutboxRemoved { removed: false, .. }))
                .count()
                == 2
    });
    assert!(
        !h.seen.iter().any(|e| {
            matches!(e, ClientEvent::SendFailed { reason, .. } if reason == "cancelled")
        })
    );
}

/// Messages that wait for a key store that another process keeps and that cannot vouch for
/// their chats: `first` gets "một" and "ba", `second` gets "hai" between them.
struct StoreShut {
    h: Harness,
    _conn: ServerConn,
    other: Other,
    kept: Vec<u8>,
}

impl StoreShut {
    fn new(first: &ConvId, second: &ConvId) -> Self {
        let mut other = None;
        let (mut h, conn) = restored_after(
            Some(&zalo_e2ee::E2eeStore::default()),
            |dir| {
                let mut holder = Other::on_plain(dir, UID);
                assert_eq!(holder.ask("encrypt-and-hold 9999"), "held");
                other = Some(holder);
            },
            crate::real::e2ee::shared::WAIT_OPEN,
        );
        acks(&h.http);
        let ordinary = send_now(&mut h, &g1(), "trước");
        h.run_until("an ordinary ack", |s, _| {
            s.messages(&g1())
                .and_then(|w| w.by_local_id(ordinary))
                .is_some_and(|m| m.server_id.is_some())
        });
        let path = store_path(h.dir.path(), UID);
        let kept = std::fs::read(&path).unwrap();
        std::fs::write(&path, b"{").unwrap();
        let one = send_now(&mut h, first, "một");
        assert_eq!(refused(&mut h, first, one), STATE_UNKNOWN);
        let two = send_now(&mut h, second, "hai");
        // In the chat of "một" it waits behind that, without being tried.
        if first != second {
            assert_eq!(refused(&mut h, second, two), STATE_UNKNOWN);
        }
        send_now(&mut h, first, "ba");
        h.run_until("three waiting", |s, _| s.outbox().len() == 3);
        assert_eq!(sent(&h), ["trước"]);
        Self {
            h,
            _conn: conn,
            other: other.unwrap(),
            kept,
        }
    }

    fn open_store(&mut self) {
        std::fs::write(store_path(self.h.dir.path(), UID), &self.kept).unwrap();
        assert_eq!(self.other.ask(""), "released");
    }
}

/// `command` takes back what waits in `first`: when the store opens, only `second`'s goes.
/// Had the others been released they would have gone around it, "một" ahead of it.
fn taken_back_while_the_store_is_shut(
    first: &ConvId,
    second: &ConvId,
    reason: &str,
    command: impl FnOnce(&mut Harness) -> Command,
) {
    let mut shut = StoreShut::new(first, second);
    let command = command(&mut shut.h);
    shut.h.send(command);
    let stopped = OutboxState::Failed(reason.to_owned());
    shut.h.run_until("stopped", |s, _| {
        states(s).iter().filter(|x| **x == stopped).count() == 2
    });
    shut.open_store();
    shut.h.run_until("only the other goes", |s, _| {
        states(s) == [stopped.clone(), stopped.clone()]
    });
    assert_eq!(sent(&shut.h), ["trước", "hai"]);
}

#[test]
fn with_nothing_taken_back_what_waited_for_the_store_goes_once_each_and_in_order() {
    let mut shut = StoreShut::new(&g1(), &u3());
    shut.open_store();
    shut.h.run_until("all gone", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&shut.h), ["trước", "một", "hai", "ba"]);
}

#[test]
fn a_chat_deleted_while_its_messages_wait_for_the_store_gets_none_of_them() {
    taken_back_while_the_store_is_shut(&g1(), &u3(), "outbox.reason_chat_deleted", |h| {
        h.state.delete_conversation(&g1()).unwrap()
    });
}

#[test]
fn a_person_blocked_while_messages_wait_for_the_store_gets_none_of_them() {
    taken_back_while_the_store_is_shut(&u3(), &g1(), "outbox.reason_blocked", |_| {
        Command::Contacts(zalor_model::ContactsCommand::Block {
            user: UserId::new("u3"),
        })
    });
}

#[test]
fn a_group_left_while_messages_wait_for_the_store_gets_none_of_them() {
    taken_back_while_the_store_is_shut(&g1(), &u3(), "outbox.reason_left", |h| {
        use zalo_client::api::group_admin::LeaveGroup;
        h.http
            .route(&url::<LeaveGroup>(), |_| Ok(reply(ok(&json!({})))));
        Command::GroupAdmin(zalor_model::AdminCommand::Leave {
            conv: g1(),
            silent: false,
        })
    });
}

#[test]
fn what_is_held_while_it_waits_for_the_store_goes_only_when_asked() {
    let mut shut = StoreShut::new(&g1(), &g1());
    shut.h.send(Command::Outbox(OutboxCommand::Hold));
    shut.h.run_until("held", |s, _| {
        states(s) == [OutboxState::Held, OutboxState::Held, OutboxState::Held]
    });
    // Written after the hold, in another chat: it shows that the store opened.
    let later = send_now(&mut shut.h, &u3(), "sau");
    assert_eq!(refused(&mut shut.h, &u3(), later), STATE_UNKNOWN);
    shut.open_store();
    shut.h.run_until("only the later one goes", |s, _| {
        states(s) == [OutboxState::Held, OutboxState::Held, OutboxState::Held]
    });
    assert_eq!(sent(&shut.h), ["trước", "sau"]);
    let command = shut.h.state.send_held().expect("held");
    shut.h.send(command);
    shut.h.run_until("all gone", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&shut.h), ["trước", "sau", "một", "hai", "ba"]);
}

#[test]
fn signing_out_while_messages_wait_for_the_store_sends_none_of_them() {
    let mut shut = StoreShut::new(&g1(), &u3());
    shut.h.send(Command::Logout);
    shut.h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    shut.open_store();
    let queue = crate::real::stores::outbox_store::path(shut.h.dir.path(), UID).unwrap();
    wait_until("the queue is gone with the account", || !queue.exists());
    assert_eq!(sent(&shut.h), ["trước"]);
}

#[test]
fn what_waits_for_the_store_goes_as_soon_as_it_is_let_go() {
    let mut shut = StoreShut::new(&g1(), &g1());
    let path = store_path(shut.h.dir.path(), UID);
    crate::real::e2ee::NO_TIMER.lock().unwrap().push(path);
    // The timer's first round may have begun already: it ends before the store is let go.
    std::thread::sleep(Duration::from_millis(1500));
    shut.open_store();
    shut.h.run_until("all gone", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&shut.h), ["trước", "một", "hai", "ba"]);
}

fn delete_u3(h: &mut Harness) {
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
}

#[test]
fn a_chat_deleted_before_a_file_is_asked_for_says_nothing_of_it() {
    let (mut h, _conn, release) = batch_under_way();
    delete_u3(&mut h);
    h.run_until("both stopped", |s, _| s.outbox().is_empty());
    drop(release);
    assert!(
        !h.seen
            .iter()
            .any(|e| matches!(e, ClientEvent::OutboxRemoved { removed: false, .. })),
        "neither may still arrive"
    );
    assert_eq!(h.state.info(), None);
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

#[test]
fn a_chat_deleted_while_a_voice_message_is_being_sent_is_told_of_it() {
    let mut h = offline(|_| {}, acks);
    let mut conn = online(&mut h);
    let release = h.http.hold(&voice_url());
    h.http
        .route(&voice_url(), |_| Ok(reply(ok(&json!({"msgId": "961"})))));
    voice_under_way(&mut h, &mut conn, 22);
    h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
    delete_u3(&mut h);
    h.run_until("told", |_, seen| refused_too_late(seen, LocalId(22)));
    assert!(h.state.info().is_some(), "the user sees it");
    release.send(()).unwrap();
    h.run_until("arrived", |s, _| s.outbox().is_empty());
}

/// Zalo's answer for a session it no longer has, met by a request beside the one under test.
fn expire(h: &mut Harness) {
    h.http
        .push_ok(&url::<GetGroupRecent>(), 200, &api_error(600));
    for command in h.state.open_conversation(&g1()) {
        h.send(command);
    }
    h.run_until("the expiry", |s, _| s.session_expired());
}

fn stored(h: &Harness) -> Vec<Item> {
    store::load(h.dir.path(), UID)
}

fn block_u3() -> Command {
    Command::Contacts(zalor_model::ContactsCommand::Block {
        user: UserId::new("u3"),
    })
}

fn leave_g1(h: &mut Harness) {
    use zalo_client::api::group_admin::LeaveGroup;
    h.http
        .route(&url::<LeaveGroup>(), |_| Ok(reply(ok(&json!({})))));
    h.send(Command::GroupAdmin(zalor_model::AdminCommand::Leave {
        conv: g1(),
        silent: false,
    }));
}

#[test]
fn blocking_a_person_stops_the_uploads_to_them() {
    let (mut h, _conn, release) = batch_under_way();
    h.send(block_u3());
    h.run_until("both stopped", |s, _| {
        s.outbox().is_empty()
            && s.messages(&u3())
                .is_some_and(|w| w.iter().all(|m| m.status != DeliveryStatus::Pending))
    });
    drop(release);
    assert_eq!(h.state.info(), None, "neither may still arrive");
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

/// Two files of one batch to `conv`, the first upload held. Whoever cancels the first is
/// then held up: what else it cancels has to be marked by then.
#[test]
fn what_stops_a_batch_stops_all_of_it_before_its_next_file_starts() {
    use crate::real::attach::slow_cancel;
    for (first, how) in [(71, "block"), (73, "leave"), (75, "delete")] {
        slow_cancel::IDS.lock().unwrap().push(LocalId(first));
        let mut h = offline(|_| {}, |_| {});
        let _conn = online(&mut h);
        let group = how == "leave";
        let (conv, url) = if group {
            (g1(), upload_url_group())
        } else {
            (u3(), upload_url())
        };
        let release = h.http.hold(&url);
        h.send(Command::Attach(AttachCommand::SendFiles {
            conv: conv.clone(),
            items: vec![file(first), file(first + 1)],
        }));
        h.requests_to(&url, 1);
        h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
        match how {
            "block" => h.send(block_u3()),
            "leave" => leave_g1(&mut h),
            _ => h.send(Command::List(zalor_model::ListCommand::Delete {
                conv,
                ticket: 1,
                last: None,
            })),
        }
        h.run_until("both stopped", |s, _| s.outbox().is_empty());
        drop(release);
        assert_eq!(h.http.requests_to(&url).len(), 1, "{how}");
    }
}

#[test]
fn an_upload_that_fails_after_its_cancel_is_cancelled() {
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    // It answers from inside the call, so that the call ends before the cancel is looked at.
    h.http.route(&upload_url(), move |_| {
        let _ = held.lock().unwrap().recv();
        Err(TransportError::Timeout)
    });
    h.send(Command::Attach(AttachCommand::SendFiles {
        conv: u3(),
        items: vec![file(81)],
    }));
    h.requests_to(&upload_url(), 1);
    h.send(Command::Attach(AttachCommand::Cancel {
        local_id: LocalId(81),
    }));
    // Commands run in turn: the cancel is done once this one is answered.
    h.send(Command::Outbox(OutboxCommand::Delete {
        local_id: LocalId(999),
    }));
    h.run_until("cancel taken", |_, seen| {
        refused_too_late(seen, LocalId(999))
    });
    release.send(()).unwrap();
    h.run_until("ended", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::SendFailed { .. }))
    });
    let reasons: Vec<&str> = h
        .seen
        .iter()
        .filter_map(|e| match e {
            ClientEvent::SendFailed { reason, .. } => Some(reason.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reasons, ["cancelled"]);
    h.run_until("gone", |s, _| s.outbox().is_empty());
}

#[test]
fn signing_out_stops_an_upload_itself() {
    crate::real::attach::slow_cancel::LATE_DROP
        .lock()
        .unwrap()
        .push(91);
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    let mut release = h.http.hold(&upload_url());
    h.send(Command::Attach(AttachCommand::SendFiles {
        conv: u3(),
        items: vec![file(91), file(92)],
    }));
    h.requests_to(&upload_url(), 1);
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { .. }))
    });
    h.rt.block_on(async {
        tokio::time::timeout(WAIT, release.closed())
            .await
            .expect("the upload is still awaited");
    });
    assert_eq!(h.http.requests_to(&upload_url()).len(), 1);
}

#[test]
fn leaving_a_group_stops_the_uploads_to_it() {
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    let release = h.http.hold(&upload_url_group());
    h.send(Command::Attach(AttachCommand::SendFiles {
        conv: g1(),
        items: vec![file(13), file(14)],
    }));
    h.requests_to(&upload_url_group(), 1);
    h.run_until("on its way", |s, _| states(s) == [OutboxState::Sending]);
    leave_g1(&mut h);
    h.run_until("both stopped", |s, _| s.outbox().is_empty());
    drop(release);
    assert_eq!(h.http.requests_to(&upload_url_group()).len(), 1);
}

#[test]
fn what_is_on_its_way_to_a_blocked_person_or_a_left_group_is_said() {
    for block in [true, false] {
        let mut h = offline(|_| {}, |_| {});
        let _conn = online(&mut h);
        let conv = if block { u3() } else { g1() };
        let path = if block {
            url::<SendText>()
        } else {
            url::<SendGroupText>()
        };
        let release = h.http.hold(&path);
        h.http
            .route(&path, |_| Ok(reply(ok(&json!({"msgId": "962"})))));
        let id = say(&mut h, &conv, "đang đi");
        h.requests_to(&path, 1);
        if block {
            h.send(block_u3());
        } else {
            leave_g1(&mut h);
        }
        h.run_until("told", |_, seen| refused_too_late(seen, id));
        assert!(h.state.info().is_some(), "the user sees it");
        release.send(()).unwrap();
        h.run_until("arrived", |s, _| s.outbox().is_empty());
    }
}

#[test]
fn a_cancel_while_the_request_is_out_is_kept_with_the_message() {
    let mut h = offline(|_| {}, |_| {});
    let mut conn = online(&mut h);
    let release = h.http.hold(&voice_url());
    h.http.route(&voice_url(), |_| {
        Err(TransportError::Connect("down".into()))
    });
    let id = LocalId(23);
    voice_under_way(&mut h, &mut conn, 23);
    h.send(Command::Attach(AttachCommand::Cancel { local_id: id }));
    wait_until("the cancel on disk", || {
        stored(&h).first().is_some_and(|i| i.cancelled == [23])
    });
    release.send(()).unwrap();
    h.run_until("cancelled", |s, _| s.outbox().is_empty());
    assert_eq!(h.http.requests_to(&voice_url()).len(), 1);
}

/// The queue as a run that ended after such a cancel left it: waiting, to go by itself.
#[test]
fn a_cancel_kept_from_the_last_run_still_holds() {
    let mut kept = item("u:u3", 24, "", Saved::Waiting);
    kept.cancelled = vec![24];
    let mut h = offline(
        |root| {
            let path = root.join("voice.m4a");
            std::fs::write(&path, b"abc").unwrap();
            kept.payload = Payload::Voice {
                file: QueuedFile {
                    local_id: 24,
                    name: "voice.m4a".into(),
                    size: 3,
                    path,
                    pasted: true,
                    modified: None,
                    width: 0,
                    height: 0,
                },
                duration_ms: 1000,
            };
            store::save_ok(root, UID, &[kept]);
        },
        |_| {},
    );
    let _conn = online(&mut h);
    h.run_until("cancelled", |s, seen| {
        s.outbox().is_empty()
            && seen.iter().any(
                |e| matches!(e, ClientEvent::SendFailed { reason, .. } if reason == "cancelled"),
            )
    });
    assert!(h.http.requests_to(&upload_url()).is_empty());
    assert!(h.http.requests_to(&voice_url()).is_empty());
}

#[test]
fn a_send_turned_away_by_an_expired_session_waits_for_the_next_login() {
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    let release = h.http.hold(&url::<SendText>());
    h.http
        .route(&url::<SendText>(), |_| Ok(reply(api_error(600))));
    say(&mut h, &u3(), "chờ đăng nhập");
    h.requests_to(&url::<SendText>(), 1);
    expire(&mut h);
    release.send(()).unwrap();
    wait_until("it waits", || {
        stored(&h)
            .first()
            .is_some_and(|i| i.state == Saved::Waiting)
    });
}

#[test]
fn a_file_not_asked_for_when_the_session_expired_waits_for_the_next_login() {
    let (mut h, _conn, _release) = batch_under_way();
    expire(&mut h);
    wait_until("it waits", || {
        stored(&h)
            .first()
            .is_some_and(|i| i.state == Saved::Waiting)
    });
}

#[test]
fn a_delete_asked_after_the_session_expired_is_said_and_can_be_asked_again() {
    let mut h = offline(|_| {}, |_| {});
    let id = say(&mut h, &u3(), "chờ");
    h.run_until("queued", |s, _| s.outbox_queued() == 1);
    expire(&mut h);
    h.send(Command::Outbox(OutboxCommand::Delete { local_id: id }));
    h.run_until("told", |s, _| s.last_error().is_some());
    assert_eq!(h.state.outbox().len(), 1);
    assert!(h.state.delete_queued(id).is_some(), "offered again");
}

/// A send still waited for when the same account has signed in again does not put its older
/// copy of the queue over the new one.
#[test]
fn a_send_from_before_the_next_login_does_not_write_over_its_queue() {
    let mut h = offline(|_| {}, |_| {});
    let _conn = online(&mut h);
    let mut release = h.http.hold(&url::<SendText>());
    let id = say(&mut h, &u3(), "đang đi");
    h.requests_to(&url::<SendText>(), 1);
    expire(&mut h);
    super::expiry::qr_login_replies(&h.http, UID);
    let command = h.state.log_in_again().expect("expired");
    h.send(command);
    h.run_until("signed in again", |s, _| {
        s.account().is_some() && !s.session_expired() && states(s) == [OutboxState::Unconfirmed]
    });
    h.send(Command::Outbox(OutboxCommand::Delete { local_id: id }));
    wait_until("deleted", || stored(&h).is_empty());
    // The old send is given up, and then settles.
    h.rt.block_on(async {
        tokio::time::timeout(WAIT, release.closed())
            .await
            .expect("the old send is still awaited");
    });
    // Its write follows; a slow one only lets a regression pass, never fails the test.
    std::thread::sleep(Duration::from_secs(2));
    assert!(stored(&h).is_empty(), "written back");
}

fn two_queued() -> [store::Item; 2] {
    [
        item("u:u3", 4, "xóa", Saved::Waiting),
        item("g:g1", 5, "giữ", Saved::Waiting),
    ]
}

fn on_disk(h: &Harness) -> Vec<(u64, Saved)> {
    let items = store::read(h.dir.path(), UID).unwrap();
    items.into_iter().map(|i| (i.ids[0], i.state)).collect()
}

fn marker(h: &Harness, kind: &str) -> std::path::PathBuf {
    store::path(h.dir.path(), UID).unwrap().with_extension(kind)
}

fn queued() -> Harness {
    let items = two_queued();
    let mut h = offline(move |root| store::save_ok(root, UID, &items), acks);
    h.run_until("the queue", |s, _| s.outbox().len() == 2);
    h
}

const DELETE: Command = Command::Outbox(OutboxCommand::Delete {
    local_id: LocalId(4),
});

#[test]
fn what_is_shown_as_taken_back_is_off_the_disk_already() {
    let mut h = queued();
    std::fs::write(marker(&h, "slow"), b"").unwrap();
    h.send(DELETE);
    h.run_until("being deleted", |s, _| {
        states(s).first() == Some(&OutboxState::Deleting)
    });
    h.run_until("gone", |s, _| s.outbox().len() == 1);
    assert_eq!(on_disk(&h), [(5, Saved::Waiting)]);
    assert!(!marker(&h, "dirty").exists());
    h.send(Command::Outbox(OutboxCommand::Hold));
    h.run_until("held", |s, _| states(s) == [OutboxState::Held]);
    assert_eq!(on_disk(&h), [(5, Saved::Held)]);
}

#[test]
fn a_delete_the_disk_will_not_take_is_said_and_nothing_goes_by_itself() {
    let mut h = queued();
    std::fs::write(marker(&h, "full"), b"").unwrap();
    h.send(DELETE);
    h.run_until("said", |_, seen| {
        seen.contains(&ClientEvent::OutboxNotSaved)
    });
    h.run_until("kept and held", |s, _| {
        states(s).first() == Some(&OutboxState::Held)
    });
    assert_eq!(h.state.outbox().len(), 2);
    assert!(marker(&h, "dirty").exists(), "the next start asks");
    assert!(sent(&h).is_empty());
}

/// Killed before the queue was written, or after it but before the mark was cleared: either
/// way the start asks. Without the mark it sends.
#[test]
fn a_start_after_a_take_back_that_did_not_end_asks_before_it_sends() {
    let both = two_queued();
    for stored in [&both[..], &both[1..]] {
        let stored = stored.to_vec();
        let count = stored.len();
        let mut h = offline(
            move |root| {
                store::save_ok(root, UID, &stored);
                store::mark_dirty(root, UID);
            },
            acks,
        );
        let _conn = online(&mut h);
        h.run_until("held", |s, _| states(s) == vec![OutboxState::Held; count]);
        assert!(sent(&h).is_empty());
    }
    let mut h = queued();
    let _conn = online(&mut h);
    h.run_until("sent", |s, _| s.outbox().is_empty());
}

#[test]
fn quitting_knows_of_a_take_back_being_written() {
    let mut h = queued();
    std::fs::write(marker(&h, "slow"), b"").unwrap();
    h.send(DELETE);
    wait_until("the write", crate::real::taking_back);
    h.run_until("gone", |s, _| s.outbox().len() == 1);
}

#[test]
fn a_chat_deleted_on_a_full_disk_is_said_and_the_next_start_asks() {
    let mut h = queued();
    std::fs::write(marker(&h, "full"), b"").unwrap();
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
    h.run_until("said", |_, seen| {
        seen.contains(&ClientEvent::OutboxNotSaved)
    });
    assert!(marker(&h, "dirty").exists());
    assert!(sent(&h).is_empty());
}

/// A recall that stops a reply, on a disk that will not take it: said, and written once it can.
#[test]
fn a_recall_the_disk_will_not_take_is_said_and_written_later() {
    let mut reply = item("u:u3", 1, "đúng vậy", Saved::Held);
    reply.payload = Payload::Rich {
        text: zalor_model::RichText::plain("đúng vậy".to_owned()),
        quote: Some(zalor_model::Quote {
            msg: MsgId::new("60"),
            owner: zalor_model::UserId::new("u3"),
            cli_msg_id: 2,
            msg_type: 1,
            ts: Timestamp(1_700_000_000_060),
            text: "hi".into(),
            preview: "hi".into(),
            partial: None,
        }),
        urgency: None,
    };
    let mut h = offline(|root| store::save_ok(root, UID, &[reply]), acks);
    h.run_until("the queue", |s, _| states(s) == [OutboxState::Held]);
    let conn = online(&mut h);
    let full = marker(&h, "full");
    std::fs::write(&full, b"").unwrap();
    let recall = json!({"msgs": [{"msgId": "990", "cliMsgId": "99", "uidFrom": "u3",
        "idTo": UID, "msgType": "chat.delete", "ts": "1700000000099",
        "content": [{"globalDelMsgId": "60", "uidTo": UID, "uidFrom": "u3", "actionType": 1,
            "type": 1}]}]});
    assert!(conn.push(501, 0, &recall));
    h.run_until("said", |_, seen| {
        seen.contains(&ClientEvent::OutboxNotSaved)
    });
    assert!(marker(&h, "dirty").exists());
    std::fs::remove_file(full).unwrap();
    wait_until("written", || {
        !marker(&h, "dirty").exists() && matches!(&on_disk(&h)[..], [(1, Saved::Failed(_))])
    });
}

#[test]
fn other_things_go_on_while_a_slow_disk_takes_a_delete() {
    let mut h = queued();
    std::fs::write(marker(&h, "slow"), b"").unwrap();
    h.send(DELETE);
    say(&mut h, &g1(), "thêm");
    // Queued and shown while the delete is still being written.
    h.run_until("both", |s, _| {
        s.outbox().len() == 3 && states(s)[0] == OutboxState::Deleting
    });
    h.run_until("gone", |s, _| s.outbox().len() == 2);
}

#[test]
fn a_cancel_the_disk_will_not_take_leaves_the_file_held() {
    let mut h = offline(|_| {}, |_| {});
    let files = vec![file(11), file(12)];
    h.send(Command::Attach(AttachCommand::SendFiles {
        conv: u3(),
        items: files,
    }));
    h.run_until("queued", |s, _| {
        s.outbox().first().is_some_and(|e| e.rows.len() == 2)
    });
    std::fs::write(marker(&h, "full"), b"").unwrap();
    h.send(Command::Attach(AttachCommand::Cancel {
        local_id: LocalId(11),
    }));
    h.run_until("kept", |s, seen| {
        seen.contains(&ClientEvent::OutboxNotSaved)
            && states(s) == [OutboxState::Held]
            && s.outbox()[0].rows.len() == 2
    });
}

#[test]
fn a_recording_not_uploaded_is_saved_from_the_queue_and_never_sent_to_be_read() {
    // Not online yet: the voice message waits, with no address on the server.
    let mut h = offline(|_| {}, |_| {});
    let id = LocalId(23);
    h.send(Command::Attach(AttachCommand::SendVoice {
        conv: u3(),
        item: file(23),
        duration_ms: 1000,
    }));
    h.run_until("queued", |s, _| !s.outbox().is_empty());
    // The queue has its copy.
    wait_until("copied", || {
        store::read(h.dir.path(), UID).is_ok_and(|items| {
            let file = items.first().and_then(|i| i.payload.files().first());
            file.is_some_and(|f| !f.path.as_os_str().is_empty())
        })
    });
    let local = zalor_model::local_voice_url(id);
    h.send(Command::SaveFile {
        url: local.clone(),
        name: "voice.mp3".into(),
    });
    h.run_until("saved", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::FileDownloaded { .. }))
    });
    let saved = h.seen.iter().find_map(|e| match e {
        ClientEvent::FileDownloaded { path, .. } => Some(std::fs::read(path).unwrap()),
        _ => None,
    });
    assert_eq!(saved.as_deref(), Some(&b"abc"[..]));
    h.send(Command::VoiceToText { url: local.clone() });
    h.run_until("answered", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::VoiceText { url, state }
                if *url == local && *state == zalor_model::VoiceText::Failed { retry: true })
        })
    });
}

#[test]
fn an_uploaded_recording_gets_its_address_before_it_is_sent() {
    let mut h = offline(|_| {}, acks);
    let mut conn = online(&mut h);
    let release = h.http.hold(&voice_url());
    h.http
        .route(&voice_url(), |_| Ok(reply(ok(&json!({"msgId": "962"})))));
    voice_under_way(&mut h, &mut conn, 24);
    h.run_until("told", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::Attach(zalor_model::AttachEvent::Uploaded { local_id, url, .. })
                if *local_id == LocalId(24) && url.starts_with("https://f.zdn.vn/"))
        })
    });
    release.send(()).unwrap();
    h.run_until("sent", |s, _| s.outbox().is_empty());
}
