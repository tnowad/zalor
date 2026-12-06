//! 1-1 voice calls: the `zalo_call` engine wired to the app (`docs/re/calls.md` §7).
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
use zalo_call::relay::{RelayConfig, RelayEvent, RelaySession};
use zalo_call::signal::{CallKind, OutgoingSignal, PeerEnd, PeerMedia, SignalCommand, VoipControl};
use zalo_call_media::codec::EncoderConfig;
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::{AudioReceiver, AudioSender, FRAME_SAMPLES, PcmQueue};
use zalor_model::{CallOutcome, CallPhase, ClientEvent, ConvId, UserId};
use zalor_ui::EventSink;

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
    },
    Answer,
    Decline,
    HangUp,
    Mute(bool),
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
            Ok(data) => log::info!(
                "call {}: {} answered (status {})",
                signal.call_id(),
                command.path(),
                data.get("status")
                    .map_or_else(|| "-".to_owned(), Value::to_string)
            ),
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
        }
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
            let step = tokio::select! {
                i = inputs.recv() => Step::Input(i),
                r = answers.recv() => Step::Response(r),
                d = recv_datagram(self.socket.as_ref(), &mut buf) => Step::Datagram(d),
                () = tick(self.ticker.as_mut()) => Step::Tick,
                () = sleep_until(deadline) => Step::Timer,
                e = self.audio_errors.recv() => Step::AudioError(e),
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
                Step::Response(None) | Step::AudioError(None) => {}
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
                    self.engine.on_control(control, wall_ms(), now);
                }
                Err(e) => log::warn!("call: cannot parse voip control {act}: {e}"),
            },
            CallInput::Dial { conv, peer } => {
                if self.engine.call_id().is_some() {
                    self.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer,
                        outgoing: true,
                        video: false,
                        outcome: CallOutcome::Failed("already in a call".into()),
                        duration_s: 0,
                        ts: super::map::now(),
                    });
                    return;
                }
                let call_id = call_id_from_random(random_u32());
                self.muted = false;
                let target = Peer {
                    id: peer.to_string(),
                    name: String::new(),
                };
                if let Err(e) = self.engine.dial(target, CallKind::Voice, call_id, now) {
                    log::warn!("call: cannot dial: {e}");
                    return;
                }
                log::info!("call {call_id}: dialling {peer}");
                self.current = Some(Current {
                    call_id: Some(call_id),
                    conv: conv.clone(),
                    peer: peer.clone(),
                    video: false,
                    connected: false,
                });
                self.emit(ClientEvent::CallStarted {
                    call_id,
                    conv,
                    peer,
                    video: false,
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
            RelayEvent::Media(e) => {
                log::info!("call: media event {e:?}");
                self.engine.on_media_event(e, now);
            }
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
                        "call: media stopped: tx {} rx {} rx_bad {}; jitter {jitter:?}",
                        s.tx,
                        s.rx,
                        s.rx_bad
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
                if let PeerMedia::Mic { muted } = change {
                    self.emit(ClientEvent::CallPeerMuted { call_id, muted });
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
