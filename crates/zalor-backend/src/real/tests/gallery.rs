//! The gallery's requests: what only the local history has, and a selection over two chats.

use zalo_client::api::SendGroupText;
use zalo_client::api::message_actions::ForwardGroups;
use zalo_client::api::unverified::SendText;
use zalor_model::gallery::{Checked, GalleryCommand, GalleryEvent};
use zalor_model::{IncomingMessage, MessageBody, Reactions};

use super::*;
use crate::cache::history::History;

fn incoming_text(h: &mut Harness, conn: &ServerConn, id: &str) {
    conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [
            {"msgId": id, "cliMsgId": "1700000000001", "uidFrom": "u5", "idTo": "g1",
             "dName": "Năm", "msgType": "webchat", "content": "xin chào",
             "ts": "1800000000070"},
        ]}),
    );
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&MsgId::new(id)).is_some())
    });
}

/// A message this run never got from the server, only kept on disk by an earlier one.
fn only_in_history(h: &Harness, id: &str) {
    let history = History::open(h.dir.path(), UID).unwrap();
    history
        .apply(&[zalor_model::HistoryOp::Put {
            conv: g1(),
            message: Box::new(IncomingMessage {
                server_id: MsgId::new(id),
                local_id: None,
                sender: UserId::new("u5"),
                ts: Timestamp(1_000),
                body: MessageBody::Text("cũ".into()),
                reactions: Reactions::default(),
            }),
            ttl: 0,
            plain: false,
        }])
        .unwrap();
}

fn checked(events: &[ClientEvent]) -> Option<&Checked> {
    events.iter().find_map(|e| match e {
        ClientEvent::Gallery(GalleryEvent::Checked(c)) => Some(&**c),
        _ => None,
    })
}

#[test]
fn what_only_the_history_has_is_said_to_be_out_of_reach_before_it_is_tried() {
    let (mut h, conn) = restored();
    incoming_text(&mut h, &conn, "71");
    only_in_history(&h, "9");
    let picks = vec![(g1(), vec![MsgId::new("71"), MsgId::new("9")])];
    h.send(Command::Gallery(GalleryCommand::Check {
        picks: picks.clone(),
    }));
    h.run_until("the answer", |_, seen| checked(seen).is_some());
    let answer = checked(&h.seen).unwrap();
    let old = (g1(), MsgId::new("9"));
    assert_eq!(answer.asked.len(), 2);
    assert_eq!(answer.no_delete.iter().collect::<Vec<_>>(), [&old]);
    assert_eq!(answer.no_forward.iter().collect::<Vec<_>>(), [&old]);
    // And it is so: trying fails.
    h.send(Command::Gallery(GalleryCommand::DeleteForMe {
        picks: vec![(g1(), vec![MsgId::new("9")])],
    }));
    h.run_until("the failure", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::DeleteFailed { msg, .. } if msg.as_str() == "9"))
    });
}

#[test]
fn the_note_follows_even_when_the_last_chat_sends_nothing() {
    let (mut h, conn) = restored();
    incoming_text(&mut h, &conn, "71");
    h.http
        .push_ok(&url::<ForwardGroups>(), 200, &encrypted(&json!({})));
    h.http.push_ok(
        &url::<SendGroupText>(),
        200,
        &encrypted(&json!({"msgId": "900"})),
    );
    h.send(Command::Gallery(GalleryCommand::Forward {
        picks: vec![
            (g1(), vec![MsgId::new("71")]),
            (u3(), vec![MsgId::new("12345")]),
        ],
        targets: vec![g1()],
        note: Some("xem nhé".into()),
    }));
    let note = h.requests_to(&url::<SendGroupText>(), 1);
    assert_eq!(params(&note[0])["message"], "xem nhé");
    assert!(h.http.requests_to(&url::<SendText>()).is_empty());
}
