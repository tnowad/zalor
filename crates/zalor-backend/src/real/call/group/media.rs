//! The media of a group call: negotiation and streams.

use super::{
    AudioIo, AudioReceiver, CallDriver, CallUpdate, ClientEvent, Downlink, Duration, GroupAudio,
    GroupMediaCommand, GroupMediaConfig, GroupMediaEvent, GroupMediaParams, GroupSession,
    GroupShare, GroupState, HashMap, Instant, JitterConfig, SenderConfig, Value, VideoSource,
    bind_udp, random_u32, start_audio, wall_ms,
};

impl<A: AudioIo> CallDriver<A> {
    pub(super) fn group_media_command(&mut self, command: GroupMediaCommand, now: Instant) {
        match command {
            GroupMediaCommand::Negotiate(params) => self.group_negotiate(&params, now),
            GroupMediaCommand::Prepare => {
                if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
                    s.prepare(now);
                }
            }
            GroupMediaCommand::Start => self.group_start(now),
            GroupMediaCommand::Mute(m) => {
                self.muted = m;
                self.desk.talking = false;
                if let Some(a) = self.group_state.as_mut().and_then(|g| g.audio.as_mut()) {
                    a.audio.sender.set_muted(m);
                }
            }
            GroupMediaCommand::Camera(on) => {
                let sharing = self.screen_on_camera();
                if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
                    s.set_camera(on || sharing);
                }
            }
            GroupMediaCommand::ShareStart { share_screen_id } => {
                self.group_share_open(share_screen_id, now);
            }
            GroupMediaCommand::ShareStop => self.group_share_close(),
            GroupMediaCommand::Stop => self.group_stop(),
        }
    }

    pub(super) fn group_negotiate(&mut self, params: &GroupMediaParams, now: Instant) {
        self.ticker = None;
        self.socket = None;
        let seq = random_u32() as u16;
        let ts = random_u32();
        let session = match GroupSession::new(params, GroupMediaConfig::default(), seq, ts) {
            Ok(s) => s,
            Err(e) => {
                log::warn!(
                    "call {}: cannot set up the group media: {e}",
                    params.call_id
                );
                self.group.on_prepared(None, now);
                return;
            }
        };
        let socket = match bind_udp() {
            Ok(s) => s,
            Err(e) => {
                log::warn!("call: cannot open a UDP socket: {e}");
                self.group.on_prepared(None, now);
                return;
            }
        };
        let mut session = session;
        #[allow(clippy::cast_precision_loss)] // milliseconds since 1970 fit in 52 bits
        session.set_wall_clock(now, wall_ms() as f64);
        log::info!(
            "call {}: group media, {} SFU(s), uid {}, host {}, {}, layers {:?}",
            params.call_id,
            params.setting.servers.len(),
            params.local_uid,
            params.host,
            if session.is_plain() {
                "plain RTP (no srtpKey)"
            } else {
                "SRTP (srtpKey)"
            },
            session.video_plan().map(|p| p
                .rows
                .iter()
                .map(|r| format!("{}x{}@{}/{}k", r.width, r.height, r.fps, r.kbps))
                .collect::<Vec<_>>())
        );
        let max_share = params
            .setting
            .zrtc_config
            .get("maxShrScreenBr")
            .and_then(Value::as_u64)
            .and_then(|k| u32::try_from(k).ok());
        self.socket = Some(socket);
        if let Some(g) = &mut self.group_state {
            g.call_id = params.call_id;
            g.session = Some(session);
            g.max_share_kbps = max_share;
        }
    }

    pub(super) fn group_start(&mut self, now: Instant) {
        self.group.set_join_time(wall_ms());
        let muted = self.muted;
        let camera_on = self.camera_on;
        let Some(g) = &mut self.group_state else {
            return;
        };
        let Some(s) = &mut g.session else { return };
        s.start(now);
        s.set_camera(camera_on);
        if let Some(view) = &g.view {
            s.set_view(view, now);
        }
        let plan = s.video_plan().cloned();
        g.connected = true;
        if g.audio.is_none() {
            match start_audio(
                self.apm,
                None,
                muted,
                &mut self.audio_io,
                &self.audio_errors_tx,
            ) {
                Ok(audio) => {
                    let jitter = JitterConfig::default();
                    g.audio = Some(GroupAudio {
                        audio,
                        members: HashMap::new(),
                        jitter,
                        silenced: Vec::new(),
                    });
                    let mut ticker = tokio::time::interval(Duration::from_millis(20));
                    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    self.ticker = Some(ticker);
                }
                Err(e) => {
                    log::warn!("call: cannot start the group audio: {e}");
                    self.group.on_media_failed(e, now);
                    return;
                }
            }
        }
        // Our camera: the layer the SFU table names (or the default profile).
        let cfg = plan.map_or_else(SenderConfig::default, |p| {
            let r = p.encode();
            SenderConfig {
                width: r.width & !1,
                height: r.height & !1,
                fps: r.fps.max(1),
                bitrate_bps: r.kbps.saturating_mul(1000),
                key_interval: p.key_interval,
            }
        });
        if g.video {
            self.ensure_video(cfg);
        }
    }

    pub(super) fn group_stop(&mut self) {
        self.desk = super::super::desk::Desk::default();
        self.ticker = None;
        let socket = self.socket.take();
        if let Some(mut g) = self.group_state.take() {
            if let Some(mut s) = g.session.take() {
                let st = s.stats();
                s.stop();
                while let Some(t) = s.poll_transmit() {
                    if let Some(socket) = &socket {
                        let _ = socket.try_send_to(&t.data, t.to);
                    }
                }
                log::info!(
                    "call: group media stopped: tx {} rx {} rx_bad {}; video tx {} rx {}; {} member(s) heard",
                    st.tx,
                    st.rx,
                    st.rx_bad,
                    st.video_tx,
                    st.video_rx,
                    st.members_heard
                );
            }
            g.downlinks.clear();
            if let GroupShare::Peer(mut s) = std::mem::replace(&mut g.share, GroupShare::Off) {
                s.stop();
                while let Some(t) = s.poll_transmit() {
                    if let Some(socket) = &g.share_socket {
                        let _ = socket.try_send_to(&t.data, t.to);
                    }
                }
            }
            // Keep the display data until the end event.
            self.group_state = Some(GroupState {
                session: None,
                audio: None,
                connected: g.connected,
                share_socket: None,
                ..g
            });
        }
        self.stop_video();
    }

    pub(super) fn group_media_event(&mut self, event: GroupMediaEvent, now: Instant) {
        match event {
            GroupMediaEvent::Prepared(server) => {
                match &server {
                    Some(s) => log::info!("call: SFU {} accepted", s.rtp_addr),
                    None => log::warn!("call: no SFU accepted the group InitZRTP"),
                }
                self.group.on_prepared(server, now);
            }
            GroupMediaEvent::Audio {
                ssrc,
                index,
                payload,
            } => {
                self.group.note_media(now);
                if let Some(a) = self.group_state.as_mut().and_then(|g| g.audio.as_mut()) {
                    let jitter = a.jitter;
                    let r = a.members.entry(ssrc).or_insert_with(|| {
                        AudioReceiver::new(jitter).expect("the Opus decoder starts")
                    });
                    r.push(index, payload, now);
                }
            }
            GroupMediaEvent::Video(p) => {
                self.group.note_media(now);
                let feed = self.feed.clone();
                let key_tx = self.group_key_tx.clone();
                if let Some(g) = &mut self.group_state
                    && g.decodes(p.ssrc)
                {
                    let uid = p.ssrc;
                    let d = g.downlinks.entry(uid).or_insert_with(|| {
                        log::info!("call video: first video of member {uid}");
                        Downlink::start_for(
                            feed,
                            VideoSource::Member(uid),
                            true,
                            Box::new(move || {
                                let _ = key_tx.send(uid);
                            }),
                        )
                        .expect("the decode thread starts")
                    });
                    d.push(p);
                }
            }
            GroupMediaEvent::MemberAudio(uid) => {
                log::info!("call: first audio of member {uid}");
                self.group.on_member_audio(uid, now);
            }
            GroupMediaEvent::Speaking { uid, on } => {
                if let Some(g) = &self.group_state {
                    self.emit(ClientEvent::CallUpdate(CallUpdate::Speaking {
                        call_id: g.call_id,
                        uid,
                        on,
                    }));
                }
            }
            GroupMediaEvent::Roster(uids) => {
                log::info!("call: room {uids:?}");
                self.group.on_roster(&uids, now);
            }
            GroupMediaEvent::MemberLeft(uid) => {
                log::info!("call: member {uid} left");
                if let Some(g) = &mut self.group_state {
                    g.downlinks.remove(&uid);
                    if let Some(a) = &mut g.audio {
                        a.members.remove(&uid);
                    }
                }
                self.feed.clear(VideoSource::Member(uid));
                self.group.on_member_left(uid, now);
            }
            GroupMediaEvent::Removed { kicked } => {
                log::info!("call: removed from the room (kicked {kicked})");
                self.group.on_removed(kicked, now);
            }
            GroupMediaEvent::KeyFrameRequest => {
                // The screen is what the camera stream carries while it replaces the camera.
                let on_camera = self.screen_on_camera();
                if let Some(v) = &self.video
                    && let Some(u) = if on_camera {
                        v.screen.as_ref()
                    } else {
                        v.uplink.as_ref()
                    }
                {
                    u.request_key();
                }
            }
        }
    }
}
