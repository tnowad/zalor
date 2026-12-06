//! The call task end to end without Zalo: a fake signal server (answers `requestcall`, turns
//! 416 into `ring_ring` + `answer` controls), a fake relay on a localhost UDP socket (answers
//! `InitZRTP`, echoes audio and video back down and passes RTCP through) and [`FakeDevice`] sound
//! cards. Video calls use the test-pattern camera, so the "peer" picture is our own camera after
//! the real encoder, relay session, decoder and feed.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{self, UnboundedSender};
use zalo_call::signal::{
    AnswerStatus, CallControl, CallKind, ExtendData, IncomingCall, PeerEnd, RelayServer,
    RequestCallResponse, VoipControl,
};
use zalo_call::zrtp::{self, ControlHeader, Packet, command, msg_type};
use zalo_call_media::device::FakeDevice;
use zalo_call_media::{ApmConfig, PcmQueue};
use zalor_model::{CallOutcome, CallPhase, ClientEvent, ConvId, UserId, VideoFeed, VideoSource};

use super::{AudioGuard, AudioIo, CallDriver, CallInput, SignalTransport};
use crate::video::PatternCamera;

const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const MY_UID: u32 = 111_222_333;
const PEER_UID: u32 = 444_555_666;

fn conv_for(id: &str) -> ConvId {
    ConvId::new(format!("u:{id}"))
}

/// Answers `InitZRTP` with a token, sends audio (type 3) and video (13) back down (4, 14), and
/// RTCP (5, 15) back as it is.
async fn fake_relay() -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 2048];
        while let Ok((n, from)) = socket.recv_from(&mut buf).await {
            let reply = match zrtp::unwrap_packet(&buf[..n]) {
                Some(Packet::Control(cp))
                    if cp.header.cmd == command::INIT_CALL_CALLER
                        || cp.header.cmd == command::INIT_CALL_CALLEE =>
                {
                    let mut b = ControlHeader {
                        msg_type: msg_type::SERVER_REPLY,
                        ..ControlHeader::new(cp.header.cmd)
                    }
                    .build()
                    .to_vec();
                    let public = format!("{}|{}", from.ip(), from.port());
                    b.extend_from_slice(&0u32.to_le_bytes());
                    b.extend_from_slice(&0u32.to_le_bytes());
                    b.extend_from_slice(&0x5151u32.to_le_bytes());
                    b.extend_from_slice(&u16::try_from(public.len()).unwrap().to_le_bytes());
                    b.extend_from_slice(public.as_bytes());
                    b
                }
                Some(Packet::Media {
                    msg_type: up @ (msg_type::AUDIO_RTP | msg_type::VIDEO_RTP),
                    payload,
                    ..
                }) => {
                    let mut down = vec![if up == msg_type::AUDIO_RTP {
                        msg_type::AUDIO_RTP_DOWN
                    } else {
                        msg_type::VIDEO_DOWN
                    }];
                    down.extend_from_slice(payload);
                    down
                }
                Some(Packet::Media {
                    msg_type: msg_type::AUDIO_FEC | msg_type::VIDEO_FEC,
                    ..
                }) => buf[..n].to_vec(),
                _ => continue,
            };
            let _ = socket.send_to(&reply, from).await;
        }
    });
    addr
}

fn server(relay: SocketAddr) -> RelayServer {
    RelayServer {
        rtp_addr: relay.to_string(),
        rtcp_addr: relay.to_string(),
        ..RelayServer::default()
    }
}

/// The `voice_call` API: records every signal and plays the callee's side for 416.
struct FakeSignals {
    relay: SocketAddr,
    inputs: UnboundedSender<CallInput>,
    sent: Mutex<Vec<(u32, Value)>>,
}

impl FakeSignals {
    fn sent(&self) -> Vec<(u32, Value)> {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn ids(&self) -> Vec<u32> {
        self.sent().into_iter().map(|(id, _)| id).collect()
    }

    fn control(&self, control: CallControl) {
        let content = VoipControl {
            ts_ms: None,
            control,
        }
        .to_content();
        let _ = self.inputs.send(CallInput::Control {
            act: content["act"].as_str().unwrap().to_owned(),
            data: content["data"].clone(),
            ts: Some(super::wall_ms()),
        });
    }
}

impl SignalTransport for FakeSignals {
    async fn send(&self, api_id: u32, params: String) -> Result<Value, String> {
        let p: Value = serde_json::from_str(&params).map_err(|e| e.to_string())?;
        let call_id = p["callId"].as_u64().map(|v| u32::try_from(v).unwrap());
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((api_id, p));
        match api_id {
            11300 => Ok(RequestCallResponse {
                status: 0,
                msg: String::new(),
                servers: vec![server(self.relay)],
                sess_id: SESS.into(),
                from_uid: MY_UID,
                to_uid: PEER_UID,
                zrtc_config: json!({"minAudioDelayMs": 60}),
            }
            .to_value()),
            11301 => {
                self.control(CallControl::RingRing { call_id });
                self.control(CallControl::Answer {
                    call_id,
                    status: AnswerStatus::Accept,
                    rtp_ser_ip: Some(self.relay.to_string()),
                });
                Ok(json!({}))
            }
            _ => Ok(json!({})),
        }
    }
}

/// Hands the call's queues to the test, which plays the sound card with a [`FakeDevice`].
#[derive(Clone, Default)]
struct FakeAudio(Arc<Mutex<Option<(PcmQueue, PcmQueue)>>>);

impl AudioIo for FakeAudio {
    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        _errors: UnboundedSender<String>,
    ) -> Box<dyn AudioGuard> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((mic, speaker));
        Box::new(())
    }
}

struct Rig {
    signals: Arc<FakeSignals>,
    inputs: UnboundedSender<CallInput>,
    events: std::sync::mpsc::Receiver<ClientEvent>,
    audio: FakeAudio,
    device: Option<FakeDevice>,
    tick: usize,
    played: Vec<f32>,
    relay: SocketAddr,
    feed: VideoFeed,
}

impl Rig {
    async fn new() -> Self {
        let relay = fake_relay().await;
        let (sink, events) = zalor_ui::event_channel();
        let (inputs, rx) = mpsc::unbounded_channel();
        let signals = Arc::new(FakeSignals {
            relay,
            inputs: inputs.clone(),
            sent: Mutex::new(Vec::new()),
        });
        let audio = FakeAudio::default();
        let feed = VideoFeed::new();
        let camera = crate::video::PatternCamera {
            width: 640,
            height: 360,
            fps: 15,
            tint: 0,
        };
        // The fake relay echoes our own tone back: echo cancellation would rightly remove it.
        let driver = CallDriver::new("imei-1".into(), sink, conv_for, audio.clone())
            .with_video(feed.clone(), camera)
            .with_screen(|_| {
                Box::new(PatternCamera {
                    width: 320,
                    height: 180,
                    fps: 10,
                    tint: 60,
                })
            })
            .with_audio_processing(ApmConfig {
                aec: false,
                ns: false,
                agc: false,
                ..ApmConfig::default()
            });
        tokio::spawn(driver.run(signals.clone(), rx));
        Self {
            signals,
            inputs,
            events,
            audio,
            device: None,
            tick: 0,
            played: Vec::new(),
            relay,
            feed,
        }
    }

    /// 20 ms of a 48 kHz stereo 440 Hz tone into the mic, 20 ms out of the speaker.
    fn play_sound_card(&mut self) {
        if self.device.is_none()
            && let Some((mic, speaker)) = self
                .audio
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        {
            self.device = Some(FakeDevice::new(48_000, 2, mic, speaker));
        }
        let Some(d) = &mut self.device else { return };
        let stereo: Vec<f32> = (0..960)
            .flat_map(|i| {
                #[allow(clippy::cast_precision_loss)]
                let t = (self.tick * 960 + i) as f32 / 48_000.0;
                let v = 0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
                [v, v]
            })
            .collect();
        self.tick += 1;
        d.capture(&stereo);
        self.played.extend(d.play(960).into_iter().step_by(2));
    }

    /// Runs the sound card until an event matches `want`; returns the events seen.
    async fn until(&mut self, want: impl Fn(&ClientEvent) -> bool) -> Vec<ClientEvent> {
        let mut seen = Vec::new();
        for _ in 0..500 {
            while let Ok(e) = self.events.try_recv() {
                let done = want(&e);
                seen.push(e);
                if done {
                    return seen;
                }
            }
            self.play_sound_card();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "event not seen; got {seen:?}; signals {:?}",
            self.signals.ids()
        );
    }

    /// Plays for `ms` and returns the RMS of what the speaker played.
    async fn speaker_rms(&mut self, ms: u64) -> f32 {
        self.played.clear();
        for _ in 0..ms / 20 {
            self.play_sound_card();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let tail = &self.played[self.played.len() / 2..];
        #[allow(clippy::cast_precision_loss)]
        let mean = tail.iter().map(|x| x * x).sum::<f32>() / tail.len().max(1) as f32;
        mean.sqrt()
    }
}

fn phase_is(want: CallPhase) -> impl Fn(&ClientEvent) -> bool {
    move |e| matches!(e, ClientEvent::CallPhase { phase, .. } if *phase == want)
}

fn is_ended(e: &ClientEvent) -> bool {
    matches!(e, ClientEvent::CallEnded { .. })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outgoing_call_rings_connects_carries_audio_and_hangs_up() {
    let mut rig = Rig::new().await;
    let peer = UserId::new("42");
    rig.inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: peer.clone(),
            video: false,
        })
        .unwrap();
    let seen = rig.until(phase_is(CallPhase::Connected)).await;
    let Some(ClientEvent::CallStarted { call_id, conv, .. }) = seen.first() else {
        panic!("{seen:?}")
    };
    let call_id = *call_id;
    assert_eq!(conv, &conv_for("42"));
    assert!(seen.iter().any(phase_is(CallPhase::Ringing)));
    // 401, then 416 once the relay answered InitZRTP, then 408 on the answer.
    assert_eq!(rig.signals.ids()[..2], [11300, 11301]);
    let sent = rig.signals.sent();
    assert_eq!(sent[0].1["calleeId"], "42");
    assert_eq!(sent[0].1["imei"], "imei-1");
    assert_eq!(sent[1].1["rtpAddress"], rig.relay.to_string());

    // Our tone goes up, the relay echoes it down, the jitter buffer plays it.
    let rms = rig.speaker_rms(1200).await;
    assert!(rms > 0.05, "speaker rms {rms}");
    assert!(rig.signals.ids().contains(&11304), "answerack");

    // Muted: silence goes up (and 12006 tells the peer).
    rig.inputs.send(CallInput::Mute(true)).unwrap();
    let rms = rig.speaker_rms(1200).await;
    assert!(rms < 0.01, "muted rms {rms}");
    assert!(rig.signals.ids().contains(&12006));

    rig.inputs.send(CallInput::HangUp).unwrap();
    let seen = rig.until(is_ended).await;
    let Some(ClientEvent::CallEnded {
        call_id: Some(id),
        outgoing: true,
        outcome: CallOutcome::Completed,
        ..
    }) = seen.last()
    else {
        panic!("{seen:?}")
    };
    assert_eq!(*id, call_id);
    // 409 endcall, then 406 logendcall with status 50 and packet counts.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let sent = rig.signals.sent();
    let ids: Vec<u32> = sent.iter().map(|(i, _)| *i).collect();
    assert_eq!(ids[ids.len() - 2..], [11306, 11311]);
    let log = &sent.last().unwrap().1;
    assert_eq!(log["status"], 50);
    assert!(log["logdata"].as_str().unwrap().contains("TxTotalPkt"));
}

/// Plays the sound card until `done` holds, at most `secs` seconds.
async fn wait_for(rig: &mut Rig, secs: u64, done: impl Fn(&Rig) -> bool) -> bool {
    for _ in 0..secs * 50 {
        if done(rig) {
            return true;
        }
        rig.play_sound_card();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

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
    assert!(
        rig.signals
            .sent()
            .iter()
            .any(|(id, p)| *id == 12006 && p["isOnCam"] == 0)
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

fn incoming(rig: &Rig, call_id: u32) {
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
            extend_data: ExtendData::native(CallKind::Voice, &srv, vec![]),
            zrtc_config: json!({}),
        })));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incoming_call_answered_then_peer_hangs_up() {
    let mut rig = Rig::new().await;
    incoming(&rig, 1_500_000_001);
    let seen = rig
        .until(|e| matches!(e, ClientEvent::CallIncoming { .. }))
        .await;
    let Some(ClientEvent::CallIncoming {
        conv, peer_name, ..
    }) = seen.last()
    else {
        panic!()
    };
    assert_eq!((conv, peer_name.as_str()), (&conv_for("77"), "Lan"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(rig.signals.ids(), [11302], "407 ringring");

    rig.inputs.send(CallInput::Answer).unwrap();
    rig.until(phase_is(CallPhase::Connected)).await;
    let sent = rig.signals.sent();
    assert_eq!(sent[1].0, 11303);
    assert_eq!(sent[1].1["status"], 0);
    assert!(rig.speaker_rms(1200).await > 0.05);

    rig.signals.control(CallControl::Ended {
        call_id: Some(1_500_000_001),
        reason: PeerEnd::EndCall,
    });
    let seen = rig.until(is_ended).await;
    assert!(matches!(
        seen.last(),
        Some(ClientEvent::CallEnded {
            outgoing: false,
            outcome: CallOutcome::Completed,
            ..
        })
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let last = rig.signals.sent().pop().unwrap();
    assert_eq!((last.0, last.1["status"].clone()), (11311, json!(50)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incoming_call_declined_and_missed() {
    let mut rig = Rig::new().await;
    incoming(&rig, 1_500_000_002);
    rig.until(|e| matches!(e, ClientEvent::CallIncoming { .. }))
        .await;
    rig.inputs.send(CallInput::Decline).unwrap();
    let seen = rig.until(is_ended).await;
    assert!(matches!(
        seen.last(),
        Some(ClientEvent::CallEnded {
            outcome: CallOutcome::Declined,
            ..
        })
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let sent = rig.signals.sent();
    assert_eq!(
        sent.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
        [11302, 11303, 11311]
    );
    assert_eq!(sent[1].1["status"], 3);
    assert_eq!(sent[2].1["status"], 160);
    // No audio was opened for a declined call.
    assert!(rig.audio.0.lock().unwrap().is_none());

    // The caller gives up before we answer: a missed call, no signals.
    incoming(&rig, 1_500_000_003);
    rig.until(|e| matches!(e, ClientEvent::CallIncoming { .. }))
        .await;
    rig.signals.control(CallControl::Ended {
        call_id: Some(1_500_000_003),
        reason: PeerEnd::Cancel,
    });
    let seen = rig.until(is_ended).await;
    assert!(matches!(
        seen.last(),
        Some(ClientEvent::CallEnded {
            outcome: CallOutcome::Missed,
            ..
        })
    ));
}

fn incoming_video(rig: &Rig, call_id: u32) {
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
