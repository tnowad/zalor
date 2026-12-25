//! Review of fix/ttl-unknown: what can happen while a send waits for its chat's time.

use zalo_client::api::vanish::GetAutoDeleteConvers;
use zalor_model::outbox::OutboxState;
use zalor_model::{ClientEvent, LocalId, VanishEvent};

use super::outbox::{acks, offline, online, say, states};
use super::*;

const HOUR: i64 = 3_600_000;

fn pause() {
    std::thread::sleep(Duration::from_millis(500));
}

fn list(ttl: i64) -> zalo_client::http::HttpResponse {
    reply(encrypted(
        &json!({"convers": [{"destId": "u3", "isGroup": 0, "ttl": ttl}]}),
    ))
}

/// A backend whose list does not answer until the sender is used.
fn waiting() -> (Harness, tokio::sync::oneshot::Sender<()>) {
    let mut held = None;
    let h = offline(
        |_| (),
        |http| {
            acks(http);
            held = Some(http.hold(&url::<GetAutoDeleteConvers>()));
            http.route(&url::<GetAutoDeleteConvers>(), |_| Ok(list(0)));
        },
    );
    (h, held.unwrap())
}

/// Queued and, as far as anyone can tell, not sent: it waits for its chat's time.
fn waits(h: &mut Harness) {
    h.run_until("queued", |s, _| {
        s.outbox().first().map(|e| e.state.clone()) == Some(OutboxState::Waiting)
    });
    h.requests_to(&url::<GetAutoDeleteConvers>(), 1);
    pause();
    assert_eq!(
        states(&h.state),
        [OutboxState::Waiting],
        "nothing has left yet"
    );
}

fn texts(h: &Harness) -> usize {
    h.http
        .requests_to(&url::<zalo_client::api::unverified::SendText>())
        .len()
}

#[test]
fn a_chat_deleted_while_its_message_waits_gets_nothing() {
    let (mut h, release) = waiting();
    let _conn = online(&mut h);
    say(&mut h, &u3(), "chưa gửi");
    waits(&mut h);
    let command = h.state.delete_conversation(&u3()).unwrap();
    h.send(command);
    pause();
    let _ = release.send(());
    pause();
    assert_eq!(texts(&h), 0, "sent into a deleted chat");
}

#[test]
fn nothing_is_sent_after_a_sign_out() {
    let (mut h, release) = waiting();
    let _conn = online(&mut h);
    say(&mut h, &u3(), "chưa gửi");
    waits(&mut h);
    h.send(Command::Logout);
    pause();
    let _ = release.send(());
    pause();
    assert_eq!(texts(&h), 0, "sent after sign-out");
}

#[test]
fn a_file_cancelled_while_it_waits_is_not_uploaded() {
    let (mut h, release) = waiting();
    let _conn = online(&mut h);
    let original = h.dir.path().join("a.txt");
    std::fs::write(&original, b"noi dung tep").unwrap();
    let local_id = LocalId(1_800_000_000_500);
    h.send(Command::Attach(zalor_model::AttachCommand::SendFiles {
        conv: u3(),
        items: vec![zalor_model::OutgoingItem {
            local_id,
            source: zalor_model::MediaSource::Path(original),
            size: 12,
        }],
    }));
    waits(&mut h);
    h.send(Command::Attach(zalor_model::AttachCommand::Cancel {
        local_id,
    }));
    pause();
    let before = h.http.requests().len();
    let _ = release.send(());
    pause();
    let new: Vec<String> = h.http.requests()[before..]
        .iter()
        .map(|r| r.url.path().to_owned())
        .filter(|u| u.contains("upload") || u.contains("file"))
        .collect();
    assert!(new.is_empty(), "uploaded after Cancel: {new:?}");
}

#[test]
fn a_held_message_is_released_or_keeps_its_place_once_the_list_is_read() {
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut h = offline(
        |root| super::vanish_send::write_cache(root, HOUR),
        |http| {
            acks(http);
            let asked = asked.clone();
            http.route(&url::<GetAutoDeleteConvers>(), move |_| {
                if asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    Ok(reply(
                        json!({"error_code": 112, "error_message": "no", "data": null}).to_string(),
                    ))
                } else {
                    Ok(list(HOUR))
                }
            });
        },
    );
    let conn = online(&mut h);
    super::vanish_send::arrives(&mut h, &conn, 0);
    say(&mut h, &u3(), "một");
    h.run_until("the list after all", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::Vanish(VanishEvent::Loaded(_))))
    });
    say(&mut h, &u3(), "hai");
    h.requests_to(&url::<zalo_client::api::unverified::SendText>(), 1);
    let order: Vec<String> = super::outbox::sent(&h);
    assert_eq!(
        order.first().map(String::as_str),
        Some("một"),
        "queue: {:?}",
        states(&h.state)
    );
}

#[test]
fn what_the_user_chose_is_not_asked_again_for_the_next_message() {
    let mut h = offline(
        |root| {
            std::fs::write(root.join(SHORT_TTL_WAIT), b"").unwrap();
            super::vanish_send::write_cache(root, HOUR);
        },
        |http| {
            acks(http);
            http.route(&url::<GetAutoDeleteConvers>(), |_| {
                Ok(reply(
                    json!({"error_code": 112, "error_message": "no", "data": null}).to_string(),
                ))
            });
        },
    );
    let conn = online(&mut h);
    super::vanish_send::arrives(&mut h, &conn, 0);
    let id = say(&mut h, &u3(), "một");
    h.run_until("asked", |s, _| {
        matches!(
            s.outbox().first().map(|e| e.state.clone()),
            Some(OutboxState::AskTime(_))
        )
    });
    let command = h.state.send_with_time(id, 0).unwrap();
    h.send(command);
    h.run_until("the first goes", |s, _| s.outbox().is_empty());
    say(&mut h, &u3(), "hai");
    h.requests_to(&url::<zalo_client::api::unverified::SendText>(), 2);
    pause();
    assert_eq!(texts(&h), 2, "asked again: every message of this chat asks");
}

fn refusing(http: &ScriptedTransport) {
    http.route(&url::<GetAutoDeleteConvers>(), |_| {
        Ok(reply(
            json!({"error_code": 112, "error_message": "no", "data": null}).to_string(),
        ))
    });
}

/// A chat whose time cannot be told, with a message asking about it.
fn asked() -> (Harness, ServerConn, LocalId) {
    let mut h = offline(
        |root| {
            std::fs::write(root.join(SHORT_TTL_WAIT), b"").unwrap();
            super::vanish_send::write_cache(root, HOUR);
        },
        |http| {
            acks(http);
            refusing(http);
        },
    );
    let conn = online(&mut h);
    super::vanish_send::arrives(&mut h, &conn, 0);
    let id = say(&mut h, &u3(), "một");
    h.run_until("asked", |s, _| {
        matches!(states(s).first(), Some(OutboxState::AskTime(_)))
    });
    (h, conn, id)
}

#[test]
fn a_message_that_asks_is_stopped_with_the_backlog() {
    let (mut h, _conn, _) = asked();
    h.send(Command::Outbox(zalor_model::outbox::OutboxCommand::Hold));
    h.run_until("held", |s, _| states(s) == [OutboxState::Held]);
    assert_eq!(texts(&h), 0);
}

#[test]
fn a_chosen_time_outlives_a_restart() {
    let (mut h, _conn, id) = asked();
    let command = h.state.send_with_time(id, HOUR).unwrap();
    h.send(command);
    h.run_until("gone", |s, _| s.outbox().is_empty());
    let kept = crate::real::stores::outbox_store::read_choices(h.dir.path(), UID);
    assert_eq!(kept.get(&u3()).map(|c| c.0), Some(HOUR));
    let file = crate::real::stores::outbox_store::choices_path(h.dir.path(), UID).unwrap();
    let bytes = std::fs::read(file).unwrap();
    drop(h);
    let mut h = offline(
        |root| {
            std::fs::write(root.join(SHORT_TTL_WAIT), b"").unwrap();
            super::vanish_send::write_cache(root, HOUR);
            std::fs::create_dir_all(root.join("outbox")).unwrap();
            std::fs::write(root.join("outbox").join(format!("{UID}.times.json")), bytes).unwrap();
        },
        |http| {
            acks(http);
            refusing(http);
        },
    );
    let _conn = online(&mut h);
    say(&mut h, &u3(), "hai");
    let ttl = h.requests_to(&url::<zalo_client::api::unverified::SendText>(), 1);
    assert_eq!(params(&ttl[0])["ttl"].as_i64().unwrap_or(0), HOUR);
}

/// Sending without a limit is not kept beyond the run: after a restart zalor asks again.
#[test]
fn the_choice_of_no_limit_ends_with_the_run() {
    let (mut h, _conn, id) = asked();
    let command = h.state.send_with_time(id, 0).unwrap();
    h.send(command);
    h.run_until("gone", |s, _| s.outbox().is_empty());
    let file = crate::real::stores::outbox_store::choices_path(h.dir.path(), UID).unwrap();
    assert!(!file.exists());
    // And the next message of the same run goes without a question.
    say(&mut h, &u3(), "hai");
    h.requests_to(&url::<zalo_client::api::unverified::SendText>(), 2);
}
