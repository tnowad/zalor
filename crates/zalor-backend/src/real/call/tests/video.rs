//! Video, camera and screen of a 1-1 call.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::video::{CameraIo, CaptureGuard, FrameSink};

/// A video call with the test-pattern camera: 401 says video, the camera state goes out with
/// 12006, our pictures go up as H.264 and come back down through the echoing relay, decoded into
/// the feed next to the preview; the camera turns off and on; hanging up clears the pictures.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn video_call_carries_pictures_both_ways_and_toggles_the_camera() {
    let mut rig = Rig::new().await;
    rig.inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: UserId::new("42"),
            video: true,
        })
        .unwrap();
    let seen = rig.until(phase_is(CallPhase::Connected)).await;
    assert!(
        matches!(
            seen.first(),
            Some(ClientEvent::CallStarted { video: true, .. })
        ),
        "{seen:?}"
    );
    let sent = rig.signals.sent();
    assert_eq!(sent[0].1["typeRequest"], 3, "a video call");
    let ext = sent[1].1["extendData"].as_str().unwrap();
    assert!(
        ext.contains("\"callType\":1") && ext.contains("h264"),
        "{ext}"
    );

    // Our camera's preview, and the "peer" picture (our pattern after H.264 and the relay).
    let feed = rig.feed.clone();
    let both = wait_for(&mut rig, 15, |_| {
        feed.latest(VideoSource::Local).1.is_some() && feed.latest(VideoSource::Remote).1.is_some()
    })
    .await;
    assert!(both, "no pictures: {:?}", rig.feed);
    let remote = rig.feed.latest(VideoSource::Remote).1.unwrap();
    assert_eq!((remote.width, remote.height), (640, 360));
    let preview = rig.feed.latest(VideoSource::Local).1.unwrap();
    assert!(preview.width <= 480);
    // The camera state went to the peer (12006 isOnCam 1).
    assert!(
        rig.signals
            .sent()
            .iter()
            .any(|(id, p)| *id == 12006 && p["isOnCam"] == 1)
    );
    // Pictures keep coming.
    let (generation, _) = rig.feed.latest(VideoSource::Remote);
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 5, |_| feed.latest(VideoSource::Remote).0
            > generation + 5)
        .await
    );

    // Camera off: the preview goes, 12006 isOnCam 0; on again: it comes back.
    rig.inputs.send(CallInput::Camera(false)).unwrap();
    let feed = rig.feed.clone();
    assert!(wait_for(&mut rig, 5, |_| feed.latest(VideoSource::Local).1.is_none()).await);
    // The signal goes out through the signal task, so it can trail the preview.
    assert!(
        wait_for(&mut rig, 5, |r| r
            .signals
            .sent()
            .iter()
            .any(|(id, p)| *id == 12006 && p["isOnCam"] == 0))
        .await
    );
    rig.inputs.send(CallInput::Camera(true)).unwrap();
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 10, |_| feed
            .latest(VideoSource::Local)
            .1
            .is_some())
        .await
    );

    rig.inputs.send(CallInput::HangUp).unwrap();
    let seen = rig.until(is_ended).await;
    assert!(
        matches!(
            seen.last(),
            Some(ClientEvent::CallEnded {
                video: true,
                outcome: CallOutcome::Completed,
                ..
            })
        ),
        "{seen:?}"
    );
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 5, |_| {
            feed.latest(VideoSource::Local).1.is_none()
                && feed.latest(VideoSource::Remote).1.is_none()
        })
        .await
    );
}

pub(super) fn incoming_video(rig: &Rig, call_id: u32) {
    let srv = server(rig.relay);
    rig.signals
        .control(CallControl::Request(Box::new(IncomingCall {
            call_id,
            caller_id: "77".into(),
            caller_uid: PEER_UID,
            callee_uid: MY_UID,
            session: SESS.into(),
            params_sess_id: String::new(),
            server: srv.clone(),
            caller_name: "Lan".into(),
            avatar: String::new(),
            extend_data: ExtendData::native(CallKind::Video, &srv, vec![]),
            zrtc_config: json!({}),
        })));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn camera_preview_while_ringing_closes_on_decline() {
    let mut rig = Rig::new().await;
    incoming_video(&rig, 1_500_000_010);
    let seen = rig
        .until(|e| matches!(e, ClientEvent::CallIncoming { video: true, .. }))
        .await;
    assert!(!seen.is_empty());
    // Ringing: our camera's preview is up before anything connects; no audio yet.
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 10, |_| feed
            .latest(VideoSource::Local)
            .1
            .is_some())
        .await
    );
    assert!(rig.audio.0.lock().unwrap().is_none());
    // Declined: the camera closes.
    rig.inputs.send(CallInput::Decline).unwrap();
    rig.until(is_ended).await;
    let feed = rig.feed.clone();
    assert!(wait_for(&mut rig, 5, |_| feed.latest(VideoSource::Local).1.is_none()).await);

    // Calling out with video: the preview shows while it rings, before the answer.
    rig.inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: UserId::new("42"),
            video: true,
        })
        .unwrap();
    rig.until(|e| matches!(e, ClientEvent::CallStarted { video: true, .. }))
        .await;
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 10, |_| feed
            .latest(VideoSource::Local)
            .1
            .is_some())
        .await
    );
    rig.until(phase_is(CallPhase::Connected)).await;
    rig.inputs.send(CallInput::HangUp).unwrap();
    rig.until(is_ended).await;
}

/// A camera behind a question of the system's (the camera portal).
struct AskingCamera(Arc<AtomicUsize>);

impl CameraIo for AskingCamera {
    fn start(
        &mut self,
        frames: FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn CaptureGuard> {
        self.0.fetch_add(1, Ordering::SeqCst);
        PatternCamera {
            width: 640,
            height: 360,
            fps: 15,
            tint: 0,
        }
        .start(frames, errors)
    }

    fn asks_first(&self) -> bool {
        true
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_incoming_ring_does_not_open_a_camera_that_asks() {
    let opened = Arc::new(AtomicUsize::new(0));
    let mut rig = Rig::with_camera(AskingCamera(opened.clone())).await;
    incoming_video(&rig, 1_500_000_011);
    rig.until(|e| matches!(e, ClientEvent::CallIncoming { video: true, .. }))
        .await;
    // Inputs are taken in turn: once this one is, the ring was handled in full.
    rig.inputs.send(CallInput::Mute(false)).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(opened.load(Ordering::SeqCst), 0);
    rig.inputs.send(CallInput::Answer).unwrap();
    assert!(wait_for(&mut rig, 10, |_| opened.load(Ordering::SeqCst) == 1).await);
    rig.inputs.send(CallInput::HangUp).unwrap();
    rig.until(is_ended).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn screen_share_replaces_the_camera_and_tells_the_peer() {
    let mut rig = Rig::new().await;
    rig.inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: UserId::new("42"),
            video: true,
        })
        .unwrap();
    rig.until(phase_is(CallPhase::Connected)).await;
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 10, |_| feed
            .latest(VideoSource::Local)
            .1
            .is_some())
        .await
    );
    let source = zalor_model::ScreenSource::Monitor {
        id: 1,
        name: "Screen 1".into(),
    };
    rig.inputs
        .send(CallInput::ShareScreen(Some(source)))
        .unwrap();
    let seen = rig
        .until(|e| {
            matches!(
                e,
                ClientEvent::CallUpdate(zalor_model::CallUpdate::Sharing { on: true, .. })
            )
        })
        .await;
    assert!(!seen.is_empty());
    assert!(wait_for(&mut rig, 5, |r| r.signals.ids().contains(&12064)).await);
    let sent = rig.signals.sent();
    let share = sent
        .iter()
        .find(|(id, _)| *id == 12064)
        .expect("12064 sent");
    assert_eq!(share.1["status"], 1);
    assert_eq!(share.1["uidTo"], "42");
    // The preview is now the screen (the 320x180 pattern standing in for it).
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 10, |_| feed
            .latest(VideoSource::Local)
            .1
            .is_some_and(|p| p.width == 320))
        .await
    );
    rig.inputs.send(CallInput::ShareScreen(None)).unwrap();
    rig.until(|e| {
        matches!(
            e,
            ClientEvent::CallUpdate(zalor_model::CallUpdate::Sharing { on: false, .. })
        )
    })
    .await;
    assert!(
        wait_for(&mut rig, 5, |r| r
            .signals
            .sent()
            .iter()
            .any(|(id, p)| *id == 12064 && p["status"] == 0))
        .await
    );
    let stops: Vec<_> = rig
        .signals
        .sent()
        .into_iter()
        .filter(|(id, p)| *id == 12064 && p["status"] == 0)
        .collect();
    assert_eq!(stops.len(), 1);
    rig.inputs.send(CallInput::HangUp).unwrap();
    rig.until(is_ended).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_camera_check_does_not_outlive_into_a_voice_call() {
    let mut rig = Rig::new().await;
    let generation = |rig: &Rig| rig.feed.latest(VideoSource::Local).0;
    rig.inputs.send(CallInput::TestCamera(true)).unwrap();
    assert!(
        wait_for(&mut rig, 5, |r| r
            .feed
            .latest(VideoSource::Local)
            .1
            .is_some())
        .await
    );
    // A voice call rings while the window draws nothing, so the check is never ended by it.
    incoming(&rig, 77);
    rig.until(phase_is(CallPhase::Incoming)).await;
    assert!(
        wait_for(&mut rig, 5, |r| r
            .feed
            .latest(VideoSource::Local)
            .1
            .is_none())
        .await,
        "the camera still runs"
    );
    let after = generation(&rig);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(generation(&rig), after);
}
