//! Calls, media and profiles.

use super::*;
use crate::*;

// ---- calls ---------------------------------------------------------------------------------

#[test]
fn video_call_camera_state() {
    let mut s = signed_in();
    assert_eq!(
        s.start_video_call(&conv("a")),
        Some(Command::StartCall {
            conv: conv("a"),
            peer: UserId::new("alice"),
            video: true
        })
    );
    let call = s.call().unwrap();
    assert!(call.video && call.camera_on && call.peer_camera_on);
    s.apply(ClientEvent::CallStarted {
        call_id: 3,
        conv: conv("a"),
        peer: UserId::new("alice"),
        video: true,
    });
    assert_eq!(
        s.set_call_camera(false),
        Some(Command::SetCallCamera { on: false })
    );
    assert!(!s.call().unwrap().camera_on);
    s.apply(ClientEvent::CallPeerCamera {
        call_id: 3,
        on: false,
    });
    assert!(!s.call().unwrap().peer_camera_on);
    // Another call's camera is not ours.
    s.apply(ClientEvent::CallPeerCamera {
        call_id: 4,
        on: true,
    });
    assert!(!s.call().unwrap().peer_camera_on);
    assert_eq!(s.hang_up(), Some(Command::HangUpCall));
    assert_eq!(s.set_call_camera(true), None, "ending");

    // A voice call has no camera to switch.
    let mut s = signed_in();
    s.start_call(&conv("a"));
    assert!(!s.call().unwrap().camera_on);
    assert_eq!(s.set_call_camera(true), None);

    // An incoming video call can be answered without the camera.
    let mut s = signed_in();
    s.apply(ClientEvent::CallIncoming {
        call_id: 9,
        conv: conv("a"),
        peer: UserId::new("alice"),
        peer_name: String::new(),
        video: true,
    });
    assert!(s.call().unwrap().camera_on);
    assert_eq!(
        s.set_call_camera(false),
        Some(Command::SetCallCamera { on: false })
    );
    assert_eq!(s.answer_call(), Some(Command::AnswerCall));
    let call = s.call().unwrap();
    assert!(call.video && !call.camera_on);
}

#[test]
fn outgoing_call_connects_and_leaves_a_line() {
    let mut s = signed_in();
    assert_eq!(
        s.start_call(&conv("a")),
        Some(Command::StartCall {
            conv: conv("a"),
            peer: UserId::new("alice"),
            video: false
        })
    );
    // One call at a time.
    assert_eq!(s.start_call(&conv("b")), None);
    let call = s.call().unwrap();
    assert_eq!(
        (call.phase, call.call_id, call.outgoing),
        (CallPhase::Dialing, None, true)
    );
    assert_eq!(call.peer_name, "alice");

    s.apply(ClientEvent::CallStarted {
        call_id: 7,
        conv: conv("a"),
        peer: UserId::new("alice"),
        video: false,
    });
    assert_eq!(s.call().unwrap().call_id, Some(7));
    // Another call's events are ignored.
    s.apply(ClientEvent::CallPhase {
        call_id: 8,
        phase: CallPhase::Ringing,
        at: Timestamp(1_000),
    });
    assert_eq!(s.call().unwrap().phase, CallPhase::Dialing);
    s.apply(ClientEvent::CallPhase {
        call_id: 7,
        phase: CallPhase::Ringing,
        at: Timestamp(1_000),
    });
    assert_eq!(s.call().unwrap().phase, CallPhase::Ringing);
    s.apply(ClientEvent::CallPhase {
        call_id: 7,
        phase: CallPhase::Connected,
        at: Timestamp(2_000),
    });
    let call = s.call().unwrap();
    assert_eq!(call.phase, CallPhase::Connected);
    assert_eq!(call.elapsed_secs(Timestamp(67_500)), 65);

    assert_eq!(
        s.set_call_muted(true),
        Some(Command::SetCallMuted { muted: true })
    );
    assert!(s.call().unwrap().muted);
    s.apply(ClientEvent::CallPeerMuted {
        call_id: 7,
        muted: true,
    });
    assert!(s.call().unwrap().peer_muted);

    assert_eq!(s.hang_up(), Some(Command::HangUpCall));
    assert_eq!(s.call().unwrap().phase, CallPhase::Ending);
    // Ending sticks until the client confirms.
    s.apply(ClientEvent::CallPhase {
        call_id: 7,
        phase: CallPhase::Connected,
        at: Timestamp(3_000),
    });
    assert_eq!(s.call().unwrap().phase, CallPhase::Ending);
    assert_eq!(s.hang_up(), None);

    s.apply(ClientEvent::CallEnded {
        call_id: Some(7),
        conv: conv("a"),
        peer: UserId::new("alice"),
        outgoing: true,
        video: false,
        outcome: CallOutcome::Completed,
        duration_s: 65,
        ts: Timestamp(70_000),
    });
    assert!(s.call().is_none());
    assert_eq!(texts(&s, "a"), ["[Call] out voice 65 completed"]);
    let c = s.conversation(&conv("a")).unwrap();
    assert_eq!(
        c.last_message.as_ref().unwrap().text,
        "[Call] out voice 65 completed"
    );
    assert_eq!(c.unread, 0);
    assert_eq!(order(&s), ["a", "b"]);
    let line = s.messages(&conv("a")).unwrap().last().unwrap();
    assert!(line.outgoing && line.server_id.is_none());
}

#[test]
fn incoming_call_answer_decline_and_missed() {
    let mut s = signed_in();
    let ring = |s: &mut State, id: u32| {
        s.apply(ClientEvent::CallIncoming {
            call_id: id,
            conv: conv("b"),
            peer: UserId::new("bob"),
            peer_name: "Bob (call)".into(),
            video: false,
        });
    };
    ring(&mut s, 1);
    let call = s.call().unwrap().clone();
    assert_eq!((call.phase, call.outgoing), (CallPhase::Incoming, false));
    // The conversation's name wins over the name in the call.
    assert_eq!(call.peer_name, "bob");
    // A second incoming call while one rings is ignored.
    ring(&mut s, 2);
    assert_eq!(s.call().unwrap().call_id, Some(1));
    assert_eq!(
        s.set_call_muted(false),
        Some(Command::SetCallMuted { muted: false })
    );
    assert_eq!(s.answer_call(), Some(Command::AnswerCall));
    assert_eq!(s.call().unwrap().phase, CallPhase::Connecting);
    assert_eq!(s.answer_call(), None);
    assert_eq!(s.decline_call(), None);

    // The end of another call does not end this one, but still leaves its line.
    s.apply(ClientEvent::CallEnded {
        call_id: Some(99),
        conv: conv("a"),
        peer: UserId::new("alice"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Missed,
        duration_s: 0,
        ts: Timestamp(500),
    });
    assert!(s.call().is_some());
    assert_eq!(texts(&s, "a"), ["[Call] in voice 0 missed"]);
    // Missed calls count as unread.
    assert_eq!(s.conversation(&conv("a")).unwrap().unread, 1);

    s.apply(ClientEvent::CallEnded {
        call_id: Some(1),
        conv: conv("b"),
        peer: UserId::new("bob"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Completed,
        duration_s: 3_725,
        ts: Timestamp(5_000),
    });
    assert!(s.call().is_none());
    assert_eq!(texts(&s, "b"), ["[Call] in voice 3725 completed"]);

    // Ring again and decline.
    ring(&mut s, 3);
    assert_eq!(s.decline_call(), Some(Command::DeclineCall));
    assert_eq!(s.call().unwrap().phase, CallPhase::Ending);
    s.apply(ClientEvent::CallEnded {
        call_id: Some(3),
        conv: conv("b"),
        peer: UserId::new("bob"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Declined,
        duration_s: 0,
        ts: Timestamp(6_000),
    });
    assert_eq!(texts(&s, "b").last().unwrap(), "[Call] in voice 0 declined");

    // Hanging up a ringing incoming call declines it.
    ring(&mut s, 4);
    assert_eq!(s.hang_up(), Some(Command::DeclineCall));
}

#[test]
fn calls_need_a_signed_in_chat() {
    let mut s = State::new();
    assert_eq!(s.start_call(&conv("a")), None);
    s.apply(ClientEvent::CallIncoming {
        call_id: 1,
        conv: conv("a"),
        peer: UserId::new("alice"),
        peer_name: String::new(),
        video: false,
    });
    assert!(s.call().is_none());

    let mut s = signed_in();
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv("g"),
        ConversationKind::Group { member_count: 3 },
        "Nhóm",
    )]));
    // A group's call button calls the whole group (a group call, `crate::call`).
    assert!(matches!(
        s.start_call(&conv("g")),
        Some(Command::Call(crate::call::CallCommand::StartGroupCall {
            video: false,
            ..
        }))
    ));
    assert!(s.call().is_some_and(|c| c.group.is_some()));
    assert!(s.hang_up().is_some());
    s.apply(ClientEvent::CallEnded {
        call_id: None,
        conv: conv("g"),
        peer: UserId::new(""),
        outgoing: true,
        video: false,
        outcome: CallOutcome::Failed("x".into()),
        duration_s: 0,
        ts: Timestamp(1),
    });
    assert!(s.call().is_none());
    assert_eq!(s.start_call(&conv("zz")), None);

    // A refused dial (no call id) clears the optimistic call.
    assert!(s.start_call(&conv("a")).is_some());
    s.apply(ClientEvent::CallEnded {
        call_id: None,
        conv: conv("a"),
        peer: UserId::new("alice"),
        outgoing: true,
        video: false,
        outcome: CallOutcome::Failed("offline".into()),
        duration_s: 0,
        ts: Timestamp(300),
    });
    assert!(s.call().is_none());
    assert_eq!(texts(&s, "a"), ["[Call] out voice 0 failed:offline"]);

    // A call from someone without a chat creates one; logging out drops the call.
    s.apply(ClientEvent::CallIncoming {
        call_id: 5,
        conv: conv("u:new"),
        peer: UserId::new("new"),
        peer_name: "Người lạ".into(),
        video: false,
    });
    assert_eq!(s.call().unwrap().peer_name, "Người lạ");
    s.apply(ClientEvent::CallEnded {
        call_id: Some(5),
        conv: conv("u:new"),
        peer: UserId::new("new"),
        outgoing: false,
        video: false,
        outcome: CallOutcome::Missed,
        duration_s: 0,
        ts: Timestamp(400),
    });
    assert!(s.conversation(&conv("u:new")).is_some());
    s.apply(ClientEvent::CallIncoming {
        call_id: 6,
        conv: conv("a"),
        peer: UserId::new("alice"),
        peer_name: String::new(),
        video: false,
    });
    s.apply(ClientEvent::LoggedOut { reason: None });
    assert!(s.call().is_none());
}

#[test]
fn call_durations() {
    assert_eq!(format_duration(0), "0:00");
    assert_eq!(format_duration(59), "0:59");
    assert_eq!(format_duration(600), "10:00");
    assert_eq!(format_duration(3_600), "1:00:00");
}

#[test]
fn media_is_fetched_once_and_taken_by_the_ui() {
    let mut s = State::new();
    assert_eq!(s.request_media("https://a/x.jpg"), None, "signed out");
    let mut s = signed_in();
    let url = "https://a/x.jpg";
    assert_eq!(
        s.request_media(url),
        Some(Command::FetchMedia { url: url.into() })
    );
    assert_eq!(s.request_media(url), None, "already pending");
    assert_eq!(s.media(url), Some(&Media::Pending));
    assert_eq!(s.take_media(url), None);
    s.apply(ClientEvent::MediaLoaded {
        url: url.into(),
        bytes: vec![1, 2, 3],
    });
    assert_eq!(s.take_media(url).as_deref(), Some(&[1, 2, 3][..]));
    assert_eq!(s.media(url), None);
    // Asked again after the bytes were taken (the UI evicted the picture).
    assert!(s.request_media(url).is_some());
    s.apply(ClientEvent::MediaFailed {
        url: url.into(),
        reason: "404".into(),
    });
    assert_eq!(s.media(url), Some(&Media::Failed));
    assert_eq!(s.request_media(url), None, "failed URLs are not retried");
    // Unasked-for bytes are dropped.
    s.apply(ClientEvent::MediaLoaded {
        url: "https://other".into(),
        bytes: vec![0],
    });
    assert_eq!(s.media("https://other"), None);
}

#[test]
fn profiles_and_direct_conversations() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![
        Profile {
            user_id: UserId::new("alice"),
            display_name: "Alice".into(),
            avatar_url: None,
        },
        Profile {
            user_id: me(),
            display_name: "Tôi".into(),
            avatar_url: None,
        },
    ]));
    let names: Vec<&str> = s.profiles().map(|p| p.display_name.as_str()).collect();
    assert_eq!(names, ["Alice"]);
    assert_eq!(
        s.direct_conversation(&UserId::new("alice")),
        Some(&conv("a"))
    );
    assert_eq!(s.direct_conversation(&UserId::new("carol")), None);
}

/// Sent name cards and bank accounts show as cards (the log's card widgets), not as
/// `[Contact]` placeholder text.
#[test]
fn sent_cards_are_card_bodies() {
    let mut s = signed_in();
    s.apply(ClientEvent::ProfilesLoaded(vec![Profile {
        user_id: UserId::new("bob"),
        display_name: "Bob".into(),
        avatar_url: Some("https://a.test/bob.jpg".into()),
    }]));
    let cmd = s.send_contact_card(&conv("a"), &UserId::new("bob"), Timestamp(300));
    assert!(matches!(
        cmd,
        Some(Command::Attach(AttachCommand::SendContactCard { .. }))
    ));
    let card = BankCard {
        bin: "970436".into(),
        bank_name: "Vietcombank".into(),
        account_number: "0123".into(),
        holder: "NGUYEN AN".into(),
    };
    assert!(
        s.send_bank_card(&conv("a"), card.clone(), Timestamp(301))
            .is_some()
    );
    let bodies: Vec<MessageBody> = s
        .messages(&conv("a"))
        .unwrap()
        .iter()
        .map(|m| m.body.clone())
        .collect();
    assert_eq!(
        bodies,
        [
            MessageBody::Contact(ContactCard {
                user_id: Some(UserId::new("bob")),
                name: "Bob".into(),
                avatar_url: Some("https://a.test/bob.jpg".into()),
                detail: String::new(),
            }),
            MessageBody::BankAccount(card),
        ]
    );
    assert_eq!(
        texts(&s, "a"),
        ["[Contact] Bob", "[Bank account] Vietcombank"]
    );
}
