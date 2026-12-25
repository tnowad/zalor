//! A block or a removal that happens while something is on its way through zalor stops it.

use zalo_client::api::contacts::ListBlocked;
use zalo_client::api::group_admin::{GetLinkGroupInfo, JoinGroupLink};
use zalo_client::api::message_actions::{ForwardGroups, ForwardUsers};

use zalor_model::outbox::{OutboxCommand, OutboxState};
use zalor_model::{
    AdminCommand, AdminEvent, AttachCommand, ContactsEvent, LocalId, MediaSource, OutgoingItem,
};

use super::outbox::{acks, item, offline, online, say, sent, states, wait_until};
use super::*;
use crate::real::stores::outbox_store::{self as store, Saved};

const BLOCKED: &str = "outbox.reason_blocked";

fn control(conn: &ServerConn, act_type: &str, act: &str, data: &Value) {
    assert!(conn.push(
        601,
        0,
        &json!({"lastActionId": "1", "controls": [{"actionId": "1", "controlId": "1",
            "content": {"act_type": act_type, "act": act, "data": data.to_string()}}]}),
    ));
}

/// Another device blocks u3, and the list says so.
fn block_u3_elsewhere(h: &Harness, conn: &ServerConn) {
    h.http.route(&url::<ListBlocked>(), |_| {
        let list = json!({"profiles": [{"userId": "u3"}], "version": 1, "hasMore": 0});
        Ok(reply(ok(&list)))
    });
    control(conn, "fr", "block", &json!({}));
}

fn heard_block(h: &mut Harness) {
    h.run_until("the list", |_, seen| {
        seen.iter().any(|e| {
            matches!(e, ClientEvent::Contacts(ContactsEvent::BlockedLoaded(list)) if !list.is_empty())
        })
    });
}

/// A message of the group to forward.
fn received(h: &mut Harness, conn: &ServerConn, id: &str) -> MsgId {
    assert!(conn.push(
        521,
        0,
        &json!({"lastActionId": "10", "groupMsgs": [{"msgId": id, "cliMsgId": id,
            "uidFrom": "u5", "idTo": "g1", "dName": "N", "msgType": "webchat",
            "content": "xin chào", "ts": "1800000000070"}]}),
    ));
    let msg = MsgId::new(id);
    h.run_until("the message", |s, _| {
        s.messages(&g1())
            .is_some_and(|w| w.by_server_id(&msg).is_some())
    });
    msg
}

fn failed_of(seen: &[ClientEvent]) -> Option<Vec<ConvId>> {
    seen.iter().find_map(|e| match e {
        ClientEvent::Forwarded { failed, .. } => {
            Some(failed.iter().map(|(c, _)| c.clone()).collect())
        }
        _ => None,
    })
}

#[test]
fn a_forward_under_way_does_not_go_on_to_a_group_the_account_was_removed_from() {
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    let msg = received(&mut h, &conn, "71");
    let users = h.http.hold(&url::<ForwardUsers>());
    h.http
        .route(&url::<ForwardUsers>(), |_| Ok(reply(ok(&json!({})))));
    h.send(Command::Forward {
        conv: g1(),
        msg,
        targets: vec![u3(), g1()],
        note: None,
        drop_caption: false,
    });
    h.requests_to(&url::<ForwardUsers>(), 1);
    let removed = json!({"groupId": "g1", "updateMembers": [{"id": UID}]});
    control(&conn, "group", "remove_member", &removed);
    h.run_until("removed", |_, seen| {
        seen.iter().any(|e| matches!(e, ClientEvent::GroupAdmin(_)))
    });
    users.send(()).unwrap();
    h.run_until("the answer", |_, seen| failed_of(seen).is_some());
    assert_eq!(failed_of(&h.seen), Some(vec![g1()]));
    assert!(h.http.requests_to(&url::<ForwardGroups>()).is_empty());
}

#[test]
fn a_forward_of_several_stops_at_a_block_made_on_another_device() {
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    let msgs = vec![received(&mut h, &conn, "71"), received(&mut h, &conn, "72")];
    let first = h.http.hold(&url::<ForwardUsers>());
    h.http
        .route(&url::<ForwardUsers>(), |_| Ok(reply(ok(&json!({})))));
    h.send(Command::ForwardMany {
        conv: g1(),
        msgs,
        targets: vec![u3()],
        note: None,
        drop_caption: false,
    });
    h.requests_to(&url::<ForwardUsers>(), 1);
    block_u3_elsewhere(&h, &conn);
    heard_block(&mut h);
    first.send(()).unwrap();
    h.run_until("the answer", |_, seen| failed_of(seen).is_some());
    assert_eq!(h.http.requests_to(&url::<ForwardUsers>()).len(), 1);
}

#[test]
fn a_block_made_on_another_device_stops_what_waits() {
    let items = [item("u:u3", 4, "chờ", Saved::Held)];
    let mut h = offline(|root| store::save_ok(root, UID, &items), acks);
    let conn = online(&mut h);
    block_u3_elsewhere(&h, &conn);
    h.run_until("stopped", |s, _| {
        states(s) == [OutboxState::Failed(BLOCKED.into())]
    });
    // Asked for again while still blocked: refused without a request.
    h.send(Command::Outbox(OutboxCommand::Retry {
        local_id: LocalId(4),
    }));
    say(&mut h, &g1(), "nhóm");
    h.run_until("only the group's goes", |s, _| {
        states(s) == [OutboxState::Failed(BLOCKED.into())]
            && s.messages(&g1())
                .is_some_and(|w| w.iter().any(|m| m.server_id.is_some()))
    });
    assert_eq!(sent(&h), ["nhóm"]);
}

#[test]
fn with_a_block_list_that_cannot_be_read_a_message_waits_and_asks() {
    let mut h = offline(|_| {}, acks);
    let conn = online(&mut h);
    control(&conn, "fr", "block", &json!({}));
    h.run_until("not read", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::Contacts(ContactsEvent::BlockedFailed)))
    });
    say(&mut h, &u3(), "hỏi");
    h.run_until("held", |s, _| states(s) == [OutboxState::Held]);
    assert!(sent(&h).is_empty());
    h.send(Command::Outbox(OutboxCommand::SendHeld));
    h.run_until("sent on the user's word", |s, _| s.outbox().is_empty());
    assert_eq!(sent(&h), ["hỏi"]);
}

#[test]
fn a_photo_still_being_shrunk_is_not_uploaded_after_a_block() {
    let (release, held) = tokio::sync::oneshot::channel();
    let gate = ("đang thu nhỏ.png", held);
    crate::real::outbox::CAPTION_GATE.lock().unwrap().push(gate);
    let mut h = offline(|_| {}, |_| {});
    let conn = online(&mut h);
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(4, 4)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    h.send(Command::Attach(AttachCommand::SendPhotos {
        conv: u3(),
        items: vec![OutgoingItem {
            local_id: LocalId(1_800_000_000_500),
            size: png.len() as u64,
            source: MediaSource::Bytes {
                data: png.into(),
                name: "đang thu nhỏ.png".to_owned(),
            },
        }],
        hd: false,
    }));
    // At the gate: the picture is shrunk, nothing of it is uploaded yet.
    wait_until("shrunk", || {
        crate::real::outbox::CAPTION_GATE
            .lock()
            .unwrap()
            .iter()
            .all(|(name, _)| *name != "đang thu nhỏ.png")
    });
    let before = h.http.requests().len();
    block_u3_elsewhere(&h, &conn);
    heard_block(&mut h);
    release.send(()).unwrap();
    // As with an upload under way: what the block stopped is cancelled.
    h.run_until("stopped", |s, _| s.outbox().is_empty());
    let after = h.http.requests().split_off(before);
    assert!(
        after.iter().all(|r| !r.url.path().contains("upload")),
        "{}",
        after.len()
    );
}

/// Out of g1 by an event, with a message of it waiting.
fn removed_from_g1() -> (Harness, ServerConn) {
    let items = [item("g:g1", 4, "trước đó", Saved::Held)];
    let mut h = offline(|root| store::save_ok(root, UID, &items), acks);
    let conn = online(&mut h);
    let removed = json!({"groupId": "g1", "updateMembers": [{"id": UID}]});
    control(&conn, "group", "remove_member", &removed);
    h.run_until("stopped", |s, _| {
        states(s) == [OutboxState::Failed("outbox.reason_left".into())]
    });
    (h, conn)
}

/// Writing to g1 again goes, and what was stopped before stays.
fn goes_again(h: &mut Harness) {
    say(h, &g1(), "trở lại");
    h.requests_to(&url::<SendGroupText>(), 1);
    h.run_until("sent", |s, _| s.outbox().len() == 1);
    assert_eq!(sent(h), ["trở lại"]);
    assert!(matches!(states(&h.state)[0], OutboxState::Failed(_)));
}

#[test]
fn joining_again_by_link_opens_the_group_without_the_join_event() {
    let (mut h, _conn) = removed_from_g1();
    h.http.route(&url::<GetLinkGroupInfo>(), |_| {
        Ok(reply(ok(&json!({"groupId": "g1", "name": "Nhóm"}))))
    });
    h.http
        .route(&url::<JoinGroupLink>(), |_| Ok(reply(ok(&json!({})))));
    let link = "https://zalo.me/g/abcxyz123".to_owned();
    h.send(Command::GroupAdmin(AdminCommand::PreviewLink {
        link: link.clone(),
    }));
    h.run_until("previewed", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::GroupAdmin(AdminEvent::LinkPreviewed(_))))
    });
    h.send(Command::GroupAdmin(AdminCommand::JoinLink { link }));
    h.run_until("joined", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::GroupAdmin(AdminEvent::Joined { .. })))
    });
    goes_again(&mut h);
}

#[test]
fn joining_by_a_link_not_looked_at_reads_the_group_list_again() {
    let (mut h, _conn) = removed_from_g1();
    h.http.route(&url::<GetGroupList>(), |_| {
        Ok(reply(ok(
            &json!({"version": "2", "gridVerMap": {"g1": "3"}}),
        )))
    });
    h.http
        .route(&url::<JoinGroupLink>(), |_| Ok(reply(ok(&json!({})))));
    let link = "https://zalo.me/g/abcxyz123".to_owned();
    h.send(Command::GroupAdmin(AdminCommand::JoinLink { link }));
    h.run_until("joined", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::GroupAdmin(AdminEvent::Joined { .. })))
    });
    goes_again(&mut h);
}
