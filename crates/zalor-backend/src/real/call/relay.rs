//! The media relay of a 1-1 call: packets, negotiation and timers.

use super::{
    AudioIo, CallDriver, CallKind, CallLink, CallUpdate, ClientEvent, Duration, FRAME_SAMPLES,
    Instant, KeyRequest, Link, Media, MediaCommand, MediaEvent, MissedTickBehavior, Output,
    RelayEvent, RelaySession, SenderConfig, Sig, Value, bind_udp, plan_from_zrtc_config,
    random_u32, start_audio, wall_ms,
};
use zalo_call_media::loudness::boost;

impl<A: AudioIo> CallDriver<A> {
    /// Runs the engine's and the relay's outputs until both are quiet.
    pub(super) fn pump(&mut self, now: Instant) {
        loop {
            let mut busy = false;
            while let Some(out) = self.engine.poll_output() {
                busy = true;
                match out {
                    Output::Signal(s) => {
                        if let Some(tx) = &self.signals {
                            let _ = tx.send(Sig::One(s));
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
                    self.route.sends_to(t.to);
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
            busy |= self.pump_group(now);
            if !busy {
                return;
            }
        }
    }

    pub(super) fn relay_event(&mut self, event: RelayEvent, now: Instant) {
        match event {
            RelayEvent::Prepared(relay) => {
                match &relay {
                    Some(r) => log::info!("call: relay {} chosen", r.server.rtp_addr),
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
            RelayEvent::VideoHeld(on) => {
                if let Some(v) = &mut self.video {
                    v.held = on;
                    if !on && let Some(u) = &v.uplink {
                        u.request_key();
                    }
                }
                if let Some(call_id) = self.current.as_ref().and_then(|c| c.call_id) {
                    self.emit(ClientEvent::CallUpdate(CallUpdate::VideoHeld {
                        call_id,
                        on,
                    }));
                }
            }
            RelayEvent::VideoRung(r) => {
                log::info!(
                    "call video: bandwidth estimate moves to {}x{} {} fps {} kb/s",
                    r.width,
                    r.height,
                    r.fps,
                    r.kbps
                );
                if let Some(v) = &mut self.video {
                    v.sender = SenderConfig {
                        width: r.width & !1,
                        height: r.height & !1,
                        fps: r.fps.max(1),
                        bitrate_bps: r.kbps.saturating_mul(1000),
                        key_interval: v.sender.key_interval,
                    };
                    if self.sharing.is_none()
                        && let Some(u) = &v.uplink
                    {
                        u.set_config(v.sender);
                    }
                }
            }
        }
    }

    /// [`MediaCommand::Negotiate`]: a relay session for the call and a UDP socket for it.
    pub(super) fn negotiate(&mut self, params: &zalo_call::call::MediaParams, now: Instant) {
        self.media = None;
        self.socket = None;
        self.ticker = None;
        self.muted = params.muted;
        self.held = false;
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
            "call {}: media session, {} relay(s), media uids {} -> {}",
            params.call_id,
            params.servers.len(),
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
            quality: zalo_call::quality::Monitor::default(),
            sampled_at: now,
            counted: (0, 0),
        });
    }

    pub(super) fn media_command(&mut self, command: MediaCommand, now: Instant) {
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
                        self.apm,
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
                self.desk.talking = false;
                let silent = self.silent();
                if let Some(a) = self.media.as_mut().and_then(|m| m.audio.as_mut()) {
                    a.sender.set_muted(silent);
                }
            }
            MediaCommand::Hold(held) => {
                self.held = held;
                let muted = self.muted;
                if let Some(m) = &mut self.media {
                    m.relay.set_held(held, now);
                    if let Some(a) = &mut m.audio {
                        a.sender.set_muted(muted || held);
                    }
                }
            }
            MediaCommand::Stop => {
                self.desk = super::desk::Desk::default();
                self.held = false;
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
    pub(super) fn link_tick(&mut self, now: Instant) {
        let held = self.held;
        let Some(m) = &mut self.media else { return };
        if now.saturating_duration_since(m.sampled_at) < Duration::from_secs(1) {
            return;
        }
        m.sampled_at = now;
        let mut sample = m.relay.link_sample(now);
        // A call that has been silent this long gives way to a new incoming one.
        self.engine
            .set_media_lost(!held && sample.silence.is_some_and(|d| d >= Duration::from_secs(20)));
        if let Some(a) = &mut m.audio
            && !held
        {
            // What their reports say of ours; without reports, what theirs lose on the way
            // (usually the same link).
            let s = a.receiver.stats();
            let incoming = a.follow.missing(s.played, s.fec + s.concealed);
            let ours = sample.reported_loss.map(|f| f32::from(f) / 256.0);
            if sample.silence.is_some_and(|d| d >= Duration::from_secs(4)) {
                a.follow.apply(1.0, &mut a.sender);
            } else if let Some(loss) = ours.or(incoming) {
                a.follow.apply(loss, &mut a.sender);
            }
        }
        // The numbers, for whoever asks to see them.
        let figures = m.audio.as_mut().map(|a| {
            let s = a.receiver.stats();
            let (lost, delay) = (s.fec + s.concealed, a.receiver.target_ms());
            let (played_before, lost_before) = std::mem::replace(&mut m.counted, (s.played, lost));
            let gone = lost.saturating_sub(lost_before);
            let all = gone + s.played.saturating_sub(played_before);
            zalor_model::CallFigures {
                lost_percent: u8::try_from(gone * 100 / all.max(1)).unwrap_or(100),
                delay_ms: u16::try_from(delay).unwrap_or(u16::MAX),
                video: self
                    .video
                    .as_ref()
                    .filter(|v| v.uplink.is_some() && !v.held)
                    .map(|v| {
                        let s = v.sender;
                        (s.width, s.height, s.fps, s.bitrate_bps / 1000)
                    }),
            }
        });
        if let Some(figures) = figures
            && let Some(call_id) = self.current.as_ref().and_then(|c| c.call_id)
        {
            self.emit(ClientEvent::CallUpdate(CallUpdate::Figures {
                call_id,
                figures,
            }));
        }
        let Some(m) = &mut self.media else { return };
        // On hold nothing is expected.
        if held {
            sample.silence = None;
        }
        let Some(link) = m.quality.sample(now, sample) else {
            return;
        };
        let link = match link {
            Link::Good => CallLink::Good,
            Link::PeerUnstable => CallLink::PeerUnstable,
            Link::OwnUnstable => CallLink::OwnUnstable,
            Link::Reconnecting => CallLink::Reconnecting,
        };
        if let Some(call_id) = self.current.as_ref().and_then(|c| c.call_id) {
            log::info!("call {call_id}: link {link:?}");
            self.emit(ClientEvent::CallUpdate(CallUpdate::Link { call_id, link }));
        }
    }

    /// Whether a device error of a running call is one to repair by opening the devices again.
    pub(super) fn repairs_audio(&mut self, error: &str, now: Instant) -> bool {
        let audio = match &mut self.media {
            Some(m) => m.audio.as_mut(),
            None => self
                .group_state
                .as_mut()
                .and_then(|g| g.audio.as_mut())
                .map(|g| &mut g.audio),
        };
        // Told once; a device opened again says it again.
        if error == crate::platform_media::MICROPHONE_DENIED {
            return audio.is_some_and(|a| a.devices.refuse_microphone());
        }
        if error == crate::platform_media::MICROPHONE_ALLOWED {
            if let Some(a) = audio {
                a.devices.allow_microphone();
                self.emit(ClientEvent::CallUpdate(CallUpdate::MicrophoneAllowed));
            }
            return true;
        }
        let opening = error.starts_with(super::audio::AUDIO_OPEN_FAILED);
        audio.is_some_and(|a| a.devices.failed(opening, now))
    }

    /// A new socket for the running call when the network under it changed.
    pub(super) fn follow_network(&mut self, now: Instant) {
        if self.socket.is_none() || !self.route.changed(now) {
            return;
        }
        match bind_udp() {
            Ok(s) => {
                log::info!("call: the network changed, sending from a new socket");
                self.socket = Some(s);
                if let Some(m) = &mut self.media {
                    m.relay.network_changed(now);
                }
                // A shared screen of a group call has a socket of its own.
                if let Some(share) = self
                    .group_state
                    .as_mut()
                    .and_then(|g| g.share_socket.as_mut())
                    && let Ok(fresh) = bind_udp()
                {
                    *share = fresh;
                }
                self.group.network_moved(now);
            }
            Err(e) => log::warn!("call: cannot open a UDP socket: {e}"),
        }
    }

    pub(super) fn boost_volume(&mut self) {
        let audio = match &mut self.media {
            Some(m) => m.audio.as_mut(),
            None => self
                .group_state
                .as_mut()
                .and_then(|g| g.audio.as_mut())
                .map(|g| &mut g.audio),
        };
        if let Some(a) = audio {
            a.boosted = true;
        }
    }

    /// Offers a louder speaker for the call that runs.
    pub(super) fn offer_volume(&self) {
        let group = self.group_state.as_ref().map(|g| g.call_id);
        let one = self.current.as_ref().and_then(|c| c.call_id);
        if let Some(call_id) = one.or(group) {
            self.emit(ClientEvent::CallUpdate(CallUpdate::Noisy { call_id }));
        }
    }

    pub(super) fn audio_tick(&mut self, now: Instant) {
        self.expire_talk(now);
        self.link_tick(now);
        self.follow_network(now);
        let Some(m) = &mut self.media else { return };
        let Some(a) = &mut m.audio else { return };
        let lost = a.follow_devices(now, &mut self.audio_io, &self.audio_errors_tx);
        if lost {
            self.lose_output();
        }
        let Some(m) = &mut self.media else { return };
        let Some(a) = &mut m.audio else { return };
        let muted = self.muted && !self.desk.talking && !self.held;
        let mut talked_muted = false;
        // At most a few frames per tick, so a stalled loop does not burst.
        let mut noisy = false;
        for _ in 0..3 {
            let Some(mut frame) = a.mic.pop_frame() else {
                break;
            };
            noisy |= a.noise.push(&frame);
            a.apm.capture(&mut frame);
            talked_muted |= muted && self.desk.heard_while_muted(&frame);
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
        let mut speaking = None;
        if a.speaker.len() < 5 * FRAME_SAMPLES {
            let mut far = a.receiver.pull();
            if self.held {
                far = [0; FRAME_SAMPLES];
            }
            speaking = self.desk.peer_frame(&far);
            if a.boosted {
                boost(&mut far);
            }
            self.desk.apply(0, &mut far);
            a.apm.render(&far);
            a.speaker.push(&far);
        }
        if noisy && !a.boosted {
            self.offer_volume();
        }
        if talked_muted {
            self.say_muted();
        }
        if let Some(on) = speaking
            && let Some(call_id) = self.current.as_ref().and_then(|c| c.call_id)
        {
            self.emit(ClientEvent::CallUpdate(CallUpdate::Speaking {
                call_id,
                uid: 0,
                on,
            }));
        }
    }
}
