//! The call task end to end without Zalo: a fake signal server (answers `requestcall`, turns
//! 416 into `ring_ring` + `answer` controls), a fake relay on a localhost UDP socket (answers
//! `InitZRTP`, echoes audio and video back down and passes RTCP through) and [`FakeDevice`] sound
//! cards. Video calls use the test-pattern camera, so the "peer" picture is our own camera after
//! the real encoder, relay session, decoder and feed.

mod bad_link;
mod devices;
mod group;
mod soak;
mod video;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{self, UnboundedSender};
use zalo_call::group::{GroupCallSetting, GroupInfo};
use zalo_call::group_call::Invitee;
use zalo_call::signal::{
    AnswerStatus, CallControl, CallKind, ExtendData, IncomingCall, PeerEnd, RelayServer,
    RequestCallResponse, VoipControl,
};
use zalo_call::zrtp::{self, ControlHeader, Packet, command, msg_type};
use zalo_call_media::device::FakeDevice;
use zalo_call_media::{ApmConfig, PcmQueue};
use zalor_model::{
    CallOutcome, CallPhase, CallProblem, CallUpdate, ClientEvent, ConvId, UserId, VideoFeed,
    VideoSource,
};

use super::{
    AUDIO_OPEN_FAILED, AudioGuard, AudioIo, CallDriver, CallInput, GroupInput, SignalTransport,
    audio_problem, missing_devices,
};
use crate::video::PatternCamera;

const SESS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCD";
const MY_UID: u32 = 111_222_333;
const PEER_UID: u32 = 444_555_666;
const SRTP_KEY: &str = "0123456789abcdef0123456789abcd";
/// The `shareScreenId` the fake server hands out.
const SHARE_ID: u32 = 777_000;

fn conv_for(id: &str) -> ConvId {
    ConvId::new(format!("u:{id}"))
}

/// The next datagram; `None` when the socket is of no more use. Windows reports here the "port
/// unreachable" that an earlier send drew from a socket closed since: that ends nothing, and a
/// fake that stopped at it would leave the call silent for good.
async fn next_datagram(socket: &UdpSocket, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
    loop {
        match socket.recv_from(buf).await {
            Ok(got) => return Some(got),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
                ) => {}
            Err(_) => return None,
        }
    }
}

/// Answers `InitZRTP` with a token, sends audio (type 3) and video (13) back down (4, 14), and
/// RTCP (5, 15) back as it is.
async fn fake_relay() -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 2048];
        while let Some((n, from)) = next_datagram(&socket, &mut buf).await {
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

/// What the fake SFU saw.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
    /// An `InitZRTP`; `share`: the screen share peer's (extra `[0, 0xff, 1, 0]`).
    Init {
        from: SocketAddr,
        uid: u32,
        share: bool,
    },
    Ping {
        from: SocketAddr,
        uid: u32,
    },
    Video {
        from: SocketAddr,
        ssrc: u32,
    },
    EndCall {
        from: SocketAddr,
        uid: u32,
    },
}

/// A group call's SFU on a localhost socket: takes every `InitZRTP` (or, with `refuse_share`,
/// refuses the share peer's), and records what arrives.
#[derive(Clone)]
struct FakeSfu {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
    refuse_share: Arc<AtomicBool>,
    /// Packets the SFU sends by itself: where to, and what.
    send: UnboundedSender<(SocketAddr, Vec<u8>)>,
}

impl FakeSfu {
    async fn start() -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (send, mut outgoing) = mpsc::unbounded_channel::<(SocketAddr, Vec<u8>)>();
        let sfu = Self {
            send,
            addr: socket.local_addr().unwrap(),
            seen: Arc::default(),
            refuse_share: Arc::default(),
        };
        let (seen, refuse) = (sfu.seen.clone(), sfu.refuse_share.clone());
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            loop {
                let (n, from) = tokio::select! {
                    Some((to, data)) = outgoing.recv() => {
                        let _ = socket.send_to(&data, to).await;
                        continue;
                    }
                    got = next_datagram(&socket, &mut buf) => match got {
                        Some(got) => got,
                        None => break,
                    },
                };
                let note = |s: Seen| seen.lock().unwrap_or_else(PoisonError::into_inner).push(s);
                match zrtp::unwrap_packet(&buf[..n]) {
                    Some(Packet::Control(cp))
                        if cp.header.cmd == command::INIT_CALL_CALLER
                            || cp.header.cmd == command::INIT_CALL_CALLEE =>
                    {
                        let share = buf[..n].ends_with(&[0, 0xff, 1, 0]);
                        note(Seen::Init {
                            from,
                            uid: cp.header.uid,
                            share,
                        });
                        let mut b = ControlHeader {
                            msg_type: msg_type::SERVER_REPLY,
                            ..ControlHeader::new(cp.header.cmd)
                        }
                        .build()
                        .to_vec();
                        if share && refuse.load(Ordering::Relaxed) {
                            b.extend_from_slice(&7u32.to_le_bytes());
                        } else {
                            b.extend_from_slice(&0u32.to_le_bytes());
                            b.extend_from_slice(&0u32.to_le_bytes());
                            b.extend_from_slice(&(0x5000 + u32::from(from.port())).to_le_bytes());
                        }
                        let _ = socket.send_to(&b, from).await;
                    }
                    Some(Packet::Control(cp)) if cp.header.cmd == command::INIT_ZAVI_PING => {
                        note(Seen::Ping {
                            from,
                            uid: cp.header.uid,
                        });
                    }
                    Some(Packet::Control(cp)) if cp.header.cmd == command::END_CALL => {
                        note(Seen::EndCall {
                            from,
                            uid: cp.header.uid,
                        });
                    }
                    Some(Packet::Media {
                        msg_type: msg_type::VIDEO_RTP,
                        payload,
                        ..
                    }) if payload.len() >= 12 => {
                        let ssrc =
                            u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]);
                        note(Seen::Video { from, ssrc });
                    }
                    _ => {}
                }
            }
        });
        sfu
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The source address of the first (camera / audio) `InitZRTP`.
    fn main_peer(&self) -> Option<SocketAddr> {
        self.seen().into_iter().find_map(|s| match s {
            Seen::Init {
                from, share: false, ..
            } => Some(from),
            _ => None,
        })
    }

    /// The source address of the screen share peer's `InitZRTP`.
    fn share_peer(&self) -> Option<SocketAddr> {
        self.seen().into_iter().find_map(|s| match s {
            Seen::Init {
                from, share: true, ..
            } => Some(from),
            _ => None,
        })
    }

    /// Video packets seen from `from` with `ssrc`.
    fn video(&self, from: SocketAddr, ssrc: u32) -> usize {
        self.seen()
            .iter()
            .filter(|s| **s == Seen::Video { from, ssrc })
            .count()
    }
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
    /// The SFU of group calls.
    sfu: SocketAddr,
    /// What 12044 answers.
    share_answer: Mutex<Value>,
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
            12433 => {
                let setting = GroupCallSetting {
                    servers: vec![server(self.sfu)],
                    session: SESS.into(),
                    zrtc_config: json!({"srtpKey": SRTP_KEY, "maxShrScreenBr": 800}),
                };
                Ok(json!({"data": json!({
                    "hostCall": MY_UID,
                    "callSetting": setting.to_value().to_string(),
                    "toId": [PEER_UID], "noise": ["100"], "interval": 9
                }).to_string()}))
            }
            12044 => Ok(self
                .share_answer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()),
            _ => Ok(json!({})),
        }
    }
}

/// Hands the call's queues to the test, which plays the sound card with a [`FakeDevice`].
#[derive(Clone, Default)]
struct FakeAudio(
    Arc<Mutex<Option<(PcmQueue, PcmQueue)>>>,
    /// Where the system says the sound goes.
    Arc<Mutex<Option<super::output_watch::Output>>>,
    /// Where the streams' errors go.
    Arc<Mutex<Option<UnboundedSender<String>>>>,
);

impl AudioIo for FakeAudio {
    fn output_probe(&self) -> Option<super::output_watch::OutputProbe> {
        let route = self.1.clone();
        let asked = route
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some();
        // Tests that say nothing about the output watch none.
        asked.then(|| {
            Box::new(move || route.lock().unwrap_or_else(PoisonError::into_inner).clone())
                as super::output_watch::OutputProbe
        })
    }

    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        errors: UnboundedSender<String>,
        _ask: bool,
    ) -> Box<dyn AudioGuard> {
        *self.2.lock().unwrap_or_else(PoisonError::into_inner) = Some(errors);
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
    sfu: FakeSfu,
    feed: VideoFeed,
    camera_broken: Arc<AtomicBool>,
}

/// The test pattern, or a camera that does not open.
struct TestCameraIo<C> {
    broken: Arc<AtomicBool>,
    pattern: C,
}

impl<C: crate::video::CameraIo> crate::video::CameraIo for TestCameraIo<C> {
    fn asks_first(&self) -> bool {
        self.pattern.asks_first()
    }

    fn start(
        &mut self,
        frames: crate::video::FrameSink,
        errors: UnboundedSender<String>,
    ) -> Box<dyn crate::video::CaptureGuard> {
        if self.broken.load(Ordering::SeqCst) {
            let _ = errors.send(format!("{}: busy", crate::video::CAMERA_OPEN_FAILED));
            return Box::new(());
        }
        self.pattern.start(frames, errors)
    }
}

impl Rig {
    async fn new() -> Self {
        Self::over(fake_relay().await).await
    }

    /// The same, with `relay` as the address of the 1-1 relay.
    async fn over(relay: SocketAddr) -> Self {
        Self::build(relay, Self::pattern()).await
    }

    async fn with_camera(camera: impl crate::video::CameraIo) -> Self {
        Self::build(fake_relay().await, camera).await
    }

    fn pattern() -> crate::video::PatternCamera {
        crate::video::PatternCamera {
            width: 640,
            height: 360,
            fps: 15,
            tint: 0,
        }
    }

    async fn build(relay: SocketAddr, camera: impl crate::video::CameraIo) -> Self {
        let sfu = FakeSfu::start().await;
        let (sink, events) = zalor_ui::event_channel();
        let (inputs, rx) = mpsc::unbounded_channel();
        let signals = Arc::new(FakeSignals {
            relay,
            sfu: sfu.addr,
            share_answer: Mutex::new(
                json!({"data": json!({"shareScreenId": SHARE_ID}).to_string()}),
            ),
            inputs: inputs.clone(),
            sent: Mutex::new(Vec::new()),
        });
        let audio = FakeAudio::default();
        let feed = VideoFeed::new();
        let camera_broken = Arc::new(AtomicBool::new(false));
        let camera = TestCameraIo {
            broken: camera_broken.clone(),
            pattern: camera,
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
            sfu,
            feed,
            camera_broken,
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

    // The talk key sends our voice while the window keeps saying that it is held...
    for _ in 0..60 {
        rig.inputs.send(CallInput::Talk(true)).unwrap();
        rig.play_sound_card();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let tail = &rig.played[rig.played.len() - 9_600..];
    assert!(tail.iter().any(|x| x.abs() > 0.05), "talking is heard");
    // ...and stops by itself when the window goes quiet without ever letting go.
    rig.speaker_rms(1500).await;
    let rms = rig.speaker_rms(600).await;
    assert!(rms < 0.01, "after the lease, rms {rms}");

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

/// Plays the sound card for `secs` seconds: to show that something does not happen.
async fn play_for(rig: &mut Rig, secs: u64) {
    for _ in 0..secs * 50 {
        rig.play_sound_card();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Plays the sound card until `done` holds, at most `secs` seconds, and never less than 60: a
/// loaded machine can hold a thread back for long.
async fn wait_for(rig: &mut Rig, secs: u64, done: impl Fn(&Rig) -> bool) -> bool {
    for _ in 0..secs.max(60) * 50 {
        if done(rig) {
            return true;
        }
        rig.play_sound_card();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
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
    // The answer is queued before the phase changes, but a worker task sends it.
    assert!(wait_for(&mut rig, 5, |rig| rig.signals.sent().len() > 1).await);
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

/// A computer without a microphone.
struct NoMicAudio;

impl AudioIo for NoMicAudio {
    fn start(
        &mut self,
        _mic: PcmQueue,
        _speaker: PcmQueue,
        _errors: UnboundedSender<String>,
        _ask: bool,
    ) -> Box<dyn AudioGuard> {
        Box::new(())
    }

    fn missing(&self) -> Option<CallProblem> {
        missing_devices(false, true)
    }
}

#[tokio::test]
async fn a_call_without_a_microphone_is_not_placed() {
    let (sink, events) = zalor_ui::event_channel();
    let (inputs, rx) = mpsc::unbounded_channel();
    let relay = SocketAddr::from(([127, 0, 0, 1], 9));
    let signals = Arc::new(FakeSignals {
        relay,
        sfu: relay,
        share_answer: Mutex::new(json!({})),
        inputs: inputs.clone(),
        sent: Mutex::new(Vec::new()),
    });
    let driver = CallDriver::new("imei-1".into(), sink, conv_for, NoMicAudio);
    let task = tokio::spawn(driver.run(signals.clone(), rx));
    inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: UserId::new("42"),
            video: false,
        })
        .unwrap();
    let mut seen = None;
    for _ in 0..100 {
        if let Ok(e) = events.try_recv() {
            seen = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        matches!(
            seen,
            Some(ClientEvent::CallUpdate(CallUpdate::Problem {
                problem: CallProblem::NoMicrophone,
                refused: true,
            }))
        ),
        "{seen:?}"
    );
    assert!(signals.ids().is_empty(), "{:?}", signals.ids());
    task.abort();
}

#[test]
fn only_a_device_that_does_not_open_gets_a_dialog() {
    let open = |why: &str| audio_problem(&format!("{AUDIO_OPEN_FAILED}: {why}"));
    assert_eq!(open("no input device"), Some(CallProblem::NoMicrophone));
    assert_eq!(open("no output device"), Some(CallProblem::NoSpeaker));
    assert_eq!(open("audio device: busy"), Some(CallProblem::DeviceFailed));
    assert_eq!(audio_problem("audio device: xrun"), None);
    assert_eq!(
        audio_problem(crate::platform_media::MICROPHONE_DENIED),
        Some(CallProblem::MicrophoneDenied)
    );
    assert_eq!(
        missing_devices(false, false),
        Some(CallProblem::NoMicrophoneNorSpeaker)
    );
}

/// The Android side reports a refused permission in the words this side knows.
#[test]
fn the_android_devices_name_a_refused_permission() {
    let java = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/zalor-android/android/app/src/main/java/io/github/tnowad/zalor"
    );
    for (file, words) in [
        ("CallAudio.java", crate::platform_media::MICROPHONE_DENIED),
        ("CallAudio.java", crate::platform_media::MICROPHONE_ALLOWED),
        ("CameraFeed.java", crate::platform_media::CAMERA_DENIED),
    ] {
        let source = std::fs::read_to_string(format!("{java}/{file}")).unwrap();
        assert!(source.contains(&format!("\"{words}\"")), "{file}");
    }
}
