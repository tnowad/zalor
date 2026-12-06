//! 1-1 voice and video calls: the `zalo_call` engine wired to the app (`docs/re/calls.md` §7
//! and §9).
//!
//! [`CallDriver`] runs as one task per signed-in account. It owns the sans-IO
//! [`CallEngine`] and, during a call, a [`RelaySession`] on a UDP socket and the audio pipeline:
//!
//! - realtime `voip` controls arrive as [`CallInput::Control`] and go to
//!   [`CallEngine::on_control`];
//! - the engine's signals go, in order, to a [`SignalTransport`] (the real one is an encrypted GET
//!   on the `voice_call` domain, [`zalo_client::call`]); the decrypted answers come back to
//!   [`CallEngine::on_response`];
//! - media commands drive the relay session; its datagrams go over the socket and its events back
//!   to the engine;
//! - every 20 ms while the call is up: microphone frames are Opus-encoded and sent, and one frame
//!   from the jitter buffer goes to the speaker;
//! - both state machines' timers run at the earlier of their `poll_timeout`s;
//! - engine events become model events ([`ClientEvent::CallIncoming`], ...).
//!
//! The sound card is behind [`AudioIo`]: [`CpalIo`] opens the default devices on a thread of its
//! own (cpal streams are not `Send` everywhere), tests use [`zalo_call_media::device::FakeDevice`].
//!
//! Video calls add the threads of [`crate::video`]: the camera ([`CameraIo`]; the app opens the
//! system camera, tests a test pattern) is previewed and encoded on its thread, and the encoded
//! frames come back here for [`RelaySession::send_video_frame`]; the peer's packets go to a decode
//! thread, whose pictures land in the [`VideoFeed`] the UI draws. The peer's key frame requests
//! (PLI / FIR) reach the encoder; the decoder's go out as a PLI.

use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::time::{Interval, MissedTickBehavior};
use zalo_call::call::{
    CallConfig, CallEngine, CallEvent, EndReason, MediaCommand, MediaEvent, Output, Peer, Phase,
    call_id_from_random,
};
use zalo_call::relay::{KeyRequest, RelayConfig, RelayEvent, RelaySession};
use zalo_call::signal::{CallKind, OutgoingSignal, PeerEnd, PeerMedia, SignalCommand, VoipControl};
use zalo_call::video::{VideoPlan, plan_from_zrtc_config};
use zalo_call_media::codec::EncoderConfig;
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::video::EncodedFrame;
use zalo_call_media::video::pipeline::SenderConfig;
use zalo_call_media::{AudioReceiver, AudioSender, FRAME_SAMPLES, PcmQueue};
use zalor_model::{CallOutcome, CallPhase, ClientEvent, ConvId, UserId, VideoFeed};
use zalor_ui::EventSink;

use crate::video::{CameraIo, Downlink, PatternCamera, Uplink};

/// Something the backend hands the call task.
#[derive(Debug)]
pub enum CallInput {
    /// A realtime control with `act_type == "voip"`. `ts` is the control's `content.ts`.
    Control {
        act: String,
        data: Value,
        ts: Option<i64>,
    },
    Dial {
        conv: ConvId,
        peer: UserId,
        video: bool,
    },
    Answer,
    Decline,
    HangUp,
    Mute(bool),
    /// Our camera on or off (video calls; before answering, it answers without the camera).
    Camera(bool),
}

/// Sends one signal: `api_id` is [`SignalCommand::api_id`], `params` the plaintext JSON of
/// [`OutgoingSignal::http_params`]. Returns the decrypted `data` of the answer.
pub trait SignalTransport: Send + Sync + 'static {
    fn send(
        &self,
        api_id: u32,
        params: String,
    ) -> impl Future<Output = Result<Value, String>> + Send;
}

/// Keeps the sound card open while alive.
pub trait AudioGuard: Send {}

impl<T: Send> AudioGuard for T {}

/// Opens capture and playback on the 16 kHz mono queues. Device errors go to `errors`.
pub trait AudioIo: Send + 'static {
    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        errors: UnboundedSender<String>,
    ) -> Box<dyn AudioGuard>;
}

/// The default input and output through cpal, on a thread of their own.
pub struct CpalIo;

#[cfg(not(feature = "call-audio"))]
impl AudioIo for CpalIo {
    /// Lean dev build (`cargo dev`): no audio devices are compiled in.
    fn start(
        &mut self,
        _mic: PcmQueue,
        _speaker: PcmQueue,
        errors: UnboundedSender<String>,
    ) -> Box<dyn AudioGuard> {
        let _ = errors.send("this build has no audio support (feature call-audio)".to_owned());
        Box::new(())
    }
}

#[cfg(feature = "call-audio")]
impl AudioIo for CpalIo {
    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        errors: UnboundedSender<String>,
    ) -> Box<dyn AudioGuard> {
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("zalor-audio".into())
            .spawn(move || {
                let err = errors.clone();
                let opened = zalo_call_media::cpal_io::CpalAudio::start(
                    mic,
                    speaker,
                    &zalo_call_media::cpal_io::DeviceChoice::default(),
                    move |e| {
                        let _ = err.send(e.to_string());
                    },
                );
                match opened {
                    Ok(audio) => {
                        log::info!("call audio: default input and output opened");
                        // Until the guard (the sender) is dropped.
                        let _ = stop_rx.recv();
                        drop(audio);
                        log::info!("call audio: devices closed");
                    }
                    Err(e) => {
                        let _ = errors.send(format!("cannot open the audio devices: {e}"));
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("call audio: cannot start the audio thread: {e}");
        }
        Box::new(stop_tx)
    }
}

/// The audio of a running call.
struct Audio {
    sender: AudioSender,
    receiver: AudioReceiver,
    mic: PcmQueue,
    speaker: PcmQueue,
    _device: Box<dyn AudioGuard>,
    encode_errors: u64,
}

/// The relay session (its socket is [`CallDriver::socket`]).
struct Media {
    relay: RelaySession,
    /// `zrtc_config.minAudioDelayMs`, for the jitter buffer.
    min_delay: Option<Duration>,
    audio: Option<Audio>,
}

/// The video of a running video call.
struct Video {
    /// The peer's pictures (decode thread).
    downlink: Option<Downlink>,
    /// Our camera, while on.
    uplink: Option<Uplink>,
    frames_tx: UnboundedSender<EncodedFrame>,
    frames_rx: UnboundedReceiver<EncodedFrame>,
    want_key_rx: UnboundedReceiver<()>,
    /// How to encode (the start rung of the call's ladder).
    sender: SenderConfig,
    /// Frames handed to the relay, packets out, for the stats line.
    sent_frames: u64,
    stats_at: Instant,
}

/// What the app knows about the running call beyond the engine.
#[derive(Clone, Debug)]
struct Current {
    call_id: Option<u32>,
    conv: ConvId,
    peer: UserId,
    video: bool,
    connected: bool,
}

/// How a call's conversation id is made from the peer's Zalo id.
pub type ConvFor = fn(&str) -> ConvId;

/// The call task's state.
pub struct CallDriver<A> {
    engine: CallEngine,
    imei: String,
    events: EventSink,
    conv_for: ConvFor,
    relay_config: RelayConfig,
    audio_io: A,
    media: Option<Media>,
    socket: Option<UdpSocket>,
    /// The 20 ms audio clock, while audio runs.
    ticker: Option<Interval>,
    muted: bool,
    current: Option<Current>,
    signals: Option<UnboundedSender<OutgoingSignal>>,
    audio_errors_tx: UnboundedSender<String>,
    audio_errors: UnboundedReceiver<String>,
    feed: VideoFeed,
    camera_io: Box<dyn CameraIo>,
    /// Our camera, as the user wants it (video calls).
    camera_on: bool,
    /// The video plan of the negotiated call (video calls).
    video_plan: Option<VideoPlan>,
    video: Option<Video>,
    video_errors_tx: UnboundedSender<String>,
    video_errors: UnboundedReceiver<String>,
}

/// Wall-clock milliseconds.
fn wall_ms() -> i64 {
    super::map::now().millis()
}

/// Random bits without a rand dependency: the std hasher's random keys over the clock.
fn random_u32() -> u32 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.finish() as u32
}

enum Step {
    Input(Option<CallInput>),
    Response(Option<(SignalCommand, Result<Value, String>)>),
    Datagram(std::io::Result<(usize, SocketAddr)>),
    Tick,
    Timer,
    AudioError(Option<String>),
    VideoError(Option<String>),
    /// An encoded frame of our camera.
    Encoded(EncodedFrame),
    /// The decoder wants a key frame from the peer.
    PeerKey,
}

/// The next message of an optional channel (pending when there is none).
async fn recv_opt<T>(rx: Option<&mut UnboundedReceiver<T>>) -> Option<T> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn recv_datagram(
    socket: Option<&UdpSocket>,
    buf: &mut [u8],
) -> std::io::Result<(usize, SocketAddr)> {
    match socket {
        Some(s) => s.recv_from(buf).await,
        None => std::future::pending().await,
    }
}

async fn tick(ticker: Option<&mut Interval>) {
    match ticker {
        Some(t) => {
            t.tick().await;
        }
        None => std::future::pending().await,
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
        None => std::future::pending().await,
    }
}

/// Sends the engine's signals one at a time, in order, and hands the answers back.
async fn signal_worker<S: SignalTransport>(
    transport: Arc<S>,
    imei: String,
    mut rx: UnboundedReceiver<OutgoingSignal>,
    answers: UnboundedSender<(SignalCommand, Result<Value, String>)>,
) {
    while let Some(signal) = rx.recv().await {
        let command = signal.command();
        let params = signal.http_params(&imei);
        log::info!(
            "call {}: sending {} {} (api {})",
            signal.call_id(),
            command.code(),
            command.path(),
            command.api_id()
        );
        let result = transport.send(command.api_id(), params).await;
        match &result {
            Ok(data) => {
                log::info!(
                    "call {}: {} answered (status {})",
                    signal.call_id(),
                    command.path(),
                    data.get("status")
                        .map_or_else(|| "-".to_owned(), Value::to_string)
                );
                // "-": the server's `data` has no status. The envelope said
                // error_code 0 (otherwise this is an Err); only 401's answer
                // carries a body the engine reads.
                log::debug!(
                    "call {}: {} answer data: {}",
                    signal.call_id(),
                    command.path(),
                    value_shape(data)
                );
            }
            Err(e) => log::warn!("call {}: {} failed: {e}", signal.call_id(), command.path()),
        }
        if answers.send((command, result)).is_err() {
            return;
        }
    }
}

impl<A: AudioIo> CallDriver<A> {
    pub fn new(imei: String, events: EventSink, conv_for: ConvFor, audio_io: A) -> Self {
        let (audio_errors_tx, audio_errors) = mpsc::unbounded_channel();
        let (video_errors_tx, video_errors) = mpsc::unbounded_channel();
        Self {
            engine: CallEngine::new(CallConfig::default()),
            imei,
            events,
            conv_for,
            relay_config: RelayConfig::default(),
            audio_io,
            media: None,
            socket: None,
            ticker: None,
            muted: false,
            current: None,
            signals: None,
            audio_errors_tx,
            audio_errors,
            feed: VideoFeed::new(),
            // Without a camera: a test pattern (tests never open a device).
            camera_io: Box::new(PatternCamera {
                width: 640,
                height: 360,
                fps: 15,
                tint: 0,
            }),
            camera_on: false,
            video_plan: None,
            video: None,
            video_errors_tx,
            video_errors,
        }
    }

    /// Where video pictures go, and which camera to open.
    #[must_use]
    pub fn with_video(mut self, feed: VideoFeed, camera: impl CameraIo) -> Self {
        self.feed = feed;
        self.camera_io = Box::new(camera);
        self
    }

    /// Runs until `inputs` closes (sign-out or shutdown), hanging up a running call first.
    pub async fn run<S: SignalTransport>(
        mut self,
        transport: Arc<S>,
        mut inputs: UnboundedReceiver<CallInput>,
    ) {
        let (signal_tx, signal_rx) = mpsc::unbounded_channel();
        let (answer_tx, mut answers) = mpsc::unbounded_channel();
        let worker = tokio::spawn(signal_worker(
            transport,
            self.imei.clone(),
            signal_rx,
            answer_tx,
        ));
        self.signals = Some(signal_tx);
        let mut buf = vec![0u8; 2048];
        loop {
            let deadline = self.deadline();
            let (frames_rx, want_key_rx) = match self.video.as_mut() {
                Some(v) => (Some(&mut v.frames_rx), Some(&mut v.want_key_rx)),
                None => (None, None),
            };
            let step = tokio::select! {
                i = inputs.recv() => Step::Input(i),
                r = answers.recv() => Step::Response(r),
                d = recv_datagram(self.socket.as_ref(), &mut buf) => Step::Datagram(d),
                () = tick(self.ticker.as_mut()) => Step::Tick,
                () = sleep_until(deadline) => Step::Timer,
                e = self.audio_errors.recv() => Step::AudioError(e),
                e = self.video_errors.recv() => Step::VideoError(e),
                Some(f) = recv_opt(frames_rx) => Step::Encoded(f),
                Some(()) = recv_opt(want_key_rx) => Step::PeerKey,
            };
            let now = Instant::now();
            self.sync_stats();
            match step {
                Step::Input(Some(input)) => self.input(input, now),
                Step::Input(None) => break,
                Step::Response(Some((command, result))) => {
                    let data = result.unwrap_or_else(|e| json!({"status": -1, "msg": e}));
                    self.engine.on_response(command, &data, now);
                }
                Step::Datagram(Ok((n, from))) => {
                    if let Some(m) = &mut self.media {
                        m.relay.handle_datagram(from, &buf[..n], now);
                    }
                }
                Step::Datagram(Err(e)) => {
                    // ICMP unreachable shows up here on some systems; keep going.
                    log::debug!("call: UDP receive error: {e}");
                }
                Step::Tick => self.audio_tick(now),
                Step::Timer => {
                    self.engine.handle_timeout(now);
                    if let Some(m) = &mut self.media {
                        m.relay.handle_timeout(now);
                    }
                }
                Step::AudioError(Some(e)) => {
                    log::warn!("call audio: {e}");
                    self.emit(ClientEvent::Error {
                        message: format!("Call audio: {e}"),
                    });
                }
                Step::VideoError(Some(e)) => {
                    log::warn!("call video: {e}");
                    self.emit(ClientEvent::Error {
                        message: format!("Call video: {e}"),
                    });
                }
                Step::Encoded(frame) => self.send_video(&frame, now),
                Step::PeerKey => {
                    if let Some(m) = &mut self.media
                        && m.relay.request_key_frame(now)
                    {
                        log::info!("call video: PLI sent (the picture needs a key frame)");
                    }
                }
                Step::Response(None) | Step::AudioError(None) | Step::VideoError(None) => {}
            }
            self.pump(now);
        }
        // Signed out or quitting: end the call properly, then let the last signals go.
        if self.engine.call_id().is_some() {
            let now = Instant::now();
            self.sync_stats();
            let _ = self.engine.hangup(now);
            self.pump(now);
        }
        self.signals = None;
        let _ = tokio::time::timeout(Duration::from_secs(3), worker).await;
    }

    fn emit(&self, event: ClientEvent) {
        if !self.events.send(event) {
            log::debug!("the model is gone; dropping a call event");
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let relay = self.media.as_ref().and_then(|m| m.relay.poll_timeout());
        match (self.engine.poll_timeout(), relay) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn sync_stats(&mut self) {
        if let Some(m) = &self.media {
            let s = m.relay.stats();
            self.engine.set_media_stats(s.rx, s.tx);
        }
    }

    fn input(&mut self, input: CallInput, now: Instant) {
        match input {
            CallInput::Control { act, data, ts } => match VoipControl::parse(&act, &data) {
                Ok(mut control) => {
                    if control.ts_ms.is_none() {
                        control.ts_ms = ts;
                    }
                    log::info!(
                        "call: voip control {act} (call {})",
                        data.get("callId")
                            .or_else(|| data.get("id"))
                            .map_or_else(|| "?".to_owned(), Value::to_string)
                    );
                    if act == "request" {
                        log::debug!("call: request control shape: {}", request_shape(&data));
                    }
                    self.engine.on_control(control, wall_ms(), now);
                }
                Err(e) => log::warn!("call: cannot parse voip control {act}: {e}"),
            },
            CallInput::Dial { conv, peer, video } => {
                if self.engine.call_id().is_some() {
                    self.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer,
                        outgoing: true,
                        video,
                        outcome: CallOutcome::Failed("already in a call".into()),
                        duration_s: 0,
                        ts: super::map::now(),
                    });
                    return;
                }
                let call_id = call_id_from_random(random_u32());
                self.muted = false;
                self.camera_on = video;
                let target = Peer {
                    id: peer.to_string(),
                    name: String::new(),
                };
                let kind = if video {
                    CallKind::Video
                } else {
                    CallKind::Voice
                };
                if let Err(e) = self.engine.dial(target, kind, call_id, now) {
                    log::warn!("call: cannot dial: {e}");
                    return;
                }
                log::info!(
                    "call {call_id}: dialling {peer} ({})",
                    if video { "video" } else { "voice" }
                );
                self.current = Some(Current {
                    call_id: Some(call_id),
                    conv: conv.clone(),
                    peer: peer.clone(),
                    video,
                    connected: false,
                });
                self.emit(ClientEvent::CallStarted {
                    call_id,
                    conv,
                    peer,
                    video,
                });
            }
            CallInput::Answer => {
                if let Err(e) = self.engine.answer(now) {
                    log::info!("call: answer: {e}");
                }
            }
            CallInput::Decline => {
                if let Err(e) = self.engine.reject(now) {
                    log::info!("call: decline: {e}");
                }
            }
            CallInput::HangUp => {
                if let Err(e) = self.engine.hangup(now) {
                    log::info!("call: hang up: {e}");
                }
            }
            CallInput::Mute(muted) => {
                self.muted = muted;
                self.engine.set_muted(muted);
            }
            CallInput::Camera(on) => self.set_camera(on),
        }
    }

    /// Our camera on or off in a video call: tell the peer (12006) and open or close it.
    fn set_camera(&mut self, on: bool) {
        if !self.current.as_ref().is_some_and(|c| c.video) {
            log::debug!("call: camera {on} outside a video call");
            return;
        }
        log::info!("call video: camera {}", if on { "on" } else { "off" });
        self.camera_on = on;
        self.engine.set_camera(on);
        let Some(v) = &mut self.video else { return };
        if !on {
            v.uplink = None;
        } else if v.uplink.is_none() {
            v.uplink = Some(Uplink::start(
                self.camera_io.as_mut(),
                v.sender,
                self.feed.clone(),
                v.frames_tx.clone(),
                self.video_errors_tx.clone(),
            ));
        }
    }

    /// Video starts for a video call: the decode thread and, with the camera on, the camera.
    fn start_video(&mut self) {
        if self.video.is_some() || !self.current.as_ref().is_some_and(|c| c.video) {
            return;
        }
        let plan = self
            .video_plan
            .clone()
            .unwrap_or_else(|| plan_from_zrtc_config(&Value::Null));
        let sender = SenderConfig::from_plan(&plan);
        let (frames_tx, frames_rx) = mpsc::unbounded_channel();
        let (want_key_tx, want_key_rx) = mpsc::unbounded_channel();
        let downlink = match Downlink::start(self.feed.clone(), want_key_tx.clone()) {
            Ok(d) => Some(d),
            Err(e) => {
                log::warn!("call video: cannot start the decode thread: {e}");
                None
            }
        };
        let uplink = self.camera_on.then(|| {
            Uplink::start(
                self.camera_io.as_mut(),
                sender,
                self.feed.clone(),
                frames_tx.clone(),
                self.video_errors_tx.clone(),
            )
        });
        log::info!(
            "call video: started (ladder {:?}, camera {})",
            plan.ladder
                .iter()
                .map(|r| format!("{}:{}x{}@{}/{}k", r.id, r.width, r.height, r.fps, r.kbps))
                .collect::<Vec<_>>(),
            if self.camera_on { "on" } else { "off" }
        );
        self.video = Some(Video {
            downlink,
            uplink,
            frames_tx,
            frames_rx,
            want_key_rx,
            sender,
            sent_frames: 0,
            stats_at: Instant::now(),
        });
    }

    /// One encoded frame of our camera to the relay.
    fn send_video(&mut self, frame: &EncodedFrame, now: Instant) {
        let Some(m) = &mut self.media else { return };
        if !m.relay.is_started() {
            return;
        }
        match m.relay.send_video_frame(&frame.data, frame.key, now) {
            Ok(0) => {}
            Ok(_) => {
                if let Some(v) = &mut self.video {
                    v.sent_frames += 1;
                    if v.sent_frames == 1 {
                        log::info!(
                            "call video: first frame sent ({}x{}, {} bytes, key {})",
                            frame.width,
                            frame.height,
                            frame.data.len(),
                            frame.key
                        );
                    }
                    if now.saturating_duration_since(v.stats_at) >= Duration::from_secs(5) {
                        v.stats_at = now;
                        let s = m.relay.stats();
                        let r = m.relay.rtcp_counters();
                        log::info!(
                            "call video relay: tx {} pkts ({} resent), rx {} pkts ({} bad, {} PT 100), peer key requests {}; rtcp sent twcc {} reports {} nack {} pli {}",
                            s.video_tx,
                            s.retransmits,
                            s.video_rx,
                            s.video_rx_bad,
                            s.video_rx_fec,
                            s.key_requests,
                            r.twcc,
                            r.reports,
                            r.nack,
                            r.pli
                        );
                    }
                }
            }
            Err(e) => log::debug!("call video: frame not sent: {e}"),
        }
    }

    /// Runs the engine's and the relay's outputs until both are quiet.
    fn pump(&mut self, now: Instant) {
        loop {
            let mut busy = false;
            while let Some(out) = self.engine.poll_output() {
                busy = true;
                match out {
                    Output::Signal(s) => {
                        if let Some(tx) = &self.signals {
                            let _ = tx.send(s);
                        }
                    }
                    Output::Media(m) => self.media_command(m, now),
                    Output::Event(e) => self.call_event(e),
                }
            }
            let mut relay_events = Vec::new();
            if let Some(m) = &mut self.media {
                while let Some(t) = m.relay.poll_transmit() {
                    let Some(socket) = &self.socket else { break };
                    if let Err(e) = socket.try_send_to(&t.data, t.to) {
                        log::debug!("call: UDP send to {} failed: {e}", t.to);
                    }
                }
                relay_events.extend(std::iter::from_fn(|| m.relay.poll_event()));
            }
            for e in relay_events {
                busy = true;
                self.relay_event(e, now);
            }
            if !busy {
                return;
            }
        }
    }

    fn relay_event(&mut self, event: RelayEvent, now: Instant) {
        match event {
            RelayEvent::Prepared(relay) => {
                match &relay {
                    Some(r) => log::info!(
                        "call: relay {} chosen (public address {:?})",
                        r.server.rtp_addr,
                        r.public_addr
                    ),
                    None => log::warn!("call: no relay answered InitZRTP"),
                }
                self.engine.on_relay_prepared(relay, now);
            }
            RelayEvent::Audio(p) => {
                if let Some(a) = self.media.as_mut().and_then(|m| m.audio.as_mut()) {
                    a.receiver.push(p.index, p.payload, now);
                }
            }
            RelayEvent::Video(p) => {
                if let Some(d) = self.video.as_ref().and_then(|v| v.downlink.as_ref()) {
                    d.push(p);
                }
            }
            RelayEvent::KeyFrameRequest(why) => {
                if why != KeyRequest::Start {
                    log::info!("call video: the peer asked for a key frame ({why:?})");
                }
                if let Some(u) = self.video.as_ref().and_then(|v| v.uplink.as_ref()) {
                    u.request_key();
                }
            }
            RelayEvent::Media(e) => {
                log::info!("call: media event {e:?}");
                self.engine.on_media_event(e, now);
            }
            RelayEvent::VideoRung(_) => {} // wired by the call driver
        }
    }

    /// [`MediaCommand::Negotiate`]: a relay session for the call and a UDP socket for it.
    fn negotiate(&mut self, params: &zalo_call::call::MediaParams, now: Instant) {
        self.media = None;
        self.socket = None;
        self.ticker = None;
        self.muted = params.muted;
        let seq = random_u32() as u16;
        let ts = random_u32();
        self.video = None;
        self.video_plan =
            (params.kind == CallKind::Video).then(|| plan_from_zrtc_config(&params.zrtc_config));
        let relay = match RelaySession::new(params, self.relay_config, seq, ts) {
            Ok(r) => r,
            Err(e) => {
                log::warn!(
                    "call {}: cannot set up the relay session: {e}",
                    params.call_id
                );
                self.engine
                    .on_media_event(MediaEvent::Failed(e.to_string()), now);
                return;
            }
        };
        let socket = match bind_udp() {
            Ok(s) => s,
            Err(e) => {
                log::warn!("call: cannot open a UDP socket: {e}");
                self.engine
                    .on_media_event(MediaEvent::Failed(format!("UDP socket: {e}")), now);
                return;
            }
        };
        log::info!(
            "call {}: media session, {} relay(s), local UDP {:?}, media uids {} -> {}",
            params.call_id,
            params.servers.len(),
            socket.local_addr().ok(),
            params.local_uid,
            params.peer_uid
        );
        let min_delay = params
            .zrtc_config
            .get("minAudioDelayMs")
            .and_then(Value::as_u64)
            .filter(|ms| (20..=1000).contains(ms))
            .map(Duration::from_millis);
        let mut relay = relay;
        #[allow(clippy::cast_precision_loss)] // milliseconds since 1970 fit in 52 bits
        relay.set_wall_clock(now, wall_ms() as f64);
        self.socket = Some(socket);
        self.media = Some(Media {
            relay,
            min_delay,
            audio: None,
        });
    }

    fn media_command(&mut self, command: MediaCommand, now: Instant) {
        match command {
            MediaCommand::Negotiate(params) => self.negotiate(&params, now),
            MediaCommand::Prepare => {
                if let Some(m) = &mut self.media {
                    m.relay.prepare(now);
                }
            }
            MediaCommand::Start { rtp_ser_ip } => {
                let Some(m) = &mut self.media else { return };
                log::info!("call: media start (callee's relay {rtp_ser_ip:?})");
                m.relay.start(rtp_ser_ip.as_deref(), now);
                self.start_video();
                let Some(m) = &mut self.media else { return };
                if m.audio.is_none() {
                    match start_audio(
                        m.min_delay,
                        self.muted,
                        &mut self.audio_io,
                        &self.audio_errors_tx,
                    ) {
                        Ok(a) => {
                            m.audio = Some(a);
                            let mut ticker = tokio::time::interval(Duration::from_millis(20));
                            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
                            self.ticker = Some(ticker);
                        }
                        Err(e) => {
                            log::warn!("call: cannot start the audio pipeline: {e}");
                            self.engine.on_media_event(MediaEvent::Failed(e), now);
                        }
                    }
                }
            }
            MediaCommand::Mute(muted) => {
                self.muted = muted;
                if let Some(a) = self.media.as_mut().and_then(|m| m.audio.as_mut()) {
                    a.sender.set_muted(muted);
                }
            }
            MediaCommand::Stop => {
                self.ticker = None;
                if self.video.take().is_some() {
                    log::info!("call video: stopped");
                }
                self.feed.clear_all();
                let socket = self.socket.take();
                if let Some(mut m) = self.media.take() {
                    let s = m.relay.stats();
                    self.engine.set_media_stats(s.rx, s.tx);
                    m.relay.stop();
                    while let Some(t) = m.relay.poll_transmit() {
                        if let Some(socket) = &socket {
                            let _ = socket.try_send_to(&t.data, t.to);
                        }
                    }
                    let jitter = m.audio.as_ref().map(|a| a.receiver.stats());
                    log::info!(
                        "call: media stopped: tx {} rx {} rx_bad {}; video tx {} rx {} rx_bad {} resent {} key requests {}; jitter {jitter:?}",
                        s.tx,
                        s.rx,
                        s.rx_bad,
                        s.video_tx,
                        s.video_rx,
                        s.video_rx_bad,
                        s.retransmits,
                        s.key_requests
                    );
                    log::info!(
                        "call: media rx detail: key from {}; of the bad: {} not RTP, {} with a foreign SSRC; {} replayed, {} rescued (other key / ROC), {} other relay packets, {} from non-relay addresses",
                        m.relay.key_source(),
                        s.rx_not_rtp,
                        s.rx_foreign_ssrc,
                        s.rx_dup,
                        s.rx_rescued,
                        s.rx_other,
                        s.rx_foreign_addr
                    );
                }
            }
            other => log::debug!("call: media command not handled: {other:?}"),
        }
    }

    /// One 20 ms step: microphone frames out, one frame to the speaker.
    fn audio_tick(&mut self, now: Instant) {
        let Some(m) = &mut self.media else { return };
        let Some(a) = &mut m.audio else { return };
        // At most a few frames per tick, so a stalled loop does not burst.
        for _ in 0..3 {
            let Some(frame) = a.mic.pop_frame() else {
                break;
            };
            match a.sender.encode(&frame) {
                Ok(opus) => {
                    if let Err(e) = m.relay.send_audio(&opus) {
                        log::debug!("call: audio not sent: {e}");
                    }
                }
                Err(e) => {
                    a.encode_errors += 1;
                    if a.encode_errors == 1 {
                        log::warn!("call: Opus encode failed: {e}");
                    }
                }
            }
        }
        // Keep at most ~100 ms queued for the speaker; the device pulls at its own clock
        // (some ALSA setups use long periods, so a little slack avoids gaps).
        if a.speaker.len() < 5 * FRAME_SAMPLES {
            a.speaker.push(&a.receiver.pull());
        }
        let _ = now;
    }

    fn call_event(&mut self, event: CallEvent) {
        match event {
            CallEvent::Incoming(inc) => {
                let conv = (self.conv_for)(&inc.caller_id);
                let peer = UserId::new(inc.caller_id.as_str());
                let video = inc.kind() == CallKind::Video;
                log::info!(
                    "call {}: incoming from {} ({}), relay {}",
                    inc.call_id,
                    inc.caller_id,
                    inc.caller_name,
                    inc.server.rtp_addr
                );
                self.muted = false;
                self.camera_on = video;
                self.current = Some(Current {
                    call_id: Some(inc.call_id),
                    conv: conv.clone(),
                    peer: peer.clone(),
                    video,
                    connected: false,
                });
                self.emit(ClientEvent::CallIncoming {
                    call_id: inc.call_id,
                    conv,
                    peer,
                    peer_name: inc.caller_name.clone(),
                    video,
                });
            }
            CallEvent::Phase { call_id, phase } => {
                log::info!("call {call_id}: {phase:?}");
                if phase == Phase::Connected
                    && let Some(c) = &mut self.current
                {
                    c.connected = true;
                }
                let phase = match phase {
                    Phase::Calling => CallPhase::Dialing,
                    Phase::Ringing => CallPhase::Ringing,
                    Phase::Incoming => CallPhase::Incoming,
                    Phase::Answering => CallPhase::Connecting,
                    Phase::Connected => CallPhase::Connected,
                };
                self.emit(ClientEvent::CallPhase {
                    call_id,
                    phase,
                    at: super::map::now(),
                });
            }
            CallEvent::PeerMedia { call_id, change } => {
                log::info!("call {call_id}: peer {change:?}");
                match change {
                    PeerMedia::Mic { muted } => {
                        self.emit(ClientEvent::CallPeerMuted { call_id, muted });
                    }
                    PeerMedia::Camera { on } => {
                        self.emit(ClientEvent::CallPeerCamera { call_id, on });
                    }
                    PeerMedia::Screen { .. } => {}
                }
            }
            CallEvent::Ended {
                call_id,
                peer_id,
                caller,
                reason,
                duration_s,
            } => {
                log::info!("call {call_id}: ended ({reason:?}), {duration_s} s");
                let current = self.current.take().filter(|c| c.call_id == Some(call_id));
                let connected = current.as_ref().is_some_and(|c| c.connected) || duration_s > 0;
                let (conv, peer, video) = match current {
                    Some(c) => (c.conv, c.peer, c.video),
                    None => (
                        (self.conv_for)(&peer_id),
                        UserId::new(peer_id.as_str()),
                        false,
                    ),
                };
                self.emit(ClientEvent::CallEnded {
                    call_id: Some(call_id),
                    conv,
                    peer,
                    outgoing: caller,
                    video,
                    outcome: outcome(&reason, caller, connected),
                    duration_s,
                    ts: super::map::now(),
                });
            }
            other => log::debug!("call: event not mapped: {other:?}"),
        }
    }
}

fn bind_udp() -> std::io::Result<UdpSocket> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0")?;
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s)
}

fn start_audio(
    min_delay: Option<Duration>,
    muted: bool,
    io: &mut impl AudioIo,
    errors: &UnboundedSender<String>,
) -> Result<Audio, String> {
    let mut sender = AudioSender::new(EncoderConfig::default()).map_err(|e| e.to_string())?;
    sender.set_muted(muted);
    let mut jitter = JitterConfig::default();
    if let Some(d) = min_delay {
        jitter.min_delay = d;
        jitter.max_delay = jitter.max_delay.max(d);
    }
    let receiver = AudioReceiver::new(jitter).map_err(|e| e.to_string())?;
    // 200 ms each way at most.
    let mic = PcmQueue::new(10);
    let speaker = PcmQueue::new(10);
    let device = io.start(mic.clone(), speaker.clone(), errors.clone());
    Ok(Audio {
        sender,
        receiver,
        mic,
        speaker,
        _device: device,
        encode_errors: 0,
    })
}

/// The chat line's outcome for an engine end reason.
fn outcome(reason: &EndReason, caller: bool, connected: bool) -> CallOutcome {
    if connected {
        return match reason {
            EndReason::MediaFailed(why) => CallOutcome::Failed(why.clone()),
            _ => CallOutcome::Completed,
        };
    }
    match reason {
        EndReason::Local if caller => CallOutcome::Cancelled,
        EndReason::Local | EndReason::Rejected => CallOutcome::Declined,
        EndReason::Peer(PeerEnd::Busy) => CallOutcome::Busy,
        EndReason::Peer(PeerEnd::Reject) | EndReason::Declined => {
            if caller {
                CallOutcome::PeerDeclined
            } else {
                CallOutcome::Missed
            }
        }
        EndReason::Peer(PeerEnd::Cancel | PeerEnd::EndCall) | EndReason::HandledElsewhere => {
            if caller {
                CallOutcome::NoAnswer
            } else {
                CallOutcome::Missed
            }
        }
        EndReason::NoRing | EndReason::NoAnswer => CallOutcome::NoAnswer,
        EndReason::Unreachable => CallOutcome::Failed("unreachable".into()),
        EndReason::RequestFailed { status, msg } => {
            CallOutcome::Failed(format!("the server refused the call ({status} {msg})"))
        }
        EndReason::NoServer => CallOutcome::Failed("no call relay answered".into()),
        EndReason::ServerEnded => CallOutcome::Failed("ended by the relay".into()),
        EndReason::MediaTimeout => CallOutcome::Failed("no audio from the other side".into()),
        EndReason::MediaFailed(why) => CallOutcome::Failed(why.clone()),
    }
}

/// The keys of a JSON value and the kind of each value (no values: they
/// carry ids, names and the session).
fn value_shape(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let keys: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{k}:{}", kind_of(v)))
                .collect();
            format!("{{{}}}", keys.join(", "))
        }
        other => kind_of(other).to_owned(),
    }
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(s) if s.is_empty() => "empty string",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// An object, or JSON text of one (as the controls nest them).
fn maybe_json(v: Option<&Value>) -> serde_json::Map<String, Value> {
    match v {
        Some(Value::Object(m)) => m.clone(),
        Some(Value::String(s)) => match serde_json::from_str(s) {
            Ok(Value::Object(m)) => m,
            _ => serde_json::Map::new(),
        },
        _ => serde_json::Map::new(),
    }
}

/// What the `request` control carries for the SRTP keys and SSRCs: where the
/// session is, its length, whether `session` and `params.sessId` agree, and
/// the `zrtc_config` keys. No session bytes or ids.
fn request_shape(data: &Value) -> String {
    let params = maybe_json(data.get("params"));
    let len = |v: Option<&Value>| v.and_then(Value::as_str).map(str::len);
    let session = data.get("session").and_then(Value::as_str);
    let params_sess = params.get("sessId").and_then(Value::as_str);
    let cfg = params.get("zrtc_config").map_or_else(
        || "absent".to_owned(),
        |c| value_shape(&Value::Object(maybe_json(Some(c)))),
    );
    format!(
        "keys {}; session {:?} chars, params.sessId {:?} chars, same {}; uidFrom {}, uidTo {}; zrtc_config {cfg}",
        value_shape(data),
        len(data.get("session")),
        len(params.get("sessId")),
        session.is_some() && session == params_sess,
        data.get("uidFrom").map_or("absent", kind_of),
        data.get("uidTo").map_or("absent", kind_of),
    )
}

/// The real [`SignalTransport`]: [`zalo_client::call::send_voice_call_signal`] with the session.
pub struct LiveSignals<T> {
    pub live: Arc<super::Live<T>>,
}

impl<T: zalo_client::Transport + 'static> SignalTransport for LiveSignals<T> {
    async fn send(&self, api_id: u32, params: String) -> Result<Value, String> {
        zalo_client::call::send_voice_call_signal(&self.live.api, &self.live.codec, api_id, &params)
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[path = "call_tests.rs"]
mod tests;
