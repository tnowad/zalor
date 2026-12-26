//! Quitting while a call rings or runs: the other side is told before the client's thread ends.

use super::outbox::{offline, online};
use super::*;

const VOICE: &str = "/api/voicecall/";

fn signals(h: &Harness) -> Vec<String> {
    h.http
        .requests()
        .iter()
        .filter_map(|r| r.url.path().strip_prefix(VOICE).map(str::to_owned))
        .collect()
}

#[test]
fn quitting_during_a_call_cancels_it_first() {
    let mut h = offline(
        |_| {},
        |http| {
            // Slow, so that the cancel is still waiting its turn when the quit is asked.
            http.route(
                &format!("{}/api/voicecall/", host(DomainType::VoiceCall)),
                |_| {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    Ok(reply(ok(&json!({"status": 0}))))
                },
            );
        },
    );
    let _conn = online(&mut h);
    h.send(Command::StartCall {
        conv: ConvId::new("u:42"),
        peer: UserId::new("42"),
        video: false,
    });
    h.run_until("the call", |_, seen| {
        seen.iter()
            .any(|e| matches!(e, ClientEvent::CallStarted { .. }))
    });
    h.send(Command::Shutdown);
    assert!(h.client.take().unwrap().join(WAIT));
    let sent = signals(&h);
    assert!(sent.iter().any(|p| p == "cancel"), "{sent:?}");
}
