//! Outputs that go away, a camera that does not open, and what the others are told while our
//! video is paused.

use std::sync::atomic::Ordering;

use zalor_model::{CallProblem, CallUpdate};

use super::super::output_watch::{Output, OutputKind};
use super::*;

async fn connected(rig: &mut Rig, video: bool) {
    rig.inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: UserId::new("42"),
            video,
        })
        .unwrap();
    rig.until(phase_is(CallPhase::Connected)).await;
}

fn output_lost(e: &ClientEvent) -> bool {
    matches!(e, ClientEvent::CallUpdate(CallUpdate::OutputLost { .. }))
}

#[tokio::test]
async fn a_headset_that_goes_without_a_stream_error_silences_the_call() {
    let mut rig = Rig::new().await;
    let at = |id: &str, kind| {
        Some(Output {
            id: id.into(),
            kind,
        })
    };
    *rig.audio.1.lock().unwrap() = at("jack:headphones", OutputKind::Private);
    connected(&mut rig, false).await;
    assert!(rig.speaker_rms(1200).await > 0.05);
    // The sound server moves the stream to the loudspeaker; the stream says nothing.
    *rig.audio.1.lock().unwrap() = at("jack:speaker", OutputKind::Speaker);
    rig.until(output_lost).await;
    let rms = rig.speaker_rms(800).await;
    assert!(rms < 0.01, "on the loudspeaker: {rms}");
    rig.inputs.send(CallInput::ResumeSound).unwrap();
    assert!(rig.speaker_rms(1200).await > 0.05);
}

#[tokio::test]
async fn a_tablet_whose_headset_goes_is_silent_until_told() {
    let mut rig = Rig::new().await;
    connected(&mut rig, false).await;
    assert!(rig.speaker_rms(1200).await > 0.05);
    let errors = rig.audio.2.lock().unwrap().clone().unwrap();
    errors
        .send(crate::platform_media::OUTPUT_LOST.to_owned())
        .unwrap();
    rig.until(output_lost).await;
    let rms = rig.speaker_rms(800).await;
    assert!(rms < 0.01, "{rms}");
}

#[tokio::test]
async fn a_camera_check_that_cannot_open_the_camera_says_so() {
    let mut rig = Rig::new().await;
    rig.camera_broken.store(true, Ordering::SeqCst);
    rig.inputs.send(CallInput::TestCamera(true)).unwrap();
    rig.until(|e| {
        matches!(
            e,
            ClientEvent::CallUpdate(CallUpdate::Problem {
                problem: CallProblem::NoCamera | CallProblem::DeviceFailed,
                ..
            })
        )
    })
    .await;
}

#[tokio::test]
async fn the_peer_is_told_while_the_network_pauses_our_video() {
    let mut rig = Rig::new().await;
    connected(&mut rig, true).await;
    rig.speaker_rms(600).await;
    let confs = |rig: &Rig| {
        rig.signals
            .sent()
            .into_iter()
            .filter(|(id, _)| *id == 12006)
            .map(|(_, p)| p.to_string())
            .collect::<Vec<_>>()
    };
    let before = confs(&rig).len();
    rig.inputs.send(CallInput::HoldVideo(true)).unwrap();
    rig.speaker_rms(600).await;
    let paused = confs(&rig);
    assert!(paused.len() > before, "{paused:?}");
    rig.inputs.send(CallInput::HoldVideo(false)).unwrap();
    rig.speaker_rms(600).await;
    let back = confs(&rig);
    assert!(back.len() > paused.len(), "{back:?}");
    assert_ne!(back.last(), paused.last(), "off, then on again");
}
