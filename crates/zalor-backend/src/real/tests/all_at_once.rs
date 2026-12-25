//! Encrypted sends, plain queued sends, receiving, changes of the disappearing time and a
//! sign-out, all on the way at once. Every lock it reaches is checked against the order
//! (`crate::lock_order`), and if it does not end in time it says what each thread holds.

use std::sync::mpsc::{RecvTimeoutError, channel};

use rand_core::OsRng;

use zalo_client::api::e2ee::SendE2eeText;
use zalo_client::api::vanish::UpdateAutoDeleteConvers;
use zalo_e2ee::Address;
use zalor_model::VanishCommand;

use super::e2ee::{PEER, devices, ready, reg};
use super::outbox::acks;
use super::*;

const ROUNDS: u32 = 8;

/// Ends the test run if it is not told in time that the rounds are done: a deadlock would
/// otherwise hang it without a word.
fn watchdog() -> std::sync::mpsc::Sender<()> {
    let (done, wait) = channel::<()>();
    std::thread::spawn(move || {
        // Ten minutes: far more than a loaded machine needs.
        if wait.recv_timeout(Duration::from_secs(600)) == Err(RecvTimeoutError::Timeout) {
            use std::io::Write as _;
            let held = crate::lock_order::report();
            let _ = writeln!(std::io::stderr(), "all_at_once hangs; locks:\n{held}");
            std::process::abort();
        }
    });
    done
}

fn pump(h: &mut Harness, ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        let Ok(event) = h.events.recv_timeout(left) else {
            return;
        };
        h.seen.push(event.clone());
        for command in h.state.apply(event) {
            h.send(command);
        }
    }
}

/// One run, signed out after `out_after` turns of everything else. Returns the encrypted and
/// the plain sends that reached the server.
fn round(out_after: u32) -> (usize, usize) {
    let (mut phone, mut mine) = devices();
    let bundle = phone.local.as_ref().unwrap().bundle().unwrap();
    mine.build_session(&mut OsRng, &Address::new(PEER, 0), &bundle, 1)
        .unwrap();
    let to_pc = Address::new(UID, 2);
    let bundle = mine.local.as_ref().unwrap().bundle().unwrap();
    phone.build_session(&mut OsRng, &to_pc, &bundle, 1).unwrap();
    let (h, conn) = ready(&mine, &phone);
    let mut h = h;
    acks(&h.http);
    let next = Arc::new(std::sync::atomic::AtomicU64::new(5000));
    for path in [url::<SendE2eeText>(), url::<SendGroupText>()] {
        let next = next.clone();
        h.http.route(&path, move |_| {
            let id = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(reply(ok(&json!({"msgId": id.to_string()}))))
        });
    }
    h.http.route(&url::<UpdateAutoDeleteConvers>(), |_| {
        Ok(reply(encrypted(&json!({}))))
    });

    for turn in 0..=out_after {
        for (chat, text) in [(u3(), "riêng"), (g1(), "nhóm")] {
            if let Some(command) = h.state.send_text(
                &chat,
                &format!("{text} {turn}"),
                Timestamp(1_800_000_000_000),
            ) {
                h.send(command);
            }
            let ttl_ms = i64::from(turn % 2) * 3_600_000;
            h.send(Command::Vanish(VanishCommand::Set { conv: chat, ttl_ms }));
        }
        let id = (8000 + turn).to_string();
        let msg = phone.encrypt(&to_pc, "đến".as_bytes()).unwrap();
        assert!(conn.push(
            551,
            0,
            &json!({"msgs": [{"msgId": id, "cliMsgId": id, "uidFrom": PEER, "idTo": UID,
                "msgType": "webchat", "content": msg.envelope, "ts": "1800000000100", "cmd": 551,
                "e2ee": format!(r#"{{"version":0,"compat_version":0,"iid":{}}}"#, reg(&mine)),
                "paramsExt": {"platformType": 0}}]}),
        ));
        let id = (9000 + turn).to_string();
        assert!(conn.push(
            501,
            0,
            &json!({"msgs": [{"msgId": id, "cliMsgId": id, "uidFrom": PEER, "idTo": UID,
                "msgType": "webchat", "content": "đến", "ts": "1800000000200"}]}),
        ));
        // Not waited for: the next turn, or the sign-out, finds this one's work on the way.
        pump(&mut h, u64::from(turn % 3));
    }
    h.send(Command::Logout);
    h.run_until("signed out", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::LoggedOut { reason: Some(_) }))
    });
    (
        h.http.requests_to(&url::<SendE2eeText>()).len(),
        h.http.requests_to(&url::<SendGroupText>()).len(),
    )
}

#[test]
fn sends_receiving_timer_changes_and_sign_out_at_once() {
    let done = watchdog();
    let (mut encrypted_sends, mut plain_sends) = (0, 0);
    for n in 0..ROUNDS {
        let (e, p) = round(n * 2);
        encrypted_sends += e;
        plain_sends += p;
    }
    // Or the rounds raced nothing.
    assert!(
        encrypted_sends > 0 && plain_sends > 0,
        "{encrypted_sends} {plain_sends}"
    );
    drop(done);
}
