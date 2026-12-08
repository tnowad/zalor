//! End-to-end tests of the fake backend through the model, on the desktop's tokio thread.
//! These live in the app (not `zalor-fake`) because they need [`crate::backend::ClientThread`]
//! and, for video, [`crate::fake_video::FakeVideo`].

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zalor_model::{Command, ConvId, Timestamp};

use crate::backend::ClientThread;
use crate::fake_video::fake_call_video_factory;
use zalor_fake::{FakeBackend, FakeScript};

fn now() -> Timestamp {
    Timestamp(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
    )
}

/// Drives the fake backend through the model, the way the UI does, with short delays.
#[test]
fn scripted_flow_reaches_a_conversation_and_acks_sends() {
    use zalor_model::{DeliveryStatus, Session, State};

    let ms = Duration::from_millis;
    let script = FakeScript {
        expire_first_qr: true,
        qr_lifetime: ms(20),
        scan_after: ms(5),
        confirm_after: ms(5),
        history_delay: ms(5),
        ack_after: ms(5),
        reply_after: ms(5),
        ping_every: Duration::from_hours(1),
        ..FakeScript::default()
    };
    let (sink, events) = zalor_ui::event_channel();
    let (client, commands) = ClientThread::spawn(FakeBackend::new(script), sink).unwrap();
    let mut state = State::new();
    let send = |c: Command| assert!(zalor_ui::CommandSink::send(&commands, c));
    // Applies events (and dispatches follow-ups) until `done` holds.
    let run_until = |state: &mut State, done: &dyn Fn(&State) -> bool| {
        while !done(state) {
            let event = events
                .recv_timeout(Duration::from_secs(5))
                .expect("fake backend stalled");
            for c in state.apply(event) {
                send(c);
            }
        }
    };

    send(state.start_qr_login());
    run_until(
        &mut state,
        &|s| matches!(s.session(), Session::QrLogin(q) if q.phase == zalor_model::QrPhase::Expired),
    );
    send(state.start_qr_login());
    run_until(&mut state, &|s| s.conversations().len() == 5);

    let lan = ConvId::new("lan");
    for c in state.open_conversation(&lan) {
        send(c);
    }
    run_until(&mut state, &|s| {
        s.messages(&lan).is_some_and(|w| w.len() == 30)
    });

    send(state.send_text(&lan, "xin chào", now()).unwrap());
    run_until(&mut state, &|s| {
        s.messages(&lan)
            .is_some_and(|w| w.last().is_some_and(|m| !m.outgoing))
            && s.messages(&lan).is_some_and(|w| w.len() == 32)
    });
    let window = state.messages(&lan).unwrap();
    let mine = window.iter().rev().nth(1).unwrap();
    assert_eq!(mine.status, DeliveryStatus::Sent, "acked, echo deduped");

    send(state.send_text(&lan, "please fail", now()).unwrap());
    run_until(&mut state, &|s| {
        s.messages(&lan).is_some_and(|w| {
            w.last()
                .is_some_and(|m| matches!(m.status, DeliveryStatus::Failed { .. }))
        })
    });

    send(Command::Shutdown);
    assert!(client.join(Duration::from_secs(5)));
}

/// The simulated call path: dial, ring, connect, hang up; an incoming call is answered and
/// a second one is missed.
#[test]
fn simulated_calls() {
    use zalor_model::{CallPhase, State};

    let ms = Duration::from_millis;
    let script = FakeScript {
        scan_after: ms(5),
        confirm_after: ms(5),
        history_delay: ms(5),
        call_ring_after: ms(20),
        call_answer_after: ms(20),
        call_missed_after: ms(200),
        incoming_call_after: Some(ms(1_000)),
        ping_every: Duration::from_hours(1),
        ..FakeScript::default()
    };
    let (sink, events) = zalor_ui::event_channel();
    let (client, commands) = ClientThread::spawn(FakeBackend::new(script), sink).unwrap();
    let mut state = State::new();
    let send = |c: Command| assert!(zalor_ui::CommandSink::send(&commands, c));
    let run_until = |state: &mut State, done: &dyn Fn(&State) -> bool| {
        while !done(state) {
            let event = events
                .recv_timeout(Duration::from_secs(5))
                .expect("fake backend stalled");
            for c in state.apply(event) {
                send(c);
            }
        }
    };
    send(state.start_qr_login());
    run_until(&mut state, &|s| s.conversations().len() == 5);

    let lan = ConvId::new("lan");
    send(state.start_call(&lan).unwrap());
    run_until(&mut state, &|s| {
        s.call().is_some_and(|c| c.phase == CallPhase::Connected)
    });
    send(state.hang_up().unwrap());
    run_until(&mut state, &|s| s.call().is_none());
    let line = state.messages(&lan).unwrap().last().unwrap();
    assert!(
        line.body
            .preview_text()
            .starts_with("[Call] out voice 0 completed")
    );

    // Lan calls; answer.
    run_until(&mut state, &|s| {
        s.call().is_some_and(|c| c.phase == CallPhase::Incoming)
    });
    send(state.answer_call().unwrap());
    run_until(&mut state, &|s| {
        s.call().is_some_and(|c| c.phase == CallPhase::Connected)
    });
    send(state.set_call_muted(true).unwrap());
    send(state.hang_up().unwrap());
    run_until(&mut state, &|s| s.call().is_none());
    assert_eq!(
        state
            .messages(&lan)
            .unwrap()
            .last()
            .unwrap()
            .body
            .preview_text(),
        "[Call] in voice 0 completed"
    );

    send(Command::Shutdown);
    assert!(client.join(Duration::from_secs(5)));
}

/// A simulated video call: both pictures appear in the feed (the peer's through the real
/// H.264 path), the camera button removes and restores ours, hanging up clears both.
#[test]
fn simulated_video_call_shows_pictures() {
    use zalor_model::{CallPhase, State, VideoFeed, VideoSource};

    let ms = Duration::from_millis;
    let script = FakeScript {
        scan_after: ms(10),
        confirm_after: ms(10),
        history_delay: ms(1),
        call_ring_after: ms(50),
        call_answer_after: ms(50),
        ping_every: Duration::from_hours(1),
        ..FakeScript::default()
    };
    let feed = VideoFeed::new();
    let (sink, events) = zalor_ui::event_channel();
    let (client, commands) = ClientThread::spawn(
        FakeBackend::new(script)
            .with_video(feed.clone())
            .with_call_video(fake_call_video_factory()),
        sink,
    )
    .unwrap();
    let mut state = State::new();
    let send = |c: Command| assert!(zalor_ui::CommandSink::send(&commands, c));
    let run_until = |state: &mut State, done: &dyn Fn(&State) -> bool| {
        while !done(state) {
            let event = events
                .recv_timeout(Duration::from_secs(5))
                .expect("fake backend stalled");
            for c in state.apply(event) {
                send(c);
            }
        }
    };
    let wait_feed = |done: &dyn Fn() -> bool| {
        for _ in 0..500 {
            if done() {
                return true;
            }
            std::thread::sleep(ms(20));
        }
        false
    };
    send(state.start_qr_login());
    run_until(&mut state, &|s| s.conversations().len() == 5);
    let lan = ConvId::new("lan");
    send(state.start_video_call(&lan).unwrap());
    run_until(&mut state, &|s| {
        s.call().is_some_and(|c| c.phase == CallPhase::Connected)
    });
    assert!(wait_feed(&|| {
        feed.latest(VideoSource::Remote).1.is_some() && feed.latest(VideoSource::Local).1.is_some()
    }));
    let remote = feed.latest(VideoSource::Remote).1.unwrap();
    assert_eq!((remote.width, remote.height), (640, 360));

    send(state.set_call_camera(false).unwrap());
    assert!(wait_feed(&|| feed.latest(VideoSource::Local).1.is_none()));
    send(state.set_call_camera(true).unwrap());
    assert!(wait_feed(&|| feed.latest(VideoSource::Local).1.is_some()));

    send(state.hang_up().unwrap());
    run_until(&mut state, &|s| s.call().is_none());
    assert!(wait_feed(&|| {
        feed.latest(VideoSource::Remote).1.is_none() && feed.latest(VideoSource::Local).1.is_none()
    }));
    let line = state.messages(&lan).unwrap().last().unwrap();
    assert!(
        line.body.preview_text().starts_with("[Call] out video"),
        "{}",
        line.body.preview_text()
    );
    send(Command::Shutdown);
    assert!(client.join(Duration::from_secs(5)));
}
