//! Group calls in the call task (`docs/re/calls.md` §10): the `GroupCallEngine` and, while a
//! group call runs, a [`GroupSession`] on the call socket, one jitter buffer and decoder per
//! member (mixed to the speaker) and one decode thread per member's camera.
//!
//! The 1-1 engine and the group engine share the task, the socket slot, the audio clock and the
//! camera; at most one of them has a call.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use zalo_call::group::{GroupCommand, GroupControl, GroupInfo, GroupSignal};
use zalo_call::group_call::{
    GroupCard, GroupEndReason, GroupEvent, GroupMediaCommand, GroupMediaParams, GroupOutput,
    GroupPhase, Invitee, Member, MemberState,
};
use zalo_call::group_media::{GroupMediaConfig, GroupMediaEvent, GroupSession, pcm_level};
use zalo_call::group_share::{ShareEvent, ShareSession};
use zalo_call::signal::{CallKind, OutgoingSignal, SignalCommand};
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::video::EncodedFrame;
use zalo_call_media::video::pipeline::SenderConfig;
use zalo_call_media::{AudioReceiver, FRAME_SAMPLES, Frame};
use zalor_model::{
    CallMember, CallMemberState, CallOutcome, CallPhase, CallUpdate, ClientEvent, ConvId,
    OngoingGroupCall, ScreenSource, UserId, VideoSource,
};

use super::{AudioIo, CallDriver, bind_udp, random_u32, start_audio, wall_ms};
use crate::video::{Downlink, Uplink, screen_config};

/// A signal of either family, for the one signal worker.
#[derive(Debug, Clone)]
pub enum Sig {
    One(OutgoingSignal),
    Group(GroupSignal),
}

/// The command a signal answer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigCmd {
    One(SignalCommand),
    Group(GroupCommand),
}

impl Sig {
    pub fn command(&self) -> SigCmd {
        match self {
            Self::One(s) => SigCmd::One(s.command()),
            Self::Group(s) => SigCmd::Group(s.command()),
        }
    }

    pub fn call_id(&self) -> u32 {
        match self {
            Self::One(s) => s.call_id(),
            Self::Group(s) => s.call_id(),
        }
    }

    pub fn params(&self, imei: &str) -> String {
        match self {
            Self::One(s) => s.http_params(imei),
            Self::Group(s) => s.http_params(),
        }
    }
}

impl SigCmd {
    pub fn api_id(self) -> u32 {
        match self {
            Self::One(c) => c.api_id(),
            Self::Group(c) => c.api_id(),
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::One(c) => c.path(),
            Self::Group(c) => c.path(),
        }
    }

    pub fn code(self) -> u16 {
        match self {
            Self::One(c) => c.code(),
            Self::Group(c) => c.code(),
        }
    }
}

/// What the backend hands the call task for group calls.
#[derive(Debug)]
pub enum GroupInput {
    /// Call the group `conv`: ring `invitees`.
    Dial {
        conv: ConvId,
        info: GroupInfo,
        invitees: Vec<Invitee>,
        video: bool,
    },
    /// Join a group call that rang here earlier, or one known from its chat card.
    Join { call_id: u32, video: bool },
    /// Stop (or resume) playing one member.
    Silence { uid: u32, on: bool },
    /// A group's chat says a call is going on.
    Card(GroupCard),
    /// A group's chat says a call is over.
    CardEnded { call_id: u32 },
    /// Ring more members into the running call.
    Invite { invitees: Vec<UserId> },
}

/// The audio of a group call: our microphone out, every member's stream in, mixed.
pub(super) struct GroupAudio {
    pub(super) audio: super::Audio,
    /// One jitter buffer and decoder per member (by SSRC = UID).
    members: HashMap<u32, AudioReceiver>,
    jitter: JitterConfig,
    /// Members not played here.
    silenced: Vec<u32>,
}

impl GroupAudio {
    /// Mixes one 20 ms frame of every member.
    fn mix(&mut self) -> Frame {
        let mut acc = [0i32; FRAME_SAMPLES];
        for (uid, r) in &mut self.members {
            let f = r.pull();
            if self.silenced.contains(uid) {
                continue;
            }
            for (a, s) in acc.iter_mut().zip(f.iter()) {
                *a += i32::from(*s);
            }
        }
        let mut out = [0i16; FRAME_SAMPLES];
        for (o, a) in out.iter_mut().zip(acc) {
            *o = a.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        }
        out
    }
}

/// How our screen share goes out in a group call (`docs/re/calls.md` §10.5 "Screen").
#[allow(clippy::large_enum_variant)] // one value per call
pub(super) enum GroupShare {
    Off,
    /// 12044 is sent, its answer is pending. The screen is already previewed; its frames wait.
    Requesting,
    /// 12044 named a share UID: the screen goes out on a peer of its own.
    Peer(ShareSession),
    /// Fallback (12044 failed, no `shareScreenId`, or the SFU refused the share peer): the
    /// screen replaces our camera on our own stream, as 1-1 calls do.
    OnCamera,
}

/// The running group call's media and display data.
pub(super) struct GroupState {
    pub(super) call_id: u32,
    pub(super) conv: ConvId,
    pub(super) video: bool,
    pub(super) connected: bool,
    pub(super) session: Option<GroupSession>,
    pub(super) audio: Option<GroupAudio>,
    /// One decode thread per member's camera.
    downlinks: HashMap<u32, Downlink>,
    /// Zalo ids we invited, by member UID once known.
    users: HashMap<u32, UserId>,
    max_share_kbps: Option<u32>,
    pub(super) share: GroupShare,
    /// The socket of the share peer.
    pub(super) share_socket: Option<tokio::net::UdpSocket>,
}

impl GroupState {
    fn new(call_id: u32, conv: ConvId, video: bool) -> Self {
        Self {
            call_id,
            conv,
            video,
            connected: false,
            session: None,
            audio: None,
            downlinks: HashMap::new(),
            users: HashMap::new(),
            max_share_kbps: None,
            share: GroupShare::Off,
            share_socket: None,
        }
    }

    pub(super) fn share_kbps(&self) -> Option<u32> {
        self.max_share_kbps
    }
}

/// The model's member for the engine's.
fn to_model(m: &Member, users: &HashMap<u32, UserId>) -> CallMember {
    let uid = m.uid.unwrap_or(0);
    CallMember {
        uid,
        user: m
            .zalo_id
            .as_ref()
            .map(|z| UserId::new(z.as_str()))
            .or_else(|| users.get(&uid).cloned()),
        name: m.name.clone(),
        avatar_url: (!m.avatar.is_empty()).then(|| m.avatar.clone()),
        state: match m.state {
            MemberState::Calling => CallMemberState::Calling,
            MemberState::Ringing => CallMemberState::Ringing,
            MemberState::InCall => CallMemberState::InCall,
            MemberState::Left => CallMemberState::Left,
        },
        muted: m.muted,
        camera_on: m.camera_on,
        speaking: false,
    }
}

/// The group conversation of a `groupId`.
pub(super) fn group_conv(group_id: &str) -> ConvId {
    super::super::map::conv_id(zalo_realtime::ThreadKind::Group, group_id)
}

fn outcome(reason: &GroupEndReason, outgoing: bool, connected: bool) -> CallOutcome {
    if connected {
        return match reason {
            GroupEndReason::MediaFailed(why) => CallOutcome::Failed(why.clone()),
            _ => CallOutcome::Completed,
        };
    }
    match reason {
        GroupEndReason::Local if outgoing => CallOutcome::Cancelled,
        GroupEndReason::Local | GroupEndReason::Declined => CallOutcome::Declined,
        GroupEndReason::NoAnswer => CallOutcome::NoAnswer,
        GroupEndReason::Missed | GroupEndReason::HandledElsewhere => CallOutcome::Missed,
        GroupEndReason::RequestFailed { status, msg } => CallOutcome::Failed(format!(
            "the server refused the group call ({status} {msg})"
        )),
        GroupEndReason::NoServer => CallOutcome::Failed("no call server answered".into()),
        GroupEndReason::Removed { kicked: true } => {
            CallOutcome::Failed("removed by the host".into())
        }
        GroupEndReason::Removed { kicked: false } | GroupEndReason::Alone => CallOutcome::Completed,
        GroupEndReason::PingFailed => CallOutcome::Failed("the call was lost".into()),
        GroupEndReason::MediaFailed(why) => CallOutcome::Failed(why.clone()),
    }
}

impl<A: AudioIo> CallDriver<A> {
    /// Stops (or resumes) playing one member here; the others still hear them.
    fn silence_member(&mut self, uid: u32, on: bool) {
        let Some(audio) = self.group_state.as_mut().and_then(|g| g.audio.as_mut()) else {
            return;
        };
        audio.silenced.retain(|u| *u != uid);
        if on {
            audio.silenced.push(uid);
        }
    }

    #[allow(clippy::too_many_lines)] // one arm per case
    pub(super) fn group_input(&mut self, input: GroupInput, now: Instant) {
        match input {
            GroupInput::Card(card) => return self.group.offer_card(card, now),
            GroupInput::CardEnded { call_id } => return self.group.end_card(call_id),
            GroupInput::Silence { uid, on } => return self.silence_member(uid, on),
            _ => {}
        }
        if let GroupInput::Invite { invitees } = input {
            let invitees = invitees
                .iter()
                .map(|u| Invitee {
                    zalo_id: u.as_str().to_owned(),
                    name: String::new(),
                    avatar: String::new(),
                })
                .collect();
            if let Err(e) = self.group.invite(invitees) {
                log::info!("call: cannot add members: {e}");
            }
            return;
        }
        if self.engine.call_id().is_some() || self.group.is_active() {
            log::info!("call: group call asked for while in a call; ignored");
            return;
        }
        if self.refuse_for_missing_device() {
            return;
        }
        match input {
            GroupInput::Invite { .. }
            | GroupInput::Silence { .. }
            | GroupInput::Card(_)
            | GroupInput::CardEnded { .. } => {}
            GroupInput::Dial {
                conv,
                info,
                invitees,
                video,
            } => {
                let call_id = zalo_call::call::call_id_from_random(random_u32());
                let kind = if video {
                    CallKind::Video
                } else {
                    CallKind::Voice
                };
                log::info!(
                    "call {call_id}: group call to {} member(s) ({})",
                    invitees.len(),
                    if video { "video" } else { "voice" }
                );
                let title = info.name.clone();
                let state = GroupState::new(call_id, conv.clone(), video);
                self.muted = false;
                self.camera_on = video;
                self.group_state = Some(state);
                if let Err(e) = self.group.dial(info, invitees, kind, call_id, now) {
                    log::warn!("call: cannot start the group call: {e}");
                    self.group_state = None;
                    return;
                }
                self.emit(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
                    call_id,
                    conv,
                    title,
                    video,
                }));
                if video {
                    self.start_preview();
                }
            }
            GroupInput::Join { call_id, video } => {
                let Some(inv) = self
                    .group
                    .ongoing()
                    .into_iter()
                    .find(|i| i.call_id == call_id)
                    .cloned()
                else {
                    log::info!("call {call_id}: no such group call to join");
                    return;
                };
                let kind_video = inv.kind == CallKind::Video;
                let conv = group_conv(&inv.group_id);
                self.group_state = Some(GroupState::new(call_id, conv.clone(), kind_video));
                self.muted = false;
                self.camera_on = kind_video && video;
                if let Err(e) = self.group.join(call_id, self.camera_on, now) {
                    log::info!("call {call_id}: cannot join: {e}");
                    self.group_state = None;
                    return;
                }
                log::info!("call {call_id}: joining the group call");
                self.emit(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
                    call_id,
                    conv,
                    title: inv.group_name.clone(),
                    video: kind_video,
                }));
                if self.camera_on {
                    self.start_preview();
                }
            }
        }
    }

    /// A `group_*` control.
    pub(super) fn group_control(&mut self, act: &str, data: &Value, now: Instant) {
        match GroupControl::parse(act, data) {
            Ok(control) => {
                log::info!(
                    "call: voip control {act} (group call {})",
                    control
                        .call_id()
                        .map_or_else(|| "?".to_owned(), |c| c.to_string())
                );
                let busy = self.engine.call_id().is_some();
                if let GroupControl::Request(inv) = &control
                    && !busy
                    && !self.group.is_active()
                    && inv.is_answerable()
                {
                    let conv = group_conv(&inv.group_id);
                    self.group_state = Some(GroupState::new(
                        inv.call_id,
                        conv,
                        inv.kind == CallKind::Video,
                    ));
                }
                self.group.on_control(control, busy, now);
            }
            Err(e) => log::warn!(
                "call: cannot parse group control {act}: {}",
                zalo_redact::scrub(&e.to_string())
            ),
        }
    }

    /// Runs the group engine's and session's outputs. Returns whether anything happened.
    pub(super) fn pump_group(&mut self, now: Instant) -> bool {
        let mut busy = false;
        while let Some(out) = self.group.poll_output() {
            busy = true;
            match out {
                GroupOutput::Signal(s) => {
                    if let Some(tx) = &self.signals {
                        let _ = tx.send(Sig::Group(s));
                    }
                }
                GroupOutput::Media(m) => self.group_media_command(m, now),
                GroupOutput::Event(e) => self.group_event(e),
            }
        }
        let mut events = Vec::new();
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            while let Some(t) = s.poll_transmit() {
                let Some(socket) = &self.socket else { break };
                if let Err(e) = socket.try_send_to(&t.data, t.to) {
                    log::debug!("call: UDP send to {} failed: {e}", t.to);
                }
            }
            events.extend(std::iter::from_fn(|| s.poll_event()));
        }
        for e in events {
            busy = true;
            self.group_media_event(e, now);
        }
        busy |= self.pump_share(now);
        busy
    }

    /// The share peer's datagrams out and its events in.
    fn pump_share(&mut self, now: Instant) -> bool {
        let mut events = Vec::new();
        if let Some(g) = &mut self.group_state
            && let GroupShare::Peer(s) = &mut g.share
        {
            while let Some(t) = s.poll_transmit() {
                let Some(socket) = &g.share_socket else { break };
                if let Err(e) = socket.try_send_to(&t.data, t.to) {
                    log::debug!("call: share UDP send to {} failed: {e}", t.to);
                }
            }
            events.extend(std::iter::from_fn(|| s.poll_event()));
        }
        let busy = !events.is_empty();
        for e in events {
            match e {
                ShareEvent::Prepared(true) => {
                    log::info!("call: the SFU took the screen share peer");
                    if let Some(GroupShare::Peer(s)) =
                        self.group_state.as_mut().map(|g| &mut g.share)
                    {
                        s.start(now);
                    }
                    self.screen_key();
                }
                ShareEvent::Prepared(false) => {
                    log::warn!("call: the SFU did not take the screen share peer");
                    self.group_share_fallback();
                }
                ShareEvent::KeyFrameRequest => self.screen_key(),
            }
        }
        busy
    }

    fn group_media_command(&mut self, command: GroupMediaCommand, now: Instant) {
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

    fn group_negotiate(&mut self, params: &GroupMediaParams, now: Instant) {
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

    fn group_start(&mut self, now: Instant) {
        self.group.set_join_time(wall_ms());
        let muted = self.muted;
        let camera_on = self.camera_on;
        let Some(g) = &mut self.group_state else {
            return;
        };
        let Some(s) = &mut g.session else { return };
        s.start(now);
        s.set_camera(camera_on);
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

    fn group_stop(&mut self) {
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

    fn group_media_event(&mut self, event: GroupMediaEvent, now: Instant) {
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
                if let Some(g) = &mut self.group_state {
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

    #[allow(clippy::too_many_lines)] // one arm per event
    fn group_event(&mut self, event: GroupEvent) {
        match event {
            GroupEvent::Incoming(inv) => {
                let conv = group_conv(&inv.group_id);
                let inviter = inv
                    .members
                    .iter()
                    .find(|m| m.uid == inv.host_call)
                    .map(|m| m.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| inv.inviter_name.clone());
                let video = inv.kind == CallKind::Video;
                log::info!(
                    "call {}: incoming group call ({}), {} member(s)",
                    inv.call_id,
                    if video { "video" } else { "voice" },
                    inv.members.len()
                );
                self.muted = false;
                self.camera_on = video;
                self.emit(ClientEvent::CallUpdate(CallUpdate::GroupIncoming {
                    call_id: inv.call_id,
                    conv,
                    title: inv.group_name.clone(),
                    inviter,
                    video,
                    members: Vec::new(),
                }));
                if video {
                    self.start_preview();
                }
            }
            GroupEvent::Phase { call_id, phase } => {
                log::info!("call {call_id}: group {phase:?}");
                if let Some(g) = &mut self.group_state {
                    g.call_id = call_id;
                }
                let phase = match phase {
                    GroupPhase::Calling => CallPhase::Dialing,
                    GroupPhase::Ringing => CallPhase::Ringing,
                    GroupPhase::Incoming => CallPhase::Incoming,
                    GroupPhase::Connecting => CallPhase::Connecting,
                    GroupPhase::Connected => CallPhase::Connected,
                };
                self.emit(ClientEvent::CallPhase {
                    call_id,
                    phase,
                    at: super::super::map::now(),
                });
            }
            GroupEvent::Members { call_id, members } => {
                let users = self
                    .group_state
                    .as_ref()
                    .map(|g| g.users.clone())
                    .unwrap_or_default();
                let members = members.iter().map(|m| to_model(m, &users)).collect();
                self.emit(ClientEvent::CallUpdate(CallUpdate::Members {
                    call_id,
                    members,
                }));
            }
            GroupEvent::Ongoing(inv) => {
                let in_call = inv.members.iter().filter(|m| m.in_call).count();
                self.emit(ClientEvent::CallUpdate(CallUpdate::Ongoing(
                    OngoingGroupCall {
                        call_id: inv.call_id,
                        conv: group_conv(&inv.group_id),
                        title: inv.group_name.clone(),
                        video: inv.kind == CallKind::Video,
                        in_call: u32::try_from(in_call).unwrap_or(u32::MAX),
                    },
                )));
            }
            GroupEvent::OngoingGone { call_id } => {
                self.emit(ClientEvent::CallUpdate(CallUpdate::OngoingGone { call_id }));
            }
            GroupEvent::Ended {
                call_id,
                outgoing,
                kind,
                reason,
                duration_s,
            } => {
                log::info!("call {call_id}: group call ended ({reason:?}), {duration_s} s");
                let state = self.group_state.take();
                self.group_stop_all();
                let connected = state.as_ref().is_some_and(|g| g.connected) || duration_s > 0;
                let conv = state.map_or_else(|| ConvId::new(""), |g| g.conv);
                self.sharing = None;
                self.emit(ClientEvent::CallEnded {
                    call_id: Some(call_id),
                    conv,
                    peer: UserId::new(""),
                    outgoing,
                    video: kind == CallKind::Video,
                    outcome: outcome(&reason, outgoing, connected),
                    duration_s,
                    ts: super::super::map::now(),
                });
            }
            GroupEvent::ShareFailed { call_id } => {
                log::warn!(
                    "call {call_id}: 12044 named no share peer; sharing on the camera stream"
                );
                self.group_share_fallback();
            }
            other => log::debug!("call: group event not mapped: {other:?}"),
        }
    }

    /// Everything of a finished group call off: audio, video, preview.
    fn group_stop_all(&mut self) {
        self.ticker = None;
        self.socket = None;
        self.stop_video();
        self.feed.clear_all();
    }

    /// One 20 ms step of a group call: our frame out, every member's mixed to the speaker.
    pub(super) fn group_audio_tick(&mut self, now: Instant) {
        let Some(g) = &mut self.group_state else {
            return;
        };
        let (Some(a), Some(s)) = (g.audio.as_mut(), g.session.as_mut()) else {
            return;
        };
        for _ in 0..3 {
            let Some(mut frame) = a.audio.mic.pop_frame() else {
                break;
            };
            a.audio.apm.capture(&mut frame);
            let level = if a.audio.sender.is_muted() {
                127
            } else {
                pcm_level(&frame)
            };
            match a.audio.sender.encode(&frame) {
                Ok(opus) => s.send_audio(&opus, level, now),
                Err(e) => {
                    a.audio.encode_errors += 1;
                    if a.audio.encode_errors == 1 {
                        log::warn!("call: Opus encode failed: {e}");
                    }
                }
            }
        }
        if a.audio.speaker.len() < 5 * FRAME_SAMPLES {
            let mixed = a.mix();
            a.audio.apm.render(&mixed);
            a.audio.speaker.push(&mixed);
        }
    }

    /// A member's picture needs a key frame.
    pub(super) fn group_member_key(&mut self, uid: u32, now: Instant) {
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut())
            && s.request_key_frame(uid, now)
        {
            log::info!("call video: PLI sent to member {uid}");
        }
    }

    /// The group session's next timer.
    pub(super) fn group_deadline(&self) -> Option<Instant> {
        let s = self
            .group_state
            .as_ref()
            .and_then(|g| g.session.as_ref())
            .and_then(GroupSession::poll_timeout);
        let share = match self.group_state.as_ref().map(|g| &g.share) {
            Some(GroupShare::Peer(p)) => p.poll_timeout(),
            _ => None,
        };
        [self.group.poll_timeout(), s, share]
            .into_iter()
            .flatten()
            .min()
    }

    pub(super) fn group_timeout(&mut self, now: Instant) {
        self.group.handle_timeout(now);
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            s.handle_timeout(now);
        }
        if let Some(GroupShare::Peer(p)) = self.group_state.as_mut().map(|g| &mut g.share) {
            p.handle_timeout(now);
        }
    }

    /// A datagram of the share peer's socket.
    pub(super) fn group_share_datagram(
        &mut self,
        from: std::net::SocketAddr,
        buf: &[u8],
        now: Instant,
    ) {
        if let Some(GroupShare::Peer(p)) = self.group_state.as_mut().map(|g| &mut g.share) {
            p.handle_datagram(from, buf, now);
        }
    }

    // ---- screen sharing -----------------------------------------------------------------

    /// Shares `source` in a connected group call, or stops (`None`). Starting sends 12044; our
    /// screen is previewed at once, but goes out only when the share peer is up (a peer of its
    /// own, `shareScreenId` of the answer) or, if 12044 gave none, on the camera stream.
    pub(super) fn group_share_screen(&mut self, source: Option<ScreenSource>) {
        let Some(call_id) = self.group_state.as_ref().map(|g| g.call_id) else {
            return;
        };
        let on = source.is_some();
        if self.sharing.is_none() && !on {
            return;
        }
        log::info!(
            "call video: screen share {} (group)",
            source.as_ref().map_or("off", ScreenSource::label)
        );
        let Some(source) = source else {
            self.group_share_stop();
            self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing {
                call_id,
                on: false,
            }));
            return;
        };
        if self.sharing.is_none() {
            if !self.group.set_sharing(true) {
                log::info!("call: screen sharing needs a connected group call");
                self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing {
                    call_id,
                    on: false,
                }));
                return;
            }
            if let Some(g) = &mut self.group_state {
                g.share = GroupShare::Requesting;
            }
            // The camera keeps going on its own stream; the screen takes the preview.
            if let Some(u) = self.video.as_ref().and_then(|v| v.uplink.as_ref()) {
                u.set_preview(false);
            }
        }
        self.sharing = Some(source.clone());
        let camera_cfg = self
            .video
            .as_ref()
            .map_or_else(SenderConfig::default, |v| v.sender);
        self.ensure_video(camera_cfg);
        let kbps = self.group_state.as_ref().and_then(GroupState::share_kbps);
        let Some(v) = &mut self.video else { return };
        v.screen = Some(Uplink::start_with(
            (self.screen_io)(source).as_mut(),
            screen_config(kbps),
            self.feed.clone(),
            v.screen_tx.clone(),
            self.video_errors_tx.clone(),
            true,
        ));
        self.emit(ClientEvent::CallUpdate(CallUpdate::Sharing {
            call_id,
            on: true,
        }));
    }

    /// Sharing off: 12044 status 0, the share peer closed, the camera back as it was.
    fn group_share_stop(&mut self) {
        self.sharing = None;
        // The engine stops the share (12044 status 0) or notes the pending answer is moot.
        self.group.set_sharing(false);
        let mode = self.group_state.as_mut().map_or(GroupShare::Off, |g| {
            std::mem::replace(&mut g.share, GroupShare::Off)
        });
        let on_camera = matches!(mode, GroupShare::OnCamera);
        self.group_share_end_peer(mode);
        let camera_on = self.camera_on;
        if on_camera && let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            s.set_camera(camera_on);
        }
        let Some(v) = &mut self.video else { return };
        v.screen = None;
        if on_camera {
            // The camera was paused for the screen.
            if camera_on && v.uplink.is_none() {
                v.uplink = Some(Uplink::start(
                    self.camera_io.as_mut(),
                    v.sender,
                    self.feed.clone(),
                    v.frames_tx.clone(),
                    self.video_errors_tx.clone(),
                ));
            }
        } else if let Some(u) = &v.uplink {
            u.set_preview(true);
        }
    }

    /// Stops a share peer (`EndCall`) and closes its socket.
    fn group_share_end_peer(&mut self, mode: GroupShare) {
        let socket = self
            .group_state
            .as_mut()
            .and_then(|g| g.share_socket.take());
        if let GroupShare::Peer(mut s) = mode {
            s.stop();
            while let Some(t) = s.poll_transmit() {
                if let Some(socket) = &socket {
                    let _ = socket.try_send_to(&t.data, t.to);
                }
            }
            log::info!(
                "call: screen share peer stopped: {} video packets",
                s.stats().video_tx
            );
        }
    }

    /// 12044's answer named `share_screen_id`: open the share peer on the SFU we joined.
    fn group_share_open(&mut self, share_screen_id: u32, now: Instant) {
        if self.sharing.is_none() {
            return;
        }
        let seq = random_u32() as u16;
        let peer = self
            .group_state
            .as_ref()
            .and_then(|g| g.session.as_ref())
            .and_then(|s| s.open_share(share_screen_id, seq));
        let Some(mut peer) = peer else {
            log::warn!("call: cannot set up the screen share peer");
            self.group_share_fallback();
            return;
        };
        let socket = match bind_udp() {
            Ok(s) => s,
            Err(e) => {
                log::warn!("call: cannot open a UDP socket for the screen share: {e}");
                self.group_share_fallback();
                return;
            }
        };
        log::info!(
            "call: screen share peer {share_screen_id} on SFU {}",
            peer.server().rtp_addr
        );
        #[allow(clippy::cast_precision_loss)] // milliseconds since 1970 fit in 52 bits
        peer.set_wall_clock(now, wall_ms() as f64);
        peer.prepare(now);
        if let Some(g) = &mut self.group_state {
            g.share = GroupShare::Peer(peer);
            g.share_socket = Some(socket);
        }
    }

    /// The engine closes the share peer (only when it stops the share itself).
    fn group_share_close(&mut self) {
        let Some(g) = &mut self.group_state else {
            return;
        };
        if matches!(g.share, GroupShare::Peer(_)) {
            let mode = std::mem::replace(&mut g.share, GroupShare::Off);
            self.group_share_end_peer(mode);
        }
    }

    /// No share peer to be had: the screen replaces our camera on our own stream (what zalor
    /// did before it opened share peers). Ends a share peer that was opened, and tells the
    /// server the share is over.
    fn group_share_fallback(&mut self) {
        if self.sharing.is_none() {
            return;
        }
        let mode = match &mut self.group_state {
            Some(g) if !matches!(g.share, GroupShare::Off | GroupShare::OnCamera) => {
                std::mem::replace(&mut g.share, GroupShare::OnCamera)
            }
            _ => return,
        };
        self.group_share_end_peer(mode);
        // 12044 status 0 when the server had named a peer; the share goes on the camera stream.
        self.group.set_sharing(false);
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            s.set_camera(true);
        }
        if let Some(v) = &mut self.video {
            v.uplink = None;
        }
        self.screen_key();
    }

    /// The next frame of the screen is a key frame.
    fn screen_key(&self) {
        if let Some(u) = self.video.as_ref().and_then(|v| v.screen.as_ref()) {
            u.request_key();
        }
    }

    /// One encoded frame of the shared screen: to the share peer, or (fallback) the camera stream.
    pub(super) fn group_send_screen(&mut self, frame: &EncodedFrame, now: Instant) {
        let Some(g) = &mut self.group_state else {
            return;
        };
        match &mut g.share {
            GroupShare::Peer(s) => {
                s.send_video_frame(&frame.data, frame.key, now);
            }
            GroupShare::OnCamera => {
                if let Some(s) = g.session.as_mut().filter(|s| s.is_started()) {
                    s.send_video_frame(&frame.data, frame.key, now);
                }
            }
            GroupShare::Off | GroupShare::Requesting => {}
        }
    }

    /// A datagram for the group session. Returns whether there is one.
    pub(super) fn group_datagram(
        &mut self,
        from: std::net::SocketAddr,
        buf: &[u8],
        now: Instant,
    ) -> bool {
        match self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            Some(s) => {
                s.handle_datagram(from, buf, now);
                true
            }
            None => false,
        }
    }

    pub(super) fn group_stats(&mut self) {
        if let Some(s) = self.group_state.as_ref().and_then(|g| g.session.as_ref()) {
            let st = s.stats();
            self.group.set_media_stats(st.rx, st.tx + st.video_tx);
        }
    }
}

/// The channel of the members' key frame requests.
pub(super) fn key_channel() -> (UnboundedSender<u32>, UnboundedReceiver<u32>) {
    mpsc::unbounded_channel()
}

/// [`zalor_model::CallCommand::StartGroupCall`]: the group's name and picture (and its members
/// when the model knew none) from `getmg-v2`, then the dial for the call task.
pub async fn prepare_group_dial<T: zalo_client::Transport + 'static>(
    live: std::sync::Arc<super::super::Live<T>>,
    conv: ConvId,
    group: String,
    video: bool,
    invitees: Vec<UserId>,
    calls: UnboundedSender<super::CallInput>,
) {
    let info = live
        .api
        .call_api(&zalo_client::api::GetGroupInfo::all([&group]), &live.codec)
        .await
        .ok()
        .and_then(|r| r.grid_info_map.get(&group).cloned());
    let mut ids: Vec<String> = invitees.iter().map(|u| u.as_str().to_owned()).collect();
    if ids.is_empty()
        && let Some(i) = &info
    {
        ids = i
            .mem_ver_list
            .iter()
            .filter_map(|e| e.split('_').next())
            .filter(|u| !u.is_empty())
            .map(str::to_owned)
            .collect();
    }
    ids.retain(|u| *u != live.uid);
    let (name, avatar) = info.map_or_else(
        || (String::new(), String::new()),
        |i| {
            (
                i.name,
                if i.full_avt.is_empty() {
                    i.avt
                } else {
                    i.full_avt
                },
            )
        },
    );
    let invitees = ids
        .into_iter()
        .map(|id| Invitee {
            name: String::new(),
            zalo_id: id,
            avatar: String::new(),
        })
        .collect();
    let input = GroupInput::Dial {
        conv,
        info: GroupInfo {
            group_id: group,
            name,
            avatar,
            max_users: zalo_call::group::DEFAULT_MAX_USERS,
        },
        invitees,
        video,
    };
    let _ = calls.send(super::CallInput::Group(input));
}
