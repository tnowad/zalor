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

use super::call;
pub(in crate::real) use audio::*;
pub(in crate::real) use signal::*;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;
use std::panic::AssertUnwindSafe;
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
use zalo_call::group_call::{GroupCallConfig, GroupCallEngine};
use zalo_call::quality::Link;
use zalo_call::relay::{KeyRequest, RelayConfig, RelayEvent, RelaySession};
use zalo_call::signal::{CallKind, PeerEnd, PeerMedia, VoipControl};
use zalo_call::video::{VideoPlan, plan_from_zrtc_config};
use zalo_call_media::codec::EncoderConfig;
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::loudness::NoiseWatch;
use zalo_call_media::video::EncodedFrame;
use zalo_call_media::video::pipeline::SenderConfig;
use zalo_call_media::{
    ApmConfig, AudioProcessor, AudioReceiver, AudioSender, FRAME_SAMPLES, PcmQueue,
};
use zalor_model::{
    CallLink, CallOutcome, CallPhase, CallProblem, CallUpdate, ClientEvent, ConvId, ScreenSource,
    UserId, VideoFeed, VideoSource,
};
use zalor_ui::EventSink;

use crate::video::{CameraIo, Downlink, PatternCamera, ScreenCamera, Uplink, screen_config};

mod audio;
mod camera;
mod desk;
mod group;
pub(super) mod group_cards;
mod input;
#[cfg_attr(
    not(all(feature = "call-audio", target_os = "linux")),
    allow(dead_code)
)]
mod output_watch;
mod relay;
mod route;
mod signal;
pub use group::{GroupInput, prepare_group_dial};
use group::{GroupShare, GroupState, Sig, SigCmd};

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
    /// Hold or resume the 1-1 call.
    Hold(bool),
    /// Our camera on or off (video calls; before answering, it answers without the camera).
    /// Play the running call louder.
    BoostVolume,
    /// The settings' camera check.
    TestCamera(bool),
    /// As the bandwidth estimate would.
    #[cfg(test)]
    HoldVideo(bool),
    Camera(bool),
    /// Group calls: dial or join.
    Group(GroupInput),
    /// Share a screen or window in place of the camera (`None`: stop).
    ShareScreen(Option<ScreenSource>),
    /// Play nobody here.
    Deafen(bool),
    /// Play one person (media UID, 0 in a 1-1 call) at this percent.
    Volume {
        uid: u32,
        percent: u16,
    },
    /// Push to talk: our voice goes out although muted.
    Talk(bool),
    /// Black instead of the shared screen.
    ResumeSound,
    PauseShare(bool),
    /// How wide the group members' tiles are drawn, by media UID.
    TileWidths(Vec<(u32, u32)>),
}

/// Sends one signal: `api_id` is `SignalCommand::api_id`, `params` the plaintext JSON of
/// `OutgoingSignal::http_params`. Returns the decrypted `data` of the answer.
pub trait SignalTransport: Send + Sync + 'static {
    fn send(
        &self,
        api_id: u32,
        params: String,
    ) -> impl Future<Output = Result<Value, String>> + Send;
}

/// The audio of a running call.
struct Audio {
    sender: AudioSender,
    receiver: AudioReceiver,
    mic: PcmQueue,
    speaker: PcmQueue,
    _device: Box<dyn AudioGuard>,
    /// The desktop's side of the call (sleep inhibit, paused players), released with the audio.
    _desktop: Option<crate::call_media::CallMedia>,
    encode_errors: u64,
    /// Echo cancellation, noise suppression and gain control of the microphone; the speaker's
    /// frames are its echo reference.
    apm: AudioProcessor,
    devices: audio::Devices,
    noise: NoiseWatch,
    /// The user turned the volume up.
    boosted: bool,
    /// Bitrate and FEC following the loss.
    follow: audio::Follow,
}

/// The relay session (its socket is [`CallDriver::socket`]).
struct Media {
    relay: RelaySession,
    /// `zrtc_config.minAudioDelayMs`, for the jitter buffer.
    min_delay: Option<Duration>,
    audio: Option<Audio>,
    /// The connection notices, sampled once a second.
    quality: zalo_call::quality::Monitor,
    sampled_at: Instant,
    /// Frames played and lost at the last look, for the figures.
    counted: (u64, u64),
}

/// The video of a running video call.
struct Video {
    /// The peer's pictures (decode thread).
    downlink: Option<Downlink>,
    /// Our camera, while on.
    uplink: Option<Uplink>,
    frames_tx: UnboundedSender<EncodedFrame>,
    frames_rx: UnboundedReceiver<EncodedFrame>,
    /// Our shared screen in a group call: its frames go to the share peer (or, when 12044 gave
    /// none, to the camera stream), never through `frames_rx`.
    screen: Option<Uplink>,
    screen_tx: UnboundedSender<EncodedFrame>,
    screen_rx: UnboundedReceiver<EncodedFrame>,
    want_key_rx: UnboundedReceiver<()>,
    /// How to encode (the start rung of the call's ladder).
    sender: SenderConfig,
    /// Frames handed to the relay, packets out, for the stats line.
    sent_frames: u64,
    /// The bandwidth estimate stopped our video.
    held: bool,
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
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct CallDriver<A> {
    engine: CallEngine,
    imei: String,
    events: EventSink,
    conv_for: ConvFor,
    relay_config: RelayConfig,
    audio_io: A,
    media: Option<Media>,
    socket: Option<UdpSocket>,
    /// Which way `socket` sends, to notice a network change.
    route: route::Route,
    /// The 20 ms audio clock, while audio runs.
    ticker: Option<Interval>,
    muted: bool,
    desk: desk::Desk,
    /// Either side holds the call.
    held: bool,
    current: Option<Current>,
    signals: Option<UnboundedSender<Sig>>,
    audio_errors_tx: UnboundedSender<String>,
    audio_errors: UnboundedReceiver<String>,
    feed: VideoFeed,
    camera_io: Box<dyn CameraIo>,
    /// Our camera, as the user wants it (video calls).
    camera_on: bool,
    /// The camera runs for the settings' check, not for a call.
    testing_camera: bool,
    /// The video plan of the negotiated call (video calls).
    video_plan: Option<VideoPlan>,
    video: Option<Video>,
    video_errors_tx: UnboundedSender<String>,
    video_errors: UnboundedReceiver<String>,
    /// Group calls (`docs/re/calls.md` §10).
    group: GroupCallEngine,
    group_state: Option<GroupState>,
    group_key_tx: UnboundedSender<u32>,
    group_key_rx: UnboundedReceiver<u32>,
    /// What we share in place of the camera.
    sharing: Option<ScreenSource>,
    /// Echo cancellation, noise suppression and gain control of the microphone.
    apm: ApmConfig,
    /// Opens a screen share source ([`ScreenCamera`]; tests use a pattern).
    screen_io: ScreenIo,
}

/// Opens what [`CallInput::ShareScreen`] names.
pub type ScreenIo = fn(ScreenSource) -> Box<dyn CameraIo>;

fn system_screen(source: ScreenSource) -> Box<dyn CameraIo> {
    Box::new(ScreenCamera { source })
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
    Response(Option<(SigCmd, Result<Value, String>)>),
    Datagram(std::io::Result<(usize, SocketAddr)>),
    Tick,
    Timer,
    AudioError(Option<String>),
    VideoError(Option<String>),
    /// An encoded frame of our camera.
    Encoded(EncodedFrame),
    /// An encoded frame of our shared screen (group calls).
    Screen(EncodedFrame),
    /// A datagram for the screen share peer.
    ShareDatagram(std::io::Result<(usize, SocketAddr)>),
    /// The decoder wants a key frame from the peer.
    PeerKey,
    /// A group member's decoder wants a key frame.
    MemberKey(u32),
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

/// Runs a parse of what a peer or the server sent: a panic (an overflow is one) costs that
/// packet or answer, not the task every call runs on.
fn guarded(parse: impl FnOnce()) {
    if zalo_redact::catching(AssertUnwindSafe(parse)).is_err() {
        log::warn!("call: a packet or answer could not be read");
    }
}

impl<A: AudioIo> CallDriver<A> {
    /// A datagram of the call's socket.
    fn datagram(&mut self, from: SocketAddr, data: &[u8], now: Instant) {
        guarded(|| {
            if !self.group_datagram(from, data, now)
                && let Some(m) = &mut self.media
            {
                m.relay.handle_datagram(from, data, now);
            }
        });
    }

    pub fn new(imei: String, events: EventSink, conv_for: ConvFor, audio_io: A) -> Self {
        let (audio_errors_tx, audio_errors) = mpsc::unbounded_channel();
        let (video_errors_tx, video_errors) = mpsc::unbounded_channel();
        let (group_key_tx, group_key_rx) = group::key_channel();
        Self {
            engine: CallEngine::new(CallConfig::default()),
            imei,
            events,
            conv_for,
            relay_config: RelayConfig::default(),
            audio_io,
            media: None,
            socket: None,
            route: route::Route::default(),
            ticker: None,
            muted: false,
            desk: desk::Desk::default(),
            held: false,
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
            testing_camera: false,
            video_plan: None,
            video: None,
            video_errors_tx,
            video_errors,
            group: GroupCallEngine::new(GroupCallConfig::default()),
            group_state: None,
            group_key_tx,
            group_key_rx,
            sharing: None,
            apm: ApmConfig::default(),
            screen_io: system_screen,
        }
    }

    /// How screen share sources are opened.
    #[must_use]
    #[cfg_attr(not(test), allow(dead_code))] // tests put a pattern in
    pub fn with_screen(mut self, screen_io: ScreenIo) -> Self {
        self.screen_io = screen_io;
        self
    }

    /// How the microphone is cleaned up (all on by default).
    #[must_use]
    #[cfg_attr(not(test), allow(dead_code))] // tests turn it off
    pub fn with_audio_processing(mut self, apm: ApmConfig) -> Self {
        self.apm = apm;
        self
    }

    /// Where video pictures go, and which camera to open.
    #[must_use]
    pub fn with_video(mut self, feed: VideoFeed, camera: impl CameraIo) -> Self {
        self.feed = feed;
        self.camera_io = Box::new(camera);
        self
    }

    /// Runs until `inputs` closes (sign-out or shutdown), hanging up a running call first.
    #[allow(clippy::too_many_lines)] // one select arm per source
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
        let mut share_buf = vec![0u8; 2048];
        loop {
            let deadline = self.deadline();
            let (frames_rx, want_key_rx, screen_rx) = match self.video.as_mut() {
                Some(v) => (
                    Some(&mut v.frames_rx),
                    Some(&mut v.want_key_rx),
                    Some(&mut v.screen_rx),
                ),
                None => (None, None, None),
            };
            let share_socket = self
                .group_state
                .as_ref()
                .and_then(|g| g.share_socket.as_ref());
            let step = tokio::select! {
                i = inputs.recv() => Step::Input(i),
                r = answers.recv() => Step::Response(r),
                d = recv_datagram(self.socket.as_ref(), &mut buf) => Step::Datagram(d),
                () = tick(self.ticker.as_mut()) => Step::Tick,
                () = sleep_until(deadline) => Step::Timer,
                e = self.audio_errors.recv() => Step::AudioError(e),
                e = self.video_errors.recv() => Step::VideoError(e),
                Some(f) = recv_opt(frames_rx) => Step::Encoded(f),
                Some(f) = recv_opt(screen_rx) => Step::Screen(f),
                d = recv_datagram(share_socket, &mut share_buf) => Step::ShareDatagram(d),
                Some(()) = recv_opt(want_key_rx) => Step::PeerKey,
                Some(uid) = self.group_key_rx.recv() => Step::MemberKey(uid),
            };
            let now = Instant::now();
            self.sync_stats();
            match step {
                Step::Input(Some(input)) => self.input(input, now),
                Step::Input(None) => break,
                Step::Response(Some((command, result))) => {
                    let data = result.unwrap_or_else(|e| json!({"status": -1, "msg": e}));
                    match command {
                        SigCmd::One(c) => guarded(|| self.engine.on_response(c, &data, now)),
                        SigCmd::Group(c) => guarded(|| self.group.on_response(c, &data, now)),
                    }
                }
                Step::Datagram(Ok((n, from))) => {
                    self.datagram(from, &buf[..n], now);
                }
                Step::Datagram(Err(e)) => {
                    // ICMP unreachable shows up here on some systems; keep going.
                    log::debug!("call: UDP receive error: {e}");
                }
                Step::Tick if self.group_state.is_some() => self.group_audio_tick(now),
                Step::Tick => self.audio_tick(now),
                Step::Timer => {
                    self.group_timeout(now);
                    self.engine.handle_timeout(now);
                    if let Some(m) = &mut self.media {
                        m.relay.handle_timeout(now);
                    }
                }
                Step::AudioError(Some(e)) => {
                    log::warn!("call audio: {e}");
                    if e == crate::platform_media::OUTPUT_LOST {
                        // Android saw the headset go and there is no earpiece to move to.
                        self.lose_output();
                        continue;
                    }
                    if e.contains(crate::platform_media::OUTPUT_MOVED) {
                        self.output_moved();
                        continue;
                    }
                    if self.repairs_audio(&e, now) {
                        continue;
                    }
                    match audio_problem(&e) {
                        Some(problem) => self.problem(problem, false),
                        None => self.emit(ClientEvent::Error {
                            message: zalor_ui::i18n::tf("err.call_audio", &[("e", &e.clone())]),
                        }),
                    }
                }
                Step::VideoError(Some(e)) => {
                    log::warn!("call video: {e}");
                    if e == crate::platform_media::CAMERA_DENIED {
                        self.problem(CallProblem::CameraDenied, false);
                    } else if e.starts_with(CAMERA_OPEN_FAILED) {
                        // Listing the cameras tells "none" from "busy".
                        let problem = if zalor_audio::devices::cameras().is_empty() {
                            CallProblem::NoCamera
                        } else {
                            CallProblem::DeviceFailed
                        };
                        self.problem(problem, false);
                    } else if e.starts_with(crate::video::CAMERA_STOPPED) {
                        self.lose_camera();
                    } else {
                        self.emit(ClientEvent::Error {
                            message: zalor_ui::i18n::tf("err.call_video", &[("e", &e.clone())]),
                        });
                    }
                }
                Step::Encoded(frame) => self.send_video(&frame, now),
                Step::Screen(frame) => self.group_send_screen(&frame, now),
                Step::ShareDatagram(Ok((n, from))) => {
                    let data = &share_buf[..n];
                    guarded(|| self.group_share_datagram(from, data, now));
                }
                Step::ShareDatagram(Err(e)) => log::debug!("call: share UDP receive error: {e}"),
                Step::MemberKey(uid) => self.group_member_key(uid, now),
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
            self.end_test_for_call();
        }
        // Signed out or quitting: end the call properly, then let the last signals go.
        if self.engine.call_id().is_some() || self.group.is_active() {
            let now = Instant::now();
            self.sync_stats();
            let _ = self.engine.hangup(now);
            let _ = self.group.hangup(now);
            self.pump(now);
        }
        self.signals = None;
        let _ = tokio::time::timeout(Duration::from_secs(3), worker).await;
    }

    fn output_moved(&mut self) {
        let one = self.media.as_mut().and_then(|m| m.audio.as_mut());
        let group = self
            .group_state
            .as_mut()
            .and_then(|g| g.audio.as_mut())
            .map(|a| &mut a.audio);
        if let Some(a) = one.or(group) {
            a.devices.output_moved();
            self.desk.output_moving = a.devices.moving;
        }
    }

    fn emit(&self, event: ClientEvent) {
        if !self.events.send(event) {
            log::debug!("the model is gone; dropping a call event");
        }
    }

    fn problem(&self, problem: CallProblem, refused: bool) {
        self.emit(ClientEvent::CallUpdate(CallUpdate::Problem {
            problem,
            refused,
        }));
    }

    /// Refuses a call we are about to place when the microphone or speaker is missing.
    pub(super) fn refuse_for_missing_device(&self) -> bool {
        let Some(problem) = self.audio_io.missing() else {
            return false;
        };
        log::info!("call: not placed, {problem:?}");
        self.problem(problem, true);
        true
    }

    fn deadline(&self) -> Option<Instant> {
        let relay = self.media.as_ref().and_then(|m| m.relay.poll_timeout());
        [self.engine.poll_timeout(), relay, self.group_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    fn sync_stats(&mut self) {
        self.group_stats();
        if let Some(m) = &self.media {
            let s = m.relay.stats();
            self.engine.set_media_stats(s.rx, s.tx);
        }
    }
}

fn bind_udp() -> std::io::Result<UdpSocket> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0")?;
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s)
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
        EndReason::NoServer => {
            CallOutcome::Failed(zalor_ui::i18n::t("err.no_call_relay").to_owned())
        }
        EndReason::ServerEnded => {
            CallOutcome::Failed(zalor_ui::i18n::t("err.relay_ended").to_owned())
        }
        EndReason::MediaTimeout => {
            CallOutcome::Failed(zalor_ui::i18n::t("err.no_call_audio").to_owned())
        }
        EndReason::MediaFailed(why) => CallOutcome::Failed(why.clone()),
    }
}

#[cfg(test)]
mod tests;

/// Settings > Calls: "Do not receive call on this device when there is no microphone (speaker)
/// detected". Without the real audio stack nothing can be detected, so nothing is blocked.
fn missing_device_blocks_calls() -> bool {
    #[cfg(feature = "call-audio")]
    {
        let d = zalor_audio::devices::current();
        (d.block_without_mic && zalor_audio::input_devices().is_empty())
            || (d.block_without_speaker && zalor_audio::devices::output_devices().is_empty())
    }
    #[cfg(not(feature = "call-audio"))]
    {
        false
    }
}
